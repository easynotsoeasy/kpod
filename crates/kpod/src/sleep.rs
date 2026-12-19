//! Sleep timer. Runs in the daemon so it keeps working while the screen
//! saver is up and the WAF is not running.
//!
//! Every method takes the current time (`now_ms`, unix milliseconds) from the
//! caller, so tests drive the clock directly. The playback loop calls
//! [`SleepTimer::tick`] for each decoded frame with the frame's position and
//! gets back a volume gain (the fade) and whether to stop.

use serde::{Deserialize, Serialize};

/// Length of the fade before a timed or end-of-chapter stop.
pub const FADE_MS: u64 = 10_000;

/// Minutes offered in the picker.
pub const PICKER_MINUTES: [u64; 5] = [15, 30, 45, 60, 90];

#[derive(Debug, Clone, PartialEq)]
pub enum SleepMode {
    /// Stop at a wall-clock deadline.
    Timer { deadline_ms: u64, minutes: u64 },
    /// Let the episode finish, then stop instead of advancing.
    EndOfEpisode,
    /// Stop at `end_ms`, the end of the chapter that was playing when the
    /// timer was set (or after the last seek). `starts` are chapter start
    /// times in seconds.
    EndOfChapter {
        starts: Vec<u64>,
        duration: u64,
        end_ms: u64,
    },
}

/// What the playback loop should do with the next frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tick {
    /// Multiply samples by this (1.0 = unchanged).
    pub gain: f32,
    /// Stop playback before writing the frame.
    pub stop: bool,
}

impl Tick {
    pub const PLAY: Tick = Tick {
        gain: 1.0,
        stop: false,
    };
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SleepTimer {
    pub mode: Option<SleepMode>,
}

/// Sleep state in status.json.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SleepView {
    /// `""` (off), `"timer"`, `"episode"`, or `"chapter"`.
    pub mode: String,
    /// Timer deadline, unix seconds; the WAF counts down from it.
    pub deadline: Option<u64>,
    /// Minutes the timer was set for.
    pub minutes: u64,
    /// Chapter end, seconds into the episode.
    pub chapter_end: Option<u64>,
    /// Show the short test option in the picker (`debugSleep` config).
    #[serde(default)]
    pub debug: bool,
}

/// End (ms) of the chapter containing `pos_ms`; the episode end after the
/// last chapter. `None` without chapters or when nothing follows.
pub fn chapter_end_ms(starts: &[u64], duration: u64, pos_ms: u64) -> Option<u64> {
    let pos = pos_ms / 1000;
    let next = starts.iter().copied().filter(|s| *s > pos).min();
    match next {
        Some(s) => Some(s * 1000),
        None if !starts.is_empty() && duration > pos => Some(duration * 1000),
        None => None,
    }
}

/// Fade gain for `remaining_ms` left: 1.0 until the last [`FADE_MS`], then a
/// squared ramp to 0 (sounds smoother than linear).
pub fn fade_gain(remaining_ms: u64) -> f32 {
    if remaining_ms >= FADE_MS {
        return 1.0;
    }
    let r = remaining_ms as f32 / FADE_MS as f32;
    r * r
}

impl SleepTimer {
    pub fn set_minutes(&mut self, minutes: u64, now_ms: u64) {
        self.mode = Some(SleepMode::Timer {
            deadline_ms: now_ms + minutes * 60_000,
            minutes,
        });
    }

    pub fn set_end_of_episode(&mut self) {
        self.mode = Some(SleepMode::EndOfEpisode);
    }

    /// Stop at the end of the chapter playing at `pos_ms`.
    pub fn set_end_of_chapter(
        &mut self,
        starts: Vec<u64>,
        duration: u64,
        pos_ms: u64,
    ) -> Result<(), String> {
        let end_ms = chapter_end_ms(&starts, duration, pos_ms)
            .ok_or_else(|| "this episode has no chapters".to_string())?;
        self.mode = Some(SleepMode::EndOfChapter {
            starts,
            duration,
            end_ms,
        });
        Ok(())
    }

    pub fn cancel(&mut self) {
        self.mode = None;
    }

    /// Drop a timer whose deadline passed while paused: nothing to stop and
    /// no rewind, and the next play does not stop at once. A paused timer
    /// keeps counting by the clock. True when it was dropped.
    pub fn expire(&mut self, now_ms: u64) -> bool {
        if let Some(SleepMode::Timer { deadline_ms, .. }) = self.mode {
            if deadline_ms <= now_ms {
                self.mode = None;
                return true;
            }
        }
        false
    }

    /// A seek moves an end-of-chapter stop to the chapter now playing.
    pub fn on_seek(&mut self, pos_ms: u64) {
        if let Some(SleepMode::EndOfChapter {
            starts,
            duration,
            end_ms,
        }) = &mut self.mode
        {
            match chapter_end_ms(starts, *duration, pos_ms) {
                Some(end) => *end_ms = end,
                None => self.mode = None,
            }
        }
    }

    /// Decide for a frame at `pos_ms` into the episode.
    pub fn tick(&self, now_ms: u64, pos_ms: u64) -> Tick {
        match &self.mode {
            Some(SleepMode::Timer { deadline_ms, .. }) => {
                let left = deadline_ms.saturating_sub(now_ms);
                Tick {
                    gain: fade_gain(left),
                    stop: left == 0,
                }
            }
            Some(SleepMode::EndOfChapter { end_ms, .. }) => {
                let left = end_ms.saturating_sub(pos_ms);
                Tick {
                    gain: fade_gain(left),
                    stop: left == 0,
                }
            }
            Some(SleepMode::EndOfEpisode) | None => Tick::PLAY,
        }
    }

    /// True when a natural end of the episode should stop playback rather
    /// than advance.
    pub fn stops_at_episode_end(&self) -> bool {
        matches!(self.mode, Some(SleepMode::EndOfEpisode))
    }

    pub fn view(&self, debug: bool) -> SleepView {
        let mut view = SleepView {
            debug,
            ..SleepView::default()
        };
        match &self.mode {
            None => {}
            Some(SleepMode::Timer {
                deadline_ms,
                minutes,
            }) => {
                view.mode = "timer".into();
                view.deadline = Some(deadline_ms.div_ceil(1000));
                view.minutes = *minutes;
            }
            Some(SleepMode::EndOfEpisode) => view.mode = "episode".into(),
            Some(SleepMode::EndOfChapter { end_ms, .. }) => {
                view.mode = "chapter".into();
                view.chapter_end = Some(end_ms / 1000);
            }
        }
        view
    }
}

/// Position to save after a sleep stop: `rewind` seconds earlier, so the
/// listener can catch what they missed while falling asleep.
pub fn resume_position(stopped_at: u64, rewind: u64) -> u64 {
    stopped_at.saturating_sub(rewind)
}

/// Scale interleaved 16-bit samples in place.
pub fn apply_gain(samples: &mut [i16], gain: f32) {
    if gain >= 1.0 {
        return;
    }
    let gain = gain.max(0.0);
    for s in samples.iter_mut() {
        *s = (*s as f32 * gain) as i16;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_800_000_000_000;

    #[test]
    fn timer_plays_fades_then_stops() {
        let mut t = SleepTimer::default();
        t.set_minutes(15, T0);
        assert_eq!(t.tick(T0, 0), Tick::PLAY);
        let before_fade = T0 + 15 * 60_000 - FADE_MS - 1;
        assert_eq!(t.tick(before_fade, 0).gain, 1.0);
        let mid = t.tick(T0 + 15 * 60_000 - FADE_MS / 2, 0);
        assert!(!mid.stop);
        assert!((mid.gain - 0.25).abs() < 0.01, "{mid:?}");
        let near = t.tick(T0 + 15 * 60_000 - 100, 0);
        assert!(near.gain < 0.01 && !near.stop);
        assert!(t.tick(T0 + 15 * 60_000, 0).stop);
        assert!(t.tick(T0 + 20 * 60_000, 0).stop, "late ticks still stop");
    }

    #[test]
    fn expired_timer_is_dropped_before_the_next_play() {
        let mut t = SleepTimer::default();
        t.set_minutes(1, T0);
        assert!(!t.expire(T0 + 59_999));
        assert!(t.mode.is_some());
        assert!(t.expire(T0 + 60_000));
        assert_eq!(t.tick(T0 + 60_000, 0), Tick::PLAY);
        t.set_end_of_episode();
        assert!(!t.expire(T0 + 99_000_000), "only timers expire");
    }

    #[test]
    fn timer_keeps_counting_through_a_pause() {
        let mut t = SleepTimer::default();
        t.set_minutes(30, T0);
        let deadline = t.view(false).deadline;
        // Paused from minute 5 to minute 20: no ticks, nothing cancels it.
        assert!(!t.expire(T0 + 20 * 60_000), "still running after the pause");
        assert_eq!(t.view(false).deadline, deadline, "pause does not move it");
        // Resumed: the fade starts 10 s before the original deadline.
        assert_eq!(t.tick(T0 + 20 * 60_000, 0), Tick::PLAY);
        assert!(t.tick(T0 + 30 * 60_000 - FADE_MS / 2, 0).gain < 1.0);
        assert!(t.tick(T0 + 30 * 60_000, 0).stop);
    }

    #[test]
    fn running_out_while_paused_just_clears_it() {
        let mut t = SleepTimer::default();
        t.set_minutes(1, T0);
        assert!(t.expire(T0 + 61_000));
        assert_eq!(
            t.view(false),
            SleepView::default(),
            "button goes back to Sleep"
        );
        assert_eq!(
            t.tick(T0 + 62_000, 0),
            Tick::PLAY,
            "next play is not stopped"
        );
    }

    #[test]
    fn timer_ignores_playback_position() {
        let mut t = SleepTimer::default();
        t.set_minutes(1, T0);
        assert_eq!(t.tick(T0 + 1000, 3_000_000), Tick::PLAY);
        assert!(t.tick(T0 + 60_000, 0).stop);
    }

    #[test]
    fn end_of_episode_never_stops_mid_episode_and_blocks_advance() {
        let mut t = SleepTimer::default();
        t.set_end_of_episode();
        assert_eq!(t.tick(T0 + 99_000_000, 5_000_000), Tick::PLAY);
        assert!(t.stops_at_episode_end());
        t.cancel();
        assert!(!t.stops_at_episode_end());
        assert_eq!(t.view(false).mode, "");
    }

    #[test]
    fn end_of_chapter_stops_at_the_next_chapter_start() {
        let mut t = SleepTimer::default();
        let starts = vec![0, 300, 900];
        t.set_end_of_chapter(starts, 1200, 400_000).unwrap();
        assert_eq!(t.view(false).chapter_end, Some(900));
        assert_eq!(t.tick(T0, 800_000).gain, 1.0);
        let fading = t.tick(T0, 895_000);
        assert!(fading.gain < 1.0 && !fading.stop);
        assert!(t.tick(T0, 900_000).stop);
    }

    #[test]
    fn last_chapter_ends_with_the_episode() {
        let mut t = SleepTimer::default();
        t.set_end_of_chapter(vec![0, 300, 900], 1200, 1_000_000)
            .unwrap();
        assert_eq!(t.view(false).chapter_end, Some(1200));
        assert!(t.tick(T0, 1_200_000).stop);
    }

    #[test]
    fn seek_reanchors_end_of_chapter() {
        let mut t = SleepTimer::default();
        t.set_end_of_chapter(vec![0, 300, 900], 1200, 10_000)
            .unwrap();
        assert_eq!(t.view(false).chapter_end, Some(300));
        t.on_seek(950_000);
        assert_eq!(t.view(false).chapter_end, Some(1200));
        assert!(
            !t.tick(T0, 950_000).stop,
            "seeking past the old end does not stop at once"
        );
        t.on_seek(100_000);
        assert_eq!(t.view(false).chapter_end, Some(300));
    }

    #[test]
    fn end_of_chapter_needs_chapters() {
        let mut t = SleepTimer::default();
        assert!(t.set_end_of_chapter(Vec::new(), 1200, 0).is_err());
        assert!(t.mode.is_none());
    }

    #[test]
    fn view_reports_deadline_in_seconds() {
        let mut t = SleepTimer::default();
        t.set_minutes(30, T0 + 500);
        let v = t.view(true);
        assert_eq!(v.mode, "timer");
        assert_eq!(v.minutes, 30);
        assert_eq!(v.deadline, Some((T0 + 500 + 30 * 60_000).div_ceil(1000)));
        assert!(v.debug);
    }

    #[test]
    fn resume_rewinds_and_clamps() {
        assert_eq!(resume_position(100, 30), 70);
        assert_eq!(resume_position(10, 30), 0);
        assert_eq!(resume_position(100, 0), 100);
    }

    #[test]
    fn gain_scales_samples() {
        let mut s = [1000i16, -1000, i16::MAX, i16::MIN];
        apply_gain(&mut s, 1.0);
        assert_eq!(s, [1000, -1000, i16::MAX, i16::MIN]);
        apply_gain(&mut s, 0.5);
        assert_eq!(s[0], 500);
        assert_eq!(s[1], -500);
        apply_gain(&mut s, 0.0);
        assert_eq!(s, [0, 0, 0, 0]);
    }

    #[test]
    fn fade_curve() {
        assert_eq!(fade_gain(FADE_MS), 1.0);
        assert_eq!(fade_gain(0), 0.0);
        assert!(fade_gain(FADE_MS / 2) < 0.5);
    }
}
