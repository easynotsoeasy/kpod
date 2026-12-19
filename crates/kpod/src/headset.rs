//! Bluetooth headset buttons and disconnects, as btfd publishes them on
//! LIPC (`com.lab126.btfd`). The daemon feeds `lipc-wait-event` output
//! lines through [`parse_line`] and acts on what [`Headset::decide`] returns.
//!
//! Earbuds pick Play or Pause themselves; some (OnePlus Buds 4) send Play
//! for every tap regardless of the state btfd reports. So Play toggles and
//! Pause only ever pauses: taking an earbud out cannot start playback.

/// Presses closer together than this count as one.
pub const DEBOUNCE_MS: u64 = 400;

/// Arguments for `lipc-wait-event`: keep running, btfd events only.
pub const LISTEN_ARGS: [&str; 3] = [
    "-m",
    "com.lab126.btfd",
    "BTavrcpCommand,btavDisconnected,btavConnected",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtEvent {
    /// `BTavrcpCommand 0`
    Play,
    /// `BTavrcpCommand 1`
    Pause,
    /// Any other AVRCP command value (stop, next, previous, ...).
    OtherKey(i64),
    /// `btavDisconnected`: the headset's audio link dropped.
    Disconnected,
    /// `btavConnected`
    Connected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Resume,
    Pause,
    Ignore,
    /// Unmapped command value, for the debug log.
    Unknown(i64),
}

/// Player state the decision depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Player {
    pub playing: bool,
    /// There is something to resume (a current episode or a queue).
    pub has_episode: bool,
}

/// `headsetControls` and `pauseOnDisconnect` from config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub controls: bool,
    pub pause_on_disconnect: bool,
}

/// One `lipc-wait-event -m` output line, e.g. `BTavrcpCommand 0`.
pub fn parse_line(line: &str) -> Option<BtEvent> {
    let mut words = line.split_whitespace();
    match words.next()? {
        "BTavrcpCommand" => match words.next()?.parse::<i64>().ok()? {
            0 => Some(BtEvent::Play),
            1 => Some(BtEvent::Pause),
            n => Some(BtEvent::OtherKey(n)),
        },
        "btavDisconnected" => Some(BtEvent::Disconnected),
        "btavConnected" => Some(BtEvent::Connected),
        _ => None,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Headset {
    last_press_ms: Option<u64>,
}

impl Headset {
    pub fn decide(
        &mut self,
        event: BtEvent,
        now_ms: u64,
        player: Player,
        settings: Settings,
    ) -> Action {
        match event {
            BtEvent::Disconnected if settings.pause_on_disconnect && player.playing => {
                Action::Pause
            }
            BtEvent::Disconnected | BtEvent::Connected => Action::Ignore,
            BtEvent::OtherKey(n) => Action::Unknown(n),
            BtEvent::Play | BtEvent::Pause => {
                if !settings.controls {
                    return Action::Ignore;
                }
                if self
                    .last_press_ms
                    .is_some_and(|last| now_ms.saturating_sub(last) < DEBOUNCE_MS)
                {
                    return Action::Ignore;
                }
                self.last_press_ms = Some(now_ms);
                match (event, player.playing) {
                    // Play while playing: the earbuds' idea of the state is
                    // stale, and the user tapped to pause.
                    (_, true) => Action::Pause,
                    (BtEvent::Play, false) if player.has_episode => Action::Resume,
                    _ => Action::Ignore,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: Settings = Settings {
        controls: true,
        pause_on_disconnect: true,
    };
    const PLAYING: Player = Player {
        playing: true,
        has_episode: true,
    };
    const PAUSED: Player = Player {
        playing: false,
        has_episode: true,
    };
    const EMPTY: Player = Player {
        playing: false,
        has_episode: false,
    };

    #[test]
    fn parses_lipc_wait_event_lines() {
        assert_eq!(parse_line("BTavrcpCommand 0 "), Some(BtEvent::Play));
        assert_eq!(parse_line("BTavrcpCommand 1"), Some(BtEvent::Pause));
        assert_eq!(parse_line("BTavrcpCommand 3"), Some(BtEvent::OtherKey(3)));
        assert_eq!(parse_line("btavDisconnected "), Some(BtEvent::Disconnected));
        assert_eq!(parse_line("btavConnected"), Some(BtEvent::Connected));
        assert_eq!(parse_line("BTavrcpCommand"), None);
        assert_eq!(parse_line("BTavrcpCommand x"), None);
        assert_eq!(parse_line("BTstateChanged 1"), None);
        assert_eq!(parse_line(""), None);
    }

    #[test]
    fn play_toggles_and_pause_only_pauses() {
        let mut h = Headset::default();
        assert_eq!(h.decide(BtEvent::Play, 0, PAUSED, ON), Action::Resume);
        assert_eq!(h.decide(BtEvent::Play, 1_000, PLAYING, ON), Action::Pause);
        assert_eq!(h.decide(BtEvent::Pause, 2_000, PLAYING, ON), Action::Pause);
        assert_eq!(
            h.decide(BtEvent::Pause, 3_000, PAUSED, ON),
            Action::Ignore,
            "earbud out while paused never starts playback"
        );
    }

    #[test]
    fn earbud_out_then_in_pauses_then_resumes() {
        let mut h = Headset::default();
        assert_eq!(h.decide(BtEvent::Pause, 0, PLAYING, ON), Action::Pause);
        assert_eq!(h.decide(BtEvent::Play, 5_000, PAUSED, ON), Action::Resume);
    }

    #[test]
    fn nothing_to_resume_is_ignored() {
        let mut h = Headset::default();
        assert_eq!(h.decide(BtEvent::Play, 0, EMPTY, ON), Action::Ignore);
    }

    #[test]
    fn presses_within_400ms_count_once() {
        let mut h = Headset::default();
        assert_eq!(h.decide(BtEvent::Play, 10_000, PAUSED, ON), Action::Resume);
        assert_eq!(
            h.decide(BtEvent::Pause, 10_399, PLAYING, ON),
            Action::Ignore
        );
        assert_eq!(h.decide(BtEvent::Play, 10_300, PLAYING, ON), Action::Ignore);
        assert_eq!(h.decide(BtEvent::Play, 10_400, PLAYING, ON), Action::Pause);
    }

    #[test]
    fn controls_off_ignores_buttons_but_not_disconnect() {
        let off = Settings {
            controls: false,
            pause_on_disconnect: true,
        };
        let mut h = Headset::default();
        assert_eq!(h.decide(BtEvent::Play, 0, PAUSED, off), Action::Ignore);
        assert_eq!(
            h.decide(BtEvent::Pause, 1_000, PLAYING, off),
            Action::Ignore
        );
        assert_eq!(
            h.decide(BtEvent::Disconnected, 2_000, PLAYING, off),
            Action::Pause
        );
    }

    #[test]
    fn disconnect_pauses_only_when_playing_and_enabled() {
        let mut h = Headset::default();
        assert_eq!(
            h.decide(BtEvent::Disconnected, 0, PLAYING, ON),
            Action::Pause
        );
        assert_eq!(
            h.decide(BtEvent::Disconnected, 0, PAUSED, ON),
            Action::Ignore
        );
        let keep = Settings {
            controls: true,
            pause_on_disconnect: false,
        };
        assert_eq!(
            h.decide(BtEvent::Disconnected, 0, PLAYING, keep),
            Action::Ignore
        );
    }

    #[test]
    fn reconnect_never_resumes() {
        let mut h = Headset::default();
        assert_eq!(h.decide(BtEvent::Connected, 0, PAUSED, ON), Action::Ignore);
    }

    #[test]
    fn disconnect_is_not_debounced_by_a_recent_press() {
        let mut h = Headset::default();
        assert_eq!(h.decide(BtEvent::Play, 0, PAUSED, ON), Action::Resume);
        assert_eq!(
            h.decide(BtEvent::Disconnected, 100, PLAYING, ON),
            Action::Pause
        );
    }

    #[test]
    fn other_keys_are_reported_not_mapped() {
        let mut h = Headset::default();
        assert_eq!(
            h.decide(BtEvent::OtherKey(3), 0, PLAYING, ON),
            Action::Unknown(3)
        );
        assert_eq!(
            h.decide(BtEvent::Play, 100, PAUSED, ON),
            Action::Resume,
            "an unknown key does not debounce the next press"
        );
    }
}
