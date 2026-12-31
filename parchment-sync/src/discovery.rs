//! Untrusted link-local hints. Ordinary sync advertises only public transport
//! coordinates. An unlocked foreground visit has its own short-lived identity.
use super::*;
use std::net::Ipv4Addr;

#[cfg(any(target_os = "linux", target_os = "android", windows))]
mod transport;

const SCAN_TIME: Duration = Duration::from_millis(680);

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Visitor {
    pub name: String,
    pub auth: String,
    pub linked: Option<Id>,
}

#[derive(Serialize, Deserialize)]
struct Hint {
    version: u8,
    id: Id,
    port: u16,
    cert: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    visitor: Option<Visitor>,
}

impl Hint {
    fn parse(from: SocketAddr, data: &[u8]) -> Option<(SocketAddr, Self)> {
        let hint: Hint = serde_json::from_slice(data).ok()?;
        if hint.version != VERSION
            || hint.id.is_nil()
            || hint.port != PORT
            || !allowed(from.ip())
            || !matches!(B64.decode(&hint.cert),Ok(bytes) if (1..=720).contains(&bytes.len()))
        {
            return None;
        }
        if let Some(v) = &hint.visitor {
            membership::valid_name(&v.name).ok()?;
            if !matches!(B64.decode(&v.auth),Ok(bytes) if bytes.len()==32)
                || v.linked.is_some_and(|id| id.is_nil())
            {
                return None;
            }
        }
        Some((SocketAddr::new(from.ip(), hint.port), hint))
    }
}

/// A device currently open to invitations. Names are labels, never keys.
#[derive(Clone)]
pub struct Nearby {
    pub(crate) addr: SocketAddr,
    pub(crate) id: Id,
    pub(crate) cert: String,
    pub(crate) visitor: Visitor,
}

impl Nearby {
    pub fn name(&self) -> &str {
        &self.visitor.name
    }
    pub fn id(&self) -> Id {
        self.id
    }
    pub fn linked(&self) -> Option<Id> {
        self.visitor.linked
    }
}

pub struct Advertisement(transport::Beacon);

impl Advertisement {
    pub fn active(&self) -> bool {
        self.0.active()
    }

    pub(crate) fn start(addr: SocketAddr, id: Id, cert: &[u8]) -> Result<Self> {
        Self::announce(
            addr,
            Hint {
                version: VERSION,
                id,
                port: PORT,
                cert: B64.encode(cert),
                visitor: None,
            },
        )
    }
    pub(crate) fn visit(peer: &Nearby) -> Result<Self> {
        Self::announce(
            peer.addr,
            Hint {
                version: VERSION,
                id: peer.id,
                port: PORT,
                cert: peer.cert.clone(),
                visitor: Some(peer.visitor.clone()),
            },
        )
    }
    fn announce(addr: SocketAddr, hint: Hint) -> Result<Self> {
        Ok(Self(transport::Beacon::start(
            addr,
            serde_json::to_vec(&hint)?,
        )?))
    }
    pub fn share(host: &Profile) -> Result<Self> {
        Self::start(host.addr, host.id(), &host.route.identity.cert)
    }
}

#[cfg(any(target_os = "linux", target_os = "android", windows))]
pub fn device_address(saved: Option<SocketAddr>) -> Result<SocketAddr> {
    // Never save a loopback fallback when the network is temporarily down.
    // An existing local-only listener stays local when resumed unattended.
    let ip = if cfg!(test) || saved.is_some_and(|a| a.ip().is_loopback()) {
        Ipv4Addr::LOCALHOST.into()
    } else {
        transport::preferred_ip(saved.map(|a| a.ip()))
            .context("Connect to a local network to share this workspace")?
    };
    Ok(SocketAddr::new(ip, PORT))
}

#[cfg(any(target_os = "linux", target_os = "android", windows))]
pub fn scan(local: &Nearby) -> Result<Vec<Nearby>> {
    let mut hosts = BTreeMap::new();
    transport::scan_on(local.addr.ip(), SCAN_TIME, |source, bytes| {
        if hosts.len() < 64
            && let Some((addr, hint)) = Hint::parse(source, bytes)
            && let Some(visitor) = hint.visitor
        {
            hosts.insert(
                hint.id,
                Nearby {
                    addr,
                    id: hint.id,
                    cert: hint.cert,
                    visitor,
                },
            );
        }
    })?;
    Ok(hosts.into_values().collect())
}

#[cfg(any(target_os = "linux", target_os = "android", windows))]
pub(crate) fn rediscover(id: Id, cert: &[u8], old: SocketAddr) -> Result<SocketAddr> {
    let expected = B64.encode(cert);
    let mut found = None;
    let receive = |from, bytes: &[u8]| {
        if let Some((addr, hint)) = Hint::parse(from, bytes)
            && hint.visitor.is_none()
            && hint.id == id
            && hint.cert == expected
            && addr != old
            && addr.ip().is_loopback() == old.ip().is_loopback()
        {
            found = Some(addr);
        }
    };
    if old.ip().is_loopback() {
        transport::scan_loopback(SCAN_TIME, receive)?;
    } else {
        transport::scan(SCAN_TIME, receive)?;
    }
    found.context("The paired device isn’t reachable on this network.")
}

#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
pub(crate) fn rediscover(_: Id, _: &[u8], _: SocketAddr) -> Result<SocketAddr> {
    bail!("The paired device isn’t reachable.")
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_and_saved_listeners_use_one_port() -> Result<()> {
        assert_eq!(device_address(None)?.port(), 35981);
        for (saved, expected) in [(0, PORT), (45981, PORT), (51123, PORT)] {
            let addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), saved);
            assert_eq!(device_address(Some(addr))?.port(), expected);
        }
        Ok(())
    }

    #[test]
    fn background_beacons_are_anonymous_and_only_foreground_visits_can_pair() -> Result<()> {
        let addr = device_address(None)?;
        let profile = Profile::new(addr, "Jam Tart".into())?;
        let _background = Advertisement::share(&profile)?;
        let local = pairing::Browser::open(addr, "Maple Crepe".into(), None, || {})?;
        let visitor = pairing::Browser::open(addr, profile.name().into(), Some(&profile), || {})?;
        let found = scan(local.local())?;
        assert!(!found.iter().any(|p| p.id() == profile.id()));
        let item = found
            .iter()
            .find(|p| p.id() == visitor.local().id())
            .unwrap();
        assert_eq!(item.linked(), Some(profile.id()));
        assert_eq!(item.name(), "Jam Tart");
        let old = item.id();
        drop(visitor);
        assert!(!scan(local.local())?.iter().any(|p| p.id() == old));
        Ok(())
    }

    #[test]
    fn discovery_uses_the_packet_source_and_rejects_invalid_or_misleading_labels() -> Result<()> {
        let addr: SocketAddr = "192.168.1.4:65500".parse()?;
        let mut hint = Hint {
            version: VERSION,
            id: new_id(),
            port: PORT,
            cert: B64.encode([1; 32]),
            visitor: Some(Visitor {
                name: "Honey Bun".into(),
                auth: B64.encode([2; 32]),
                linked: None,
            }),
        };
        let data = serde_json::to_vec(&hint)?;
        let found = Hint::parse(addr, &data).unwrap().0;
        assert_eq!(found.ip(), addr.ip());
        assert_eq!(found.port(), PORT);
        hint.port = 51123;
        assert!(Hint::parse(addr, &serde_json::to_vec(&hint)?).is_none());
        hint.port = PORT;
        assert!(Hint::parse("192.0.2.1:1234".parse()?, &data).is_none());
        for name in [
            "",
            " ",
            "Bun\nConfirm",
            "Cake ",
            "Jam\u{202e}Tart",
            &"x".repeat(97),
        ] {
            hint.visitor.as_mut().unwrap().name = name.to_owned();
            assert!(Hint::parse(addr, &serde_json::to_vec(&hint)?).is_none());
        }
        Ok(())
    }
}
