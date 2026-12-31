//! Each device signs the devices it pairs. The founding public key is a
//! shared trust anchor only. It need never come online again.
use super::*;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use std::collections::BTreeSet;

type Key = [u8; 32];

impl Token {
    fn signer(&self) -> Result<Ed25519KeyPair> {
        Ed25519KeyPair::from_seed_unchecked(&self.0)
            .map_err(|_| anyhow::anyhow!("Invalid device key"))
    }
    fn public(&self) -> Result<Key> {
        Ok(self.signer()?.public_key().as_ref().try_into()?)
    }
    pub(super) fn sign(&self, payload: &[u8]) -> Result<Vec<u8>> {
        Ok(self.signer()?.sign(payload).as_ref().to_owned())
    }
}

pub(super) fn verify(key: &Key, payload: &[u8], signature: &[u8]) -> Result<()> {
    UnparsedPublicKey::new(&ED25519, key)
        .verify(payload, signature)
        .map_err(|_| anyhow::anyhow!("Invalid device signature"))
}

/// These labels can appear inside approval prompts before a peer is trusted.
pub fn valid_device_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.len() <= 96
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub(super) fn valid_name(name: &str) -> Result<()> {
    ensure!(
        valid_device_name(name),
        "Enter a device name up to 96 bytes long"
    );
    Ok(())
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Member {
    pub id: Id,
    pub cert: String,
    pub author: Key,
    pub auth: Key,
    pub name: String,
    pub addr: SocketAddr,
}

impl Member {
    fn check(&self) -> Result<()> {
        valid_name(&self.name)?;
        ensure!(
            allowed(self.addr.ip())
                && self.addr.port() != 0
                && !self.id.is_nil()
                && self.cert.len() <= 4096
                && !B64.decode(&self.cert)?.is_empty(),
            "Invalid peer address or identity"
        );
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Signed<T> {
    issuer: Id,
    data: T,
    signature: Vec<u8>,
}

impl<T: Serialize> Signed<T> {
    fn payload(group: Id, purpose: &str, issuer: Id, data: &T) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(
            "parchment/membership/v3",
            group,
            purpose,
            issuer,
            data,
        ))?)
    }
    fn issue(profile: &Profile, purpose: &str, data: T) -> Result<Self> {
        let issuer = profile.id();
        let signature =
            profile
                .writer
                .sign(&Self::payload(profile.group(), purpose, issuer, &data)?)?;
        Ok(Self {
            issuer,
            data,
            signature,
        })
    }
    fn check(&self, roster: &Roster, purpose: &str) -> Result<()> {
        verify(
            &roster.member(self.issuer)?.author,
            &Self::payload(roster.group, purpose, self.issuer, &self.data)?,
            &self.signature,
        )
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Removal {
    device: Id,
    // Keep devices previously enrolled through the removed device. A
    // revoked key cannot manufacture a new child identity to get back in.
    existing: BTreeSet<Id>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Roster {
    pub group: Id,
    founder: Member,
    grants: BTreeMap<Id, Signed<Member>>,
    names: BTreeMap<Id, Signed<(u64, String)>>,
    removed: BTreeMap<Id, BTreeMap<Id, Signed<Removal>>>,
}

impl Roster {
    pub(super) fn ids(&self) -> impl Iterator<Item = Id> + '_ {
        std::iter::once(self.founder.id).chain(self.grants.keys().copied())
    }
    pub(super) fn member(&self, id: Id) -> Result<&Member> {
        if id == self.founder.id {
            Ok(&self.founder)
        } else {
            self.grants
                .get(&id)
                .map(|g| &g.data)
                .context("Unknown sync device")
        }
    }
    pub(super) fn name(&self, id: Id) -> &str {
        self.names
            .get(&id)
            .map(|n| n.data.1.as_str())
            .or_else(|| self.member(id).ok().map(|m| m.name.as_str()))
            .unwrap_or("Unknown device")
    }
    pub(super) fn active(&self, id: Id) -> bool {
        if self.removed.contains_key(&id) {
            return false;
        }
        // A valid grant chain must reach the original public identity.
        let mut current = id;
        for _ in 0..=self.grants.len() {
            if current == self.founder.id {
                return true;
            }
            let Some(grant) = self.grants.get(&current) else {
                return false;
            };
            if let Some(fence) = self.removed.get(&grant.issuer)
                && fence
                    .values()
                    .any(|ban| !ban.data.existing.contains(&current))
            {
                return false;
            }
            current = grant.issuer;
        }
        false
    }
    pub(super) fn check(&self) -> Result<()> {
        self.founder.check()?;
        let mut seen = BTreeSet::from([self.founder.id]);
        let mut certs = BTreeSet::from([&self.founder.cert]);
        for (&id, grant) in &self.grants {
            ensure!(
                id == grant.data.id && id != self.founder.id && certs.insert(&grant.data.cert),
                "Invalid device identity"
            );
            grant.data.check()?;
            grant.check(self, "add")?;
            let mut path = BTreeSet::new();
            let mut current = id;
            while !seen.contains(&current) {
                ensure!(path.insert(current), "Circular device grant");
                current = self
                    .grants
                    .get(&current)
                    .context("Missing device grant")?
                    .issuer;
            }
            seen.extend(path);
        }
        for (&id, name) in &self.names {
            ensure!(name.issuer == id, "Device name signed by another device");
            valid_name(&name.data.1)?;
            name.check(self, "name")?;
        }
        for (&id, bans) in &self.removed {
            ensure!(!bans.is_empty(), "Empty removal record");
            for (&author, ban) in bans {
                ensure!(
                    author == ban.issuer
                        && id == ban.data.device
                        && id != author
                        && self.member(id).is_ok(),
                    "Invalid device removal"
                );
                ban.check(self, "remove")?;
            }
        }
        Ok(())
    }

    /// Return only the removal and the grants needed to authenticate it.
    /// Never share subsequent membership, addresses or notes with a removed peer.
    pub(super) fn removal_for(&self, previous: &Self, id: Id) -> Result<Self> {
        let bans = self.removed.get(&id).context("Expired enrollment")?;
        let mut proof = previous.clone();
        for &issuer in bans.keys() {
            let mut current = issuer;
            while proof.member(current).is_err() {
                let grant = self.grants.get(&current).context("Incomplete removal")?;
                proof.grants.insert(current, grant.clone());
                current = grant.issuer;
            }
        }
        proof.removed.insert(id, bans.clone());
        Ok(proof)
    }

    pub(super) fn merge(&self, other: &Self) -> Result<Self> {
        ensure!(
            self.group == other.group && self.founder == other.founder,
            "Different workspace identity"
        );
        if other == self {
            return Ok(self.clone());
        }
        let mut next = self.clone();
        for (&id, grant) in &other.grants {
            if let Some(previous) = self.grants.get(&id) {
                ensure!(previous == grant, "Conflicting device identities");
            } else {
                next.grants.insert(id, grant.clone());
            }
        }
        for (&id, name) in &other.names {
            if next.names.get(&id).is_none_or(|n| n.data < name.data) {
                next.names.insert(id, name.clone());
            }
        }
        // Union independent removals, even if two offline devices removed
        // the same peer. Each signed fence applies to its descendants.
        for (&id, bans) in &other.removed {
            for (&by, ban) in bans {
                if self.removed.contains_key(&by) && !self.removed.contains_key(&id) {
                    continue;
                }
                let entry = next.removed.entry(id).or_default();
                if let Some(existing) = entry.get(&by) {
                    ensure!(existing == ban, "Conflicting removal records");
                } else {
                    entry.insert(by, ban.clone());
                }
            }
        }
        next.check()?;
        Ok(next)
    }
}

#[derive(Clone)]
pub struct Peer {
    pub name: String,
}

/// No workspace read key or author signing key in a transport grant.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Route {
    pub me: Id,
    pub identity: transport::Identity,
    pub auth: Token,
    pub roster: Roster,
    pub verifier: Key,
    pub endpoints: BTreeMap<Id, SocketAddr>,
}

impl Route {
    pub fn id(&self) -> Id {
        self.roster.group
    }
    pub fn active(&self) -> bool {
        self.roster.active(self.me)
    }
    pub fn check(&self) -> Result<()> {
        let me = self.roster.member(self.me)?;
        ensure!(
            me.auth == self.auth.public()? && me.cert == B64.encode(&self.identity.cert),
            "Invalid local device credentials"
        );
        self.roster.check()
    }
    pub fn address(&self, id: Id) -> Result<SocketAddr> {
        Ok(self
            .endpoints
            .get(&id)
            .copied()
            .unwrap_or(self.roster.member(id)?.addr))
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub addr: SocketAddr,
    pub(super) route: Route,
    pub(super) writer: Token,
    pub(super) secret: Token,
}

pub(super) struct Enrollment {
    pub identity: transport::Identity,
    pub auth: Token,
    writer: Token,
    pub member: Member,
}

impl Enrollment {
    pub fn new(addr: SocketAddr, name: String) -> Result<Self> {
        let addr = crate::endpoint(addr);
        let identity = transport::Identity::generate()?;
        let auth = Token::new()?;
        let writer = Token::new()?;
        let member = Member {
            id: new_id(),
            cert: B64.encode(&identity.cert),
            author: writer.public()?,
            auth: auth.public()?,
            name,
            addr,
        };
        member.check()?;
        Ok(Self {
            identity,
            auth,
            writer,
            member,
        })
    }
    pub fn finish(self, roster: Roster, secret: Token) -> Result<Profile> {
        let me = self.member.id;
        ensure!(
            roster.member(me)? == &self.member && roster.active(me),
            "Unexpected device credentials"
        );
        roster.check()?;
        let verifier = sealed::Cipher::new(roster.group, Some(&secret))?.verifier();
        Ok(Profile {
            addr: self.member.addr,
            route: Route {
                me,
                identity: self.identity,
                auth: self.auth,
                roster,
                verifier,
                endpoints: BTreeMap::new(),
            },
            writer: self.writer,
            secret,
        })
    }
}

impl Profile {
    pub fn new(addr: SocketAddr, name: String) -> Result<Self> {
        let enrollment = Enrollment::new(addr, name)?;
        let roster = Roster {
            group: new_id(),
            founder: enrollment.member.clone(),
            grants: BTreeMap::new(),
            names: BTreeMap::new(),
            removed: BTreeMap::new(),
        };
        enrollment.finish(roster, Token::new()?)
    }
    pub fn bytes(&self) -> Result<Zeroizing<Vec<u8>>> {
        Ok(Zeroizing::new(serde_json::to_vec(self)?))
    }
    pub fn read(bytes: Vec<u8>) -> Result<Self> {
        let profile: Self = serde_json::from_slice(&Zeroizing::new(bytes)).context(REPAIR)?;
        profile.route.check()?;
        ensure!(
            profile.route.roster.member(profile.id())?.author == profile.writer.public()?
                && profile.cipher()?.verifier() == profile.route.verifier,
            "Invalid local signing key"
        );
        Ok(profile)
    }
    pub fn ready(&self) -> bool {
        !self.revoked()
    }
    pub fn id(&self) -> Id {
        self.route.me
    }
    pub fn group(&self) -> Id {
        self.route.id()
    }
    pub fn name(&self) -> &str {
        self.route.roster.name(self.id())
    }
    pub fn peers(&self) -> BTreeMap<Id, Peer> {
        let roster = &self.route.roster;
        roster
            .ids()
            .filter(|&id| id != self.id() && roster.active(id))
            .map(|id| {
                (
                    id,
                    Peer {
                        name: roster.name(id).to_owned(),
                    },
                )
            })
            .collect()
    }
    pub fn revoked(&self) -> bool {
        !self.route.active()
    }
    pub(super) fn cipher(&self) -> Result<sealed::Cipher> {
        sealed::Cipher::new(self.group(), Some(&self.secret))
    }
    pub(super) fn enroll(&mut self, member: Member) -> Result<()> {
        ensure!(!self.revoked(), "This device was removed");
        member.check()?;
        let id = member.id;
        ensure!(
            self.route.roster.member(id).is_err(),
            "Device is already known"
        );
        let grant = Signed::issue(self, "add", member)?;
        self.route.roster.grants.insert(id, grant);
        self.route.roster.check()
    }
    pub fn rename(&mut self, name: String) -> Result<()> {
        ensure!(!self.revoked(), "This device was removed");
        valid_name(&name)?;
        let version = self
            .route
            .roster
            .names
            .get(&self.id())
            .map_or(0, |n| n.data.0)
            .checked_add(1)
            .context("Device name changed too often")?;
        let change = Signed::issue(self, "name", (version, name))?;
        self.route.roster.names.insert(self.id(), change);
        Ok(())
    }
    pub fn revoke(&mut self, id: Id) -> Result<()> {
        let group = &self.route.roster;
        ensure!(
            !self.revoked() && id != self.id() && group.active(id),
            "Unknown device"
        );
        let existing = group
            .grants
            .iter()
            .filter_map(|(&child, g)| (g.issuer == id).then_some(child))
            .collect();
        let removal = Signed::issue(
            self,
            "remove",
            Removal {
                device: id,
                existing,
            },
        )?;
        let issuer = self.id();
        self.route
            .roster
            .removed
            .entry(id)
            .or_default()
            .insert(issuer, removal);
        Ok(())
    }
}
