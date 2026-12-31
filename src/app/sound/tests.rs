use super::*;
use chrono::TimeDelta;

#[test]
fn a_batch_sounds_once_including_snoozes_and_workspace_edits() {
    let mut audio = Player::default();
    let now = "2026-12-13T10:00:00".parse::<NaiveDateTime>().unwrap();
    let first = reminders::Alert {
        page: Id::new_v4(),
        collection: None,
        block: Some(Id::new_v4()),
        field: None,
        occurrence: now.date(),
        trigger: now,
        snoozed: false,
    };
    // Reopening a workspace or unlocking it does not replay the backlog.
    assert!(!audio.observe(&[first], now));
    let moved = reminders::Alert {
        page: Id::new_v4(),
        ..first
    };
    assert!(!audio.observe(&[moved], now));
    let second = reminders::Alert {
        block: Some(Id::new_v4()),
        ..moved
    };
    let third = reminders::Alert {
        block: Some(Id::new_v4()),
        ..moved
    };
    assert!(audio.observe(&[moved, second, third], now));
    assert!(!audio.observe(&[third, second, moved], now));
    assert!(!audio.observe(&[third], now));
    let later = now + TimeDelta::minutes(15);
    let snoozed = reminders::Alert {
        trigger: later,
        ..second
    };
    assert!(audio.observe(&[snoozed, third], later));
    assert!(!audio.observe(&[snoozed, third], later));
}

#[test]
fn mute_zero_volume_and_disabled_events_do_not_start_players() {
    let mut player = Player::default();
    let default = Settings::default();
    assert!(default.reminders && default.errors && !default.confirmations);
    player.notice(default, true);
    player.notice(
        Settings {
            errors: false,
            ..default
        },
        false,
    );
    for settings in [
        Settings {
            volume: 0,
            ..default
        },
        Settings {
            muted: true,
            ..default
        },
    ] {
        player.start(settings);
        player.notice(settings, false);
        assert!(!settings.audible());
    }
    assert!(player.running.is_none());
}

#[test]
fn playback_failure_is_reported_without_blocking_the_ui() {
    let mut player = Player::default();
    let (tx, rx) = mpsc::channel();
    player.running = Some(rx);
    assert!(player.busy());
    tx.send(false).unwrap();
    assert!(!player.busy());
    assert!(player.unavailable);
    #[cfg(target_os = "linux")]
    assert!(!stream(
        &mut Command::new("/no-such-parchment-player"),
        &[1, 2]
    ));
}
