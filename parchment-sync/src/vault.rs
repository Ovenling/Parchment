//! The database holds an applied version vector and an append-only set of
//! sealed, individually signed changes. Background workers can union sets
//! without the content key. Network batches contain only missing records.
use super::*;
use journal::{Dot, Journal, Vector};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

// Full snapshots, pairing, background handoff and SQLite chunks share the
// same total limit, even though an edit usually appends just one entry.
pub(super) const HISTORY_LIMIT: usize = 1_000_000_000;

#[derive(Clone)]
struct Entry {
    packet: Packet,
    signature: [u8; 64],
}

fn encode_dot(dot: Dot) -> [u8; 24] {
    let mut raw = [0; 24];
    raw[..16].copy_from_slice(dot.0.as_bytes());
    raw[16..].copy_from_slice(&dot.1.to_le_bytes());
    raw
}

impl Entry {
    fn signing_data(group: Id, dot: Dot, packet: &Packet) -> Vec<u8> {
        let mut hash = Sha256::new();
        hash.update(b"Parchment/peer-change/v3");
        hash.update(group.as_bytes());
        hash.update(encode_dot(dot));
        hash.update(packet.stamp.as_bytes());
        hash.update(&packet.bytes);
        hash.finalize().to_vec()
    }

    fn create(profile: &Profile, dot: Dot, data: &[u8]) -> Result<Self> {
        ensure!(
            dot.0 == profile.id() && data.len() <= MAX_JSON,
            "Invalid local change"
        );
        let mut zip = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        zip.write_all(data)?;
        let packet = profile.cipher()?.seal(zip.finish()?)?;
        let signature = profile
            .writer
            .sign(&Self::signing_data(profile.group(), dot, &packet))?;
        Ok(Self {
            packet,
            signature: signature.as_slice().try_into()?,
        })
    }

    fn verify(&self, roster: &Roster, verifier: &[u8; 32], dot: Dot) -> Result<()> {
        let member = roster.member(dot.0)?;
        membership::verify(
            &member.author,
            &Self::signing_data(roster.group, dot, &self.packet),
            &self.signature,
        )?;
        self.packet.verify(roster.group, verifier)
    }
    fn data(&self, key: &sealed::Cipher) -> Result<Vec<u8>> {
        let compressed = Zeroizing::new(key.open(self.packet.clone())?);
        let mut data = Vec::new();
        flate2::read::ZlibDecoder::new(&compressed[..])
            .take(MAX_JSON as u64 + 1)
            .read_to_end(&mut data)?;
        ensure!(data.len() <= MAX_JSON, "Expanded change is too large");
        Ok(data)
    }
}

#[derive(Default, Clone)]
pub(super) struct Vault {
    // Records may already have been forwarded but still need local review.
    applied: Vector,
    fingerprint: Option<Id>,
    tip: Vector,
    entries: Arc<BTreeMap<Dot, Arc<Entry>>>,
    payload_len: usize,
}

fn digest(profile: &Profile, doc: &Workspace) -> Result<Id> {
    // Key the digest so a locked relay cannot test guesses at page contents.
    struct Hash(Sha256);
    impl Write for Hash {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.update(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut hash = Hash(Sha256::new());
    // Covers and attachments serialize as arrays. Feed the same bytes to
    // SHA-256 in blocks instead of making a call for every number and comma.
    {
        let mut buffered = std::io::BufWriter::new(&mut hash);
        serde_json::to_writer(&mut buffered, doc)?;
        buffered.flush()?;
    }
    Ok(profile.cipher()?.stamp(&hash.0.finalize()))
}

#[test]
fn buffered_fingerprint_matches_the_original_json_bytes() -> Result<()> {
    let profile = Profile::new("127.0.0.1:0".parse()?, "Desktop".into())?;
    let mut doc = Workspace::default();
    let id = doc.add_page("A page with a cover", None);
    doc.pages.get_mut(&id).unwrap().cover = Some(vec![173; 32_769].into());
    let bytes = serde_json::to_vec(&doc)?;
    let expected = profile.cipher()?.stamp(&Sha256::digest(bytes));
    assert_eq!(digest(&profile, &doc)?, expected);
    Ok(())
}

impl Vault {
    /// A local receipt for a verified clean frontier and the SQLite
    /// revision committed with it. Bind every signed change, including
    /// its writer and sequence, so a truncated or substituted journal
    /// cannot authenticate even if its summary vector is unchanged.
    pub fn checkpoint(&self, profile: &Profile, revision: i64) -> Result<Option<Id>> {
        if self.pending() || self.applied.is_empty() || !profile.ready() {
            return Ok(None);
        }
        let mut hash = Sha256::new();
        hash.update(b"Parchment/local-checkpoint/v1");
        hash.update(profile.group().as_bytes());
        hash.update(profile.id().as_bytes());
        hash.update(revision.to_le_bytes());
        hash.update(serde_json::to_vec(&self.applied)?);
        for (dot, entry) in self.entries.iter() {
            hash.update(encode_dot(*dot));
            hash.update(entry.signature);
        }
        Ok(Some(profile.cipher()?.stamp(&hash.finalize())))
    }

    pub fn small_enough_to_retain(&self) -> bool {
        self.payload_len <= 32 * 1024 * 1024 && self.entries.len() <= 100_000
    }
    pub fn vector(&self) -> Vector {
        self.tip.clone()
    }
    pub fn pending(&self) -> bool {
        self.tip != self.applied
    }

    fn insert(&mut self, dot: Dot, entry: Arc<Entry>) -> Result<()> {
        ensure!(!self.entries.contains_key(&dot), "Duplicate change");
        let len = self.payload_len + 108 + entry.packet.bytes.len();
        ensure!(
            len <= HISTORY_LIMIT,
            "The change history reached the local database size limit"
        );
        let n = self.tip.entry(dot.0).or_default();
        *n = (*n).max(dot.1);
        self.payload_len = len;
        Arc::make_mut(&mut self.entries).insert(dot, entry);
        Ok(())
    }

    pub fn extend(&mut self, other: &Self) -> Result<bool> {
        let mut changed = false;
        for (&dot, entry) in other.entries.iter() {
            if let Some(exists) = self.entries.get(&dot) {
                ensure!(
                    exists.packet.stamp == entry.packet.stamp,
                    "Two edits used the same device sequence. Pair the copied workspace again."
                );
            } else {
                let cursor = self.tip.get(&dot.0).copied().unwrap_or_default();
                ensure!(
                    cursor.checked_add(1) == Some(dot.1),
                    "Missing preceding device changes"
                );
                self.insert(dot, entry.clone())?;
                changed = true;
            }
        }
        Ok(changed)
    }

    fn emit(&mut self, profile: &Profile, journal: &Journal, known: &Vector) -> Result<()> {
        for (dot, data) in journal.entries_since(known)? {
            ensure!(!self.entries.contains_key(&dot), "Reused device sequence");
            self.insert(dot, Arc::new(Entry::create(profile, dot, &data)?))?;
        }
        Ok(())
    }
    pub fn capture(&mut self, profile: &Profile, doc: &Workspace) -> Result<bool> {
        let current = digest(profile, doc)?;
        if self.fingerprint == Some(current) {
            return Ok(false);
        }
        ensure!(profile.ready(), "This device has been removed");
        let mut journal = self.load(profile, Some(&self.applied))?;
        let previous = journal.vector();
        journal.capture(profile.id(), doc)?;
        self.emit(profile, &journal, &previous)?;
        self.applied = journal.vector();
        self.fingerprint = Some(current);
        Ok(true)
    }
    pub fn accept(&mut self, profile: &Profile, journal: &Journal, doc: &Workspace) -> Result<()> {
        self.emit(profile, journal, &self.vector())?;
        self.applied = journal.vector();
        self.fingerprint = Some(digest(profile, doc)?);
        Ok(())
    }

    /// Authenticate the materialized base once per unlocked session. The
    /// cached document then supplies the exact patch base across autosaves.
    pub fn capture_from(
        &mut self,
        profile: &Profile,
        previous: Option<&Workspace>,
        checked: &parchment_core::storage::ValidatedWorkspace,
    ) -> Result<bool> {
        let doc = checked.snapshot().as_ref();
        let cold;
        let base = if let Some(previous) = previous {
            if std::ptr::eq(previous, doc) {
                return Ok(false);
            }
            previous
        } else {
            let journal = self.load(profile, Some(&self.applied))?;
            let journal::Materialized::Clean(loaded) = journal.materialize()? else {
                bail!("Review conflicting changes before editing");
            };
            cold = loaded;
            &cold
        };
        if !self.applied.is_empty() && base == doc {
            return Ok(false);
        }
        let (dot, data) = Journal::next_entry(profile.id(), &self.applied, base, checked)?;
        self.insert(dot, Arc::new(Entry::create(profile, dot, &data)?))?;
        self.applied.insert(dot.0, dot.1);
        // No whole-workspace digest for a one-item edit. A cold process
        // without this checkpoint will reconstruct and verify the baseline.
        self.fingerprint = None;
        Ok(true)
    }

    /// Apply only a contiguous suffix from one peer. More complex graphs
    /// require materializing the correct parent(s), including resolutions.
    pub fn advance(&mut self, profile: &Profile, doc: &Workspace) -> Result<Option<Workspace>> {
        let mut writers = self
            .tip
            .iter()
            .filter(|(id, n)| self.applied.get(id) != Some(*n));
        let Some((&id, &end)) = writers.next() else {
            return Ok(None);
        };
        if writers.next().is_some() {
            return Ok(None);
        }
        let mut frontier = self.applied.clone();
        let mut next = doc.clone();
        let cipher = profile.cipher()?;
        let start = frontier.get(&id).copied().unwrap_or_default();
        for n in start + 1..=end {
            let dot = (id, n);
            let entry = self
                .entries
                .get(&dot)
                .context("Missing preceding device changes")?;
            let bytes = Zeroizing::new(entry.data(&cipher)?);
            if !Journal::apply_next(&mut next, &mut frontier, dot, &bytes)? {
                return Ok(None);
            }
        }
        ensure!(frontier == self.tip, "Incomplete LAN change history");
        // The caller validates the immutable result before staging the write.
        self.applied = frontier;
        self.fingerprint = None;
        Ok(Some(next))
    }
    pub fn load(&self, profile: &Profile, only: Option<&Vector>) -> Result<Journal> {
        let cipher = profile.cipher()?;
        let journal = Journal::from_fallible_entries(
            self.entries
                .iter()
                .filter(|&(&(peer, n), _)| {
                    only.is_none_or(|v| v.get(&peer).copied().unwrap_or(0) >= n)
                })
                .map(|(&dot, entry)| Ok((dot, entry.data(&cipher)?))),
        )?;
        ensure!(
            only.is_none_or(|v| *v == journal.vector()),
            "Incomplete local sync history"
        );
        Ok(journal)
    }

    pub fn header(&self) -> Result<Vec<u8>> {
        let meta = serde_json::to_vec(&(&self.applied, self.fingerprint))?;
        let mut buf = b"PPJ3".to_vec();
        buf.extend_from_slice(&u32::try_from(meta.len())?.to_le_bytes());
        buf.extend_from_slice(&meta);
        ensure!(
            buf.len() + self.payload_len <= HISTORY_LIMIT,
            "The change history reached the local database size limit"
        );
        Ok(buf)
    }
    pub fn journal(&self) -> Result<LanJournal> {
        Ok(LanJournal {
            header: self.header()?,
            entries: self.since(&Vector::new())?,
        })
    }

    pub fn bytes(&self) -> Result<Vec<u8>> {
        let mut buf = self.header()?;
        self.write_since(&Vector::new(), &mut buf)?;
        Ok(buf)
    }
    fn split_header(bytes: &[u8]) -> Result<(&[u8], &[u8])> {
        let mut src = bytes.strip_prefix(b"PPJ3").context(REPAIR)?;
        let length = u32::from_le_bytes(take(&mut src)?) as usize;
        src.split_at_checked(length)
            .context("Truncated peer history")
    }

    fn read_records(meta: &[u8], records: &[u8], route: &Route) -> Result<Self> {
        let mut vault = Self::batch(records, route)?;
        (vault.applied, vault.fingerprint) = serde_json::from_slice(meta)?;
        Ok(vault)
    }

    /// The background handoff is one sealed file.
    pub fn read(bytes: &[u8], route: &Route) -> Result<Self> {
        let (meta, records) = Self::split_header(bytes)?;
        Self::read_records(meta, records, route)
    }

    /// A fresh grant can exist before the first sync. Once populated the
    /// header is always separate from the immutable batches in SQLite.
    pub fn read_journal(journal: &LanJournal, route: &Route) -> Result<Self> {
        if journal.is_empty() {
            return Ok(Self::default());
        }
        let (meta, trailing) = Self::split_header(&journal.header)?;
        ensure!(trailing.is_empty(), "Invalid sync journal header");
        Self::read_records(meta, &journal.entries, route)
    }

    pub fn since(&self, known: &Vector) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        self.write_since(known, &mut data)?;

        Ok(data)
    }
    fn write_since(&self, known: &Vector, buf: &mut Vec<u8>) -> Result<()> {
        for (&id, &end) in &self.tip {
            let start = known.get(&id).copied().unwrap_or_default();
            if start >= end {
                continue;
            }
            for (&dot, entry) in self.entries.range((id, start + 1)..=(id, end)) {
                ensure!(
                    buf.len() + 108 + entry.packet.bytes.len() <= HISTORY_LIMIT,
                    "The change history reached the local database size limit"
                );
                buf.extend_from_slice(&encode_dot(dot));
                buf.extend_from_slice(&entry.signature);
                buf.extend_from_slice(entry.packet.stamp.as_bytes());
                buf.extend_from_slice(&u32::try_from(entry.packet.bytes.len())?.to_le_bytes());
                buf.extend_from_slice(&entry.packet.bytes);
            }
        }
        Ok(())
    }
    pub fn batch(bytes: &[u8], route: &Route) -> Result<Self> {
        Self::parse(bytes, &route.roster, &route.verifier)
    }

    fn parse(mut bytes: &[u8], roster: &Roster, verifier: &[u8; 32]) -> Result<Self> {
        let mut vault = Self::default();
        while !bytes.is_empty() {
            let dot = (
                Id::from_bytes(take(&mut bytes)?),
                u64::from_le_bytes(take(&mut bytes)?),
            );
            ensure!(dot.1 != 0, "Invalid change sequence");
            let signature = take(&mut bytes)?;
            let stamp = Id::from_bytes(take(&mut bytes)?);
            let length = u32::from_le_bytes(take(&mut bytes)?) as usize;
            let (payload, rest) = bytes
                .split_at_checked(length)
                .context("Truncated peer change")?;
            let entry = Entry {
                packet: Packet {
                    stamp,
                    bytes: payload.to_vec(),
                },
                signature,
            };
            entry.verify(roster, verifier, dot)?;
            vault.insert(dot, Arc::new(entry))?;
            bytes = rest;
        }
        Ok(vault)
    }
}

fn take<const N: usize>(src: &mut &[u8]) -> Result<[u8; N]> {
    let mut field = [0; N];
    src.read_exact(&mut field)?;
    Ok(field)
}

// A report may be applied after the editor has saved or changed membership.
// Cache immutable entries only, never the decision to accept a peer or merge.
pub(super) struct Batch(BatchData);

enum BatchData {
    Wire(Vec<u8>),
    Checked(Box<Checked>),
}

struct Checked {
    changes: Vault,
    group: Id,
    verifier: [u8; 32],
    authors: BTreeMap<Id, [u8; 32]>,
}

impl From<Vec<u8>> for Batch {
    fn from(bytes: Vec<u8>) -> Self {
        Self(BatchData::Wire(bytes))
    }
}

impl Batch {
    pub fn verify(&mut self, roster: &Roster, verifier: &[u8; 32]) -> Result<()> {
        if let BatchData::Wire(bytes) = &self.0
            && !bytes.is_empty()
        {
            let changes = Vault::parse(bytes, roster, verifier)?;
            let mut authors = BTreeMap::new();
            for &id in changes.tip.keys() {
                authors.insert(id, roster.member(id)?.author);
            }
            self.0 = BatchData::Checked(Box::new(Checked {
                changes,
                group: roster.group,
                verifier: *verifier,
                authors,
            }));
        }
        Ok(())
    }

    pub fn extend(&self, vault: &mut Vault, route: &Route) -> Result<bool> {
        match &self.0 {
            BatchData::Wire(bytes) if bytes.is_empty() => Ok(false),
            BatchData::Wire(bytes) => vault.extend(&Vault::batch(bytes, route)?),
            BatchData::Checked(batch) => {
                ensure!(
                    route.id() == batch.group && route.verifier == batch.verifier,
                    "Workspace identity changed during sync"
                );
                for (&id, author) in &batch.authors {
                    ensure!(
                        route.roster.member(id)?.author == *author,
                        "Change author changed during sync"
                    );
                }
                vault.extend(&batch.changes)
            }
        }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        matches!(&self.0, BatchData::Wire(bytes) if bytes.is_empty())
    }
}

#[test]
fn checked_batches_share_entries_and_require_the_same_verification_context() -> Result<()> {
    let profile = Profile::new("127.0.0.1:0".parse()?, "Desktop".into())?;
    let route = &profile.route;
    let mut doc = Workspace::default();
    doc.add_page("Shared", None);
    let mut source = Vault::default();
    source.capture(&profile, &doc)?;
    let mut batch = Batch::from(source.since(&Vector::new())?);
    batch.verify(&route.roster, &route.verifier)?;
    let mut forwarding = Vault::default();
    let mut live = Vault::default();
    assert!(batch.extend(&mut forwarding, route)?);
    assert!(batch.extend(&mut live, route)?);
    assert!(!batch.extend(&mut live, route)?);
    let (dot, entry) = forwarding.entries.first_key_value().unwrap();
    assert!(Arc::ptr_eq(entry, &live.entries[dot]));
    let mut changed = route.clone();
    changed.verifier[0] ^= 1;
    assert!(batch.extend(&mut live, &changed).is_err());
    let mut changed = route.clone();
    changed.roster.group = new_id();
    assert!(batch.extend(&mut live, &changed).is_err());
    let BatchData::Checked(checked) = &mut batch.0 else {
        panic!()
    };
    checked.authors.get_mut(&dot.0).unwrap()[0] ^= 1;
    assert!(batch.extend(&mut live, route).is_err());
    Ok(())
}
