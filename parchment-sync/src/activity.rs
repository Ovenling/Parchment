//! Per-listener activity. Sync uses short requests rather than a persistent
//! connection, so a successful check-in and an open transfer are distinct.
use super::*;
use std::sync::{Mutex, Weak};

// Allow two missed 30-second polling intervals plus scheduling jitter.
const RECENT: Duration = Duration::from_secs(75);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    /// Distinct authenticated devices currently exchanging data.
    pub connected: usize,
    /// Distinct devices with a successful exchange in the last 75 seconds.
    /// A device may be both connected and recent.
    pub recent: usize,
    /// Devices currently connected or recently seen, counted only once.
    pub online: usize,
    pub last_success: Option<Instant>,
}

#[derive(Default)]
struct Device {
    active: usize,
    success: Option<Instant>,
    // Track the actual snapshot sent or received without retaining its data.
    snapshot: Weak<Workspace>,
}

impl Device {
    fn recent(&self, now: Instant) -> bool {
        self.success
            .is_some_and(|time| now.saturating_duration_since(time) < RECENT)
    }
}

#[derive(Default)]
pub(super) struct Presence {
    devices: BTreeMap<Id, Device>,
    arrivals: Vec<Id>,
}

impl Presence {
    fn begin(&mut self, id: Id) {
        self.devices.entry(id).or_default().active += 1;
    }

    pub(super) fn activity(&self, now: Instant) -> Activity {
        let mut activity = Activity::default();
        for device in self.devices.values() {
            let connected = device.active > 0;
            let recent = device.recent(now);
            activity.connected += usize::from(connected);
            activity.recent += usize::from(recent);
            activity.online += usize::from(connected || recent);
            activity.last_success = activity.last_success.max(device.success);
        }
        activity
    }

    pub(super) fn up_to_date(&self, now: Instant, doc: &Arc<Workspace>) -> bool {
        let mut any = false;
        let current = Arc::downgrade(doc);
        for device in self.devices.values() {
            if device.active > 0 {
                return false;
            }
            if device.recent(now) {
                if !device.snapshot.ptr_eq(&current) {
                    return false;
                }
                any = true;
            }
        }
        any
    }

    pub(super) fn take_connections(&mut self) -> Vec<Id> {
        std::mem::take(&mut self.arrivals)
    }

    fn finish(&mut self, id: Id, now: Instant, delivered: Option<Weak<Workspace>>) {
        let device = self.devices.get_mut(&id).expect("active exchange");
        device.active -= 1;
        if let Some(snapshot) = delivered {
            if !device.recent(now) && !self.arrivals.contains(&id) {
                self.arrivals.push(id);
            }
            device.success = Some(now);
            device.snapshot = snapshot;
        } else {
            device.snapshot = Weak::new();
        }
    }
}

/// All exits release the active count, including a cancelled or rejected
/// upload. Only a completed transfer refreshes the successful check-in.
pub(super) struct Exchange<'a> {
    presence: &'a Mutex<Presence>,
    wake: &'a dyn Fn(),
    peer: Id,
    pub(super) delivered: Option<Weak<Workspace>>,
}

impl<'a> Exchange<'a> {
    pub(super) fn begin(presence: &'a Mutex<Presence>, wake: &'a dyn Fn(), peer: Id) -> Self {
        presence.lock().unwrap().begin(peer);
        wake();
        Self {
            presence,
            wake,
            peer,
            delivered: None,
        }
    }
}

impl Drop for Exchange<'_> {
    fn drop(&mut self) {
        self.presence
            .lock()
            .unwrap()
            .finish(self.peer, Instant::now(), self.delivered.take());
        (self.wake)();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_transfers_count_once_and_reconnect_after_inactivity() {
        let mut state = Presence::default();
        let id = new_id();
        let doc = Arc::new(Workspace::default());
        let now = Instant::now();
        state.begin(id);
        state.begin(id);
        assert_eq!(state.activity(now).connected, 1);
        assert_eq!(state.activity(now).online, 1);
        assert_eq!(state.activity(now).recent, 0);
        state.finish(id, now, Some(Arc::downgrade(&doc)));
        assert_eq!(state.take_connections(), [id]);
        assert!(!state.up_to_date(now, &doc));
        assert_eq!(state.activity(now).connected, 1);
        assert_eq!(state.activity(now).online, 1);
        let later = now + Duration::from_secs(30);
        state.finish(id, later, Some(Arc::downgrade(&doc)));
        assert!(state.take_connections().is_empty());
        assert!(state.up_to_date(later, &doc));
        assert_eq!(state.activity(later).connected, 0);
        assert_eq!(state.activity(later).recent, 1);
        assert_eq!(state.activity(later).online, 1);
        let expired = later + RECENT;
        assert!(!state.up_to_date(expired, &doc));
        assert_eq!(state.activity(expired).recent, 0);
        assert_eq!(state.activity(expired).online, 0);
        assert_eq!(state.activity(expired).last_success, Some(later));
        state.begin(id);
        state.finish(id, expired, None);
        assert!(state.take_connections().is_empty());
        assert_eq!(state.activity(expired).last_success, Some(later));
        state.begin(id);
        state.finish(id, expired, Some(Arc::downgrade(&doc)));
        assert_eq!(state.take_connections(), [id]);
    }
}
