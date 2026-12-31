//! Symmetric LAN replication. Each paired device has its own TLS identity,
//! membership signing key and change sequence. A background worker only
//! receives a transport grant and previously sealed edits.
mod activity;
pub mod background;
#[cfg(any(windows, target_os = "linux"))]
pub mod config;
pub mod discovery;
mod exchange;
mod journal;
mod membership;
pub mod merge;
pub mod paths;
mod protocol;
mod sealed;
#[cfg(any(windows, target_os = "linux"))]
pub mod shortcuts;
mod transport;
mod vault;
pub use activity::Activity;
use exchange::PendingMerge;
pub use exchange::{
    Applied, Committed, Delivery, Report, Round, Session, Snapshot, Staged, apply, prepare, resolve,
};
pub use journal::Review;
pub use membership::{Peer, Profile, valid_device_name};
use membership::{Roster, Route};
pub use protocol::{Answer, Incoming, Listener, Pending, Stop, pairing};
use sealed::Packet;
pub use transport::allowed;
use vault::Vault;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use parchment_core::{
    model::{Id, Workspace, new_id},
    storage::LanJournal,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

pub const PORT: u16 = 35981;
// One advertised endpoint for every LAN identity, including saved routes.
fn endpoint(mut addr: SocketAddr) -> SocketAddr {
    addr.set_port(PORT);
    addr
}
const VERSION: u8 = 7;
const MAX_WIRE: usize = 256 * 1024 * 1024;
const MAX_PACKET: usize = MAX_WIRE + sealed::OVERHEAD;
const MAX_JSON: usize = 512 * 1024 * 1024;
const REPAIR: &str = "This workspace needs a new peer pairing. Disconnect and pair again.";

#[derive(Clone, Serialize, Deserialize)]
struct Token([u8; 32]);
impl PartialEq for Token {
    fn eq(&self, other: &Self) -> bool {
        bool::from(self.0.ct_eq(&other.0))
    }
}
impl Drop for Token {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}
impl Token {
    fn new() -> Result<Self> {
        let mut bytes = Self([0; 32]);
        SystemRandom::new()
            .fill(&mut bytes.0)
            .map_err(|_| anyhow::anyhow!("Cannot generate a device key"))?;
        Ok(bytes)
    }
}

/// Exchanged privately after both people approve the invitation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    pub name: String,
    pub device: String,
    pub id: Id,
    pub merged_sources: BTreeSet<Id>,
}

impl WorkspaceInfo {
    fn new(profile: &Profile, doc: &Workspace, device: Id) -> Result<Self> {
        Ok(Self {
            name: doc.name().to_owned(),
            device: profile.route.roster.name(device).to_owned(),
            id: doc
                .library
                .workspace_id
                .context("Missing workspace identity")?,
            merged_sources: doc.library.merged_sources.clone(),
        })
    }
}

pub struct Joined {
    pub profile: Profile,
    pub workspace: Workspace,
    pub base: LanJournal,
}

impl Joined {
    /// Stage the local import and its signed change together. If validation or
    /// journal encoding fails, the received replica is still usable as-is.
    pub fn merge_source(&mut self, source: &Workspace, source_id: Id) -> Result<()> {
        let mut candidate = self.workspace.clone();
        candidate.merge_from(source, source_id)?;
        let mut vault = Vault::read_journal(&self.base, &self.profile.route)?;
        vault.capture(&self.profile, &candidate)?;
        let base = vault.journal()?;
        self.workspace = candidate;
        self.base = base;
        Ok(())
    }
}

/// Run the desktop per-user helper independently of any desktop runtime.
#[cfg(any(target_os = "linux", windows))]
pub fn run_daemon() -> Result<()> {
    background::run()
}

#[cfg(test)]
mod tests;
