//! Daemon settings at `/mnt/us/kpod/var/config.json`.
//!
//! `maxEpisodes` caps auto-queue and how many downloaded files are kept
//! outside the play queue. `compact` is the player chrome. `transcriptApi`
//! is the optional transcript service; empty disables it. `gst` picks the
//! gst-launch version (empty = auto). `autoQueueLatest` (default true) lets
//! an OPML sync queue each feed's newest episode. A missing or
//! corrupt file loads defaults. `save` writes a temp file and renames it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

fn default_true() -> bool {
    true
}

fn default_rewind() -> u64 {
    30
}

/// Default global episode cap (newest N across all feeds).
pub fn default_max_episodes() -> u64 {
    20
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(default = "default_max_episodes")]
    pub max_episodes: u64,
    /// Player chrome: true shows only the button row.
    #[serde(default)]
    pub compact: bool,
    /// Base URL of an online transcript service. Empty disables it.
    /// kpod calls `GET {transcriptApi}?url={audio}&id={episode}`.
    #[serde(default)]
    pub transcript_api: String,
    /// Private RSS feed containing only episodes prepared by the server.
    #[serde(default)]
    pub queue_url: String,
    /// Bearer token for changing the server-owned queue.
    #[serde(default)]
    pub queue_token: String,
    /// Audio sink: `""`/`"auto"` tries gst-launch-0.10 then 1.0; `"1.0"` or
    /// `"0.10"` prefers that one.
    #[serde(default)]
    pub gst: String,
    /// OPML mode: sync queues each feed's newest episode. False leaves the
    /// play queue to the user.
    #[serde(default = "default_true")]
    pub auto_queue_latest: bool,
    /// Seconds to step back when the sleep timer stops playback.
    #[serde(default = "default_rewind")]
    pub rewind_on_resume: u64,
    /// Adds a 1-minute choice to the sleep picker, for testing.
    #[serde(default)]
    pub debug_sleep: bool,
    /// Earbud play/pause controls playback.
    #[serde(default = "default_true")]
    pub headset_controls: bool,
    /// Pause when the Bluetooth audio link drops.
    #[serde(default = "default_true")]
    pub pause_on_disconnect: bool,
    /// Log extra detail (ignored headset commands).
    #[serde(default)]
    pub debug_log: bool,
    /// Fetch cover art and show it in the player and lists.
    #[serde(default = "default_true")]
    pub show_art: bool,
    /// Podcast feed URL (as in the OPML) → YouTube channel id whose video
    /// descriptions supply approximate chapters (see `youtube`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub youtube_chapters: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            max_episodes: default_max_episodes(),
            compact: false,
            transcript_api: String::new(),
            queue_url: String::new(),
            queue_token: String::new(),
            gst: String::new(),
            auto_queue_latest: true,
            rewind_on_resume: default_rewind(),
            debug_sleep: false,
            headset_controls: true,
            pause_on_disconnect: true,
            debug_log: false,
            show_art: true,
            youtube_chapters: BTreeMap::new(),
        }
    }
}

/// Read the config; a missing or corrupt file yields defaults.
pub fn load(path: &Path) -> Config {
    let Ok(text) = fs::read_to_string(path) else {
        return Config::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

/// Write the config atomically (`path + ".tmp"`, then rename). Creates the
/// parent directory if needed.
pub fn save(path: &Path, config: &Config) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    }
    let json = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    let tmp = std::path::PathBuf::from(format!("{}.tmp", path.display()));
    fs::write(&tmp, json).map_err(|e| format!("write {}: {}", tmp.display(), e))?;
    fs::rename(&tmp, path)
        .map_err(|e| format!("rename {} -> {}: {}", tmp.display(), path.display(), e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_missing_file() {
        assert_eq!(Config::default().max_episodes, 20);
        let cfg = load(Path::new("/nonexistent/kpod/config.json"));
        assert_eq!(cfg.max_episodes, 20);
    }

    #[test]
    fn corrupt_file_yields_defaults() {
        let dir = std::env::temp_dir().join(format!("kpod-config-test-{}", crate::now_epoch()));
        let path = dir.join("config.json");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "{not json").unwrap();
        assert_eq!(load(&path).max_episodes, 20);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_load_roundtrip_and_camel_case() {
        let dir = std::env::temp_dir().join(format!("kpod-config-test-{}", crate::now_epoch() + 1));
        let path = dir.join("config.json");
        let cfg = Config {
            max_episodes: 7,
            compact: true,
            transcript_api: String::new(),
            queue_url: String::new(),
            queue_token: String::new(),
            gst: "1.0".into(),
            auto_queue_latest: false,
            rewind_on_resume: 45,
            debug_sleep: false,
            headset_controls: false,
            pause_on_disconnect: false,
            debug_log: true,
            show_art: false,
            youtube_chapters: BTreeMap::from([("https://x/feed".into(), "UCabc".into())]),
        };
        save(&path, &cfg).expect("save");
        assert_eq!(load(&path), cfg);
        // File uses camelCase so hand-editing matches the WAF op payload.
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"maxEpisodes\": 7"), "{}", text);
        assert!(text.contains("\"compact\": true"), "{}", text);
        assert!(text.contains("\"autoQueueLatest\": false"), "{}", text);
        // Unknown keys are tolerated.
        fs::write(&path, "{\"maxEpisodes\": 3, \"future\": true}").unwrap();
        assert_eq!(load(&path).max_episodes, 3);
        assert!(
            load(&path).auto_queue_latest,
            "missing key keeps auto-queue on"
        );
        assert_eq!(load(&path).rewind_on_resume, 30);
        assert!(load(&path).headset_controls, "headset controls default on");
        assert!(load(&path).pause_on_disconnect);
        assert!(!load(&path).debug_log);
        assert!(load(&path).show_art, "cover art defaults on");
        assert!(
            load(&path).youtube_chapters.is_empty(),
            "no shows mapped by default"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
