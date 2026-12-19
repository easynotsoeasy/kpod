//! Approximate chapters from a show's YouTube videos, for shows mapped in
//! config (`youtubeChapters`: podcast feed URL → channel id). Only the
//! channel's public RSS is read (its latest 15 videos, no API key). A video
//! matches an episode when it was published within a day of it and its
//! description has timestamps; title similarity only breaks ties, and an
//! unresolved tie matches nothing. Matches are cached per episode
//! (`<notes stem>.yt.json`) so they outlive the feed's 15-video window.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use roxmltree::Node;
use serde::{Deserialize, Serialize};

use crate::chapters::Chapter;
use crate::rss::{parse_rfc3339, ATOM_NS, MEDIA_NS};

pub const YT_NS: &str = "http://www.youtube.com/xml/schemas/2015";
/// Largest channel feed read (a 15-entry feed is ~40 KB).
pub const MAX_FEED_BYTES: usize = 1024 * 1024;
/// How far apart an episode's and a video's publish times may be.
pub const MATCH_WINDOW_SECS: u64 = 24 * 60 * 60;
/// Similarity lead the best title needs over the next to break a tie.
const TIE_MARGIN: f64 = 0.15;

#[derive(Debug, Clone, PartialEq)]
pub struct Video {
    pub id: String,
    pub title: String,
    /// Unix seconds.
    pub published: u64,
    pub description: String,
}

/// What the cache file holds for one episode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cached {
    pub video: String,
    pub chapters: Vec<Chapter>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Match {
    Found(Cached),
    NoMatch,
    /// Several videos fit and titles did not settle it (their ids).
    Ambiguous(Vec<String>),
}

pub fn feed_url(channel_id: &str) -> String {
    format!("https://www.youtube.com/feeds/videos.xml?channel_id={channel_id}")
}

/// A channel id as YouTube shows it: `UC` and 22 more URL-safe characters.
pub fn valid_channel_id(id: &str) -> bool {
    id.len() == 24
        && id.starts_with("UC")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn cache_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{}.yt.json", crate::notes::file_stem(id)))
}

/// Channels to fetch this sync, each once, with the feed ids it serves.
/// Feeds without a mapping are skipped.
pub fn channels_to_fetch(
    feeds: &[(String, String)],
    mapping: &BTreeMap<String, String>,
) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (feed_id, url) in feeds {
        let Some(channel) = mapping.get(url.trim()).map(|c| c.trim().to_string()) else {
            continue;
        };
        match out.iter_mut().find(|(c, _)| *c == channel) {
            Some((_, ids)) => ids.push(feed_id.clone()),
            None => out.push((channel, vec![feed_id.clone()])),
        }
    }
    out
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str, ns: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|c| {
        c.is_element() && c.tag_name().name() == name && c.tag_name().namespace() == Some(ns)
    })
}

fn text(node: Option<Node<'_, '_>>) -> String {
    node.and_then(|n| n.text()).unwrap_or("").trim().to_string()
}

/// Videos in a channel's Atom feed.
pub fn parse_feed(body: &str) -> Result<Vec<Video>, String> {
    let doc = roxmltree::Document::parse(body).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    if root.tag_name().name() != "feed" {
        return Err("not a YouTube channel feed".into());
    }
    let mut out = Vec::new();
    for entry in root
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "entry")
    {
        let id = text(child(entry, "videoId", YT_NS));
        let Some(published) = parse_rfc3339(&text(child(entry, "published", ATOM_NS))) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let description =
            text(child(entry, "group", MEDIA_NS).and_then(|g| child(g, "description", MEDIA_NS)));
        out.push(Video {
            id,
            title: text(child(entry, "title", ATOM_NS)),
            published,
            description,
        });
    }
    Ok(out)
}

fn words(s: &str) -> HashSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Share of words two titles have in common (0 to 1).
pub fn title_similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (words(a), words(b));
    let union = a.union(&b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / union as f64
}

/// The video whose chapters belong to the episode published at `pub_date`.
pub fn match_episode(title: &str, pub_date: Option<u64>, videos: &[Video]) -> Match {
    let Some(pub_date) = pub_date else {
        return Match::NoMatch;
    };
    let mut fits: Vec<(f64, &Video, Vec<Chapter>)> = videos
        .iter()
        .filter(|v| v.published.abs_diff(pub_date) <= MATCH_WINDOW_SECS)
        .filter_map(|v| {
            let list = crate::notes::chapters_from_text(&v.description, None);
            (!list.is_empty()).then(|| (title_similarity(title, &v.title), v, list))
        })
        .collect();
    fits.sort_by(|a, b| b.0.total_cmp(&a.0));
    match fits.as_slice() {
        [] => Match::NoMatch,
        [(_, v, list)] => found(v, list),
        [(best, v, list), (next, ..), ..] if best - next >= TIE_MARGIN => found(v, list),
        _ => Match::Ambiguous(fits.iter().map(|(_, v, _)| v.id.clone()).collect()),
    }
}

fn found(v: &Video, list: &[Chapter]) -> Match {
    Match::Found(Cached {
        video: v.id.clone(),
        chapters: list.to_vec(),
    })
}

/// Cached chapters for an episode, if a video was matched before.
pub fn load_cached(dir: &Path, id: &str) -> Option<Cached> {
    let bytes = std::fs::read(cache_path(dir, id)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400;
    /// 2026-12-11T09:00:00Z, a Waveform episode's pubDate.
    const EP: u64 = 1_796_979_600;

    fn video(id: &str, title: &str, published: u64, description: &str) -> Video {
        Video {
            id: id.into(),
            title: title.into(),
            published,
            description: description.into(),
        }
    }

    const STAMPS: &str =
        "Chapters\n00:00 - Intro\n00:02:20 - Did they even test this?\n01:41:02 - Outro";

    #[test]
    fn parses_channel_feed_entries() {
        let xml = r#"<?xml version="1.0"?>
<feed xmlns:yt="http://www.youtube.com/xml/schemas/2015" xmlns:media="http://search.yahoo.com/mrss/" xmlns="http://www.w3.org/2005/Atom">
 <title>WVFRM Podcast</title>
 <published>2019-03-05T15:08:10+00:00</published>
 <entry>
  <id>yt:video:UPiMuwYbzo0</id><yt:videoId>UPiMuwYbzo0</yt:videoId>
  <title>Motorola is BACK and Our Brand New Studio!</title>
  <published>2026-12-11T15:07:00+00:00</published>
  <media:group><media:title>x</media:title>
   <media:description>Intro text&amp;more
00:00 - Intro
00:12:10 - Motorola Signature 27</media:description></media:group>
 </entry>
 <entry><yt:videoId>short1</yt:videoId><title>A short</title>
  <published>2026-12-18T16:35:15+00:00</published>
  <media:group><media:description></media:description></media:group></entry>
 <entry><yt:videoId>nodate</yt:videoId><title>Broken</title></entry>
</feed>"#;
        let videos = parse_feed(xml).unwrap();
        assert_eq!(videos.len(), 2, "entries without a date are skipped");
        assert_eq!(videos[0].id, "UPiMuwYbzo0");
        assert_eq!(
            videos[0].title,
            "Motorola is BACK and Our Brand New Studio!"
        );
        assert_eq!(videos[0].published, EP + 6 * 3600 + 7 * 60);
        assert!(videos[0]
            .description
            .starts_with("Intro text&more\n00:00 - Intro"));
        assert_eq!(videos[1].description, "");
        assert!(parse_feed("<rss/>").is_err());
        assert!(parse_feed("<feed").is_err());
    }

    #[test]
    fn matches_the_video_from_the_same_day_with_timestamps() {
        let videos = vec![
            video("short", "Motorola is making a comeback!", EP + DAY - 60, ""),
            video(
                "ep",
                "Motorola is BACK and Our Brand New Studio!",
                EP + 6 * 3600,
                STAMPS,
            ),
            video(
                "last-week",
                "Musings about the Muse Charm",
                EP - 7 * DAY,
                STAMPS,
            ),
        ];
        let Match::Found(m) = match_episode("Is Motorola ACTUALLY Back?", Some(EP), &videos) else {
            panic!("expected a match");
        };
        assert_eq!(m.video, "ep");
        assert_eq!(m.chapters.len(), 3);
        assert_eq!(m.chapters[1].start, 140);
        assert_eq!(
            m.chapters[2].start, 6062,
            "video times are kept as they are"
        );
    }

    #[test]
    fn no_match_outside_the_window_or_without_timestamps() {
        let far = vec![video("v", "Same title", EP + DAY + 1, STAMPS)];
        assert_eq!(match_episode("Same title", Some(EP), &far), Match::NoMatch);
        let bare = vec![video(
            "v",
            "Same title",
            EP,
            "No chapters here.\n10:30am live",
        )];
        assert_eq!(match_episode("Same title", Some(EP), &bare), Match::NoMatch);
        assert_eq!(match_episode("Same title", None, &far), Match::NoMatch);
        assert_eq!(match_episode("Same title", Some(EP), &[]), Match::NoMatch);
    }

    #[test]
    fn title_similarity_breaks_ties_and_close_ties_match_nothing() {
        let videos = vec![
            video(
                "a",
                "Motorola is BACK and Our Brand New Studio!",
                EP + 3600,
                STAMPS,
            ),
            video("b", "Our 2026 Gift Guide", EP - 3600, STAMPS),
        ];
        let Match::Found(m) = match_episode("Is Motorola ACTUALLY Back?", Some(EP), &videos) else {
            panic!("title should break the tie");
        };
        assert_eq!(m.video, "a");

        let videos = vec![
            video("a", "Gift Guide Part 1", EP + 3600, STAMPS),
            video("b", "Gift Guide Part 2", EP - 3600, STAMPS),
        ];
        assert_eq!(
            match_episode("The Gift Guide", Some(EP), &videos),
            Match::Ambiguous(vec!["a".into(), "b".into()])
        );
    }

    #[test]
    fn similarity_counts_shared_words() {
        assert_eq!(
            title_similarity("Is Motorola ACTUALLY Back?", "is motorola actually back"),
            1.0
        );
        assert_eq!(title_similarity("", ""), 0.0);
        let s = title_similarity(
            "Is Motorola ACTUALLY Back?",
            "Motorola is BACK and Our Brand New Studio!",
        );
        assert!((s - 3.0 / 9.0).abs() < 1e-9, "{s}");
    }

    #[test]
    fn only_mapped_feeds_are_fetched_once_per_channel() {
        let feeds = vec![
            (
                "lex".to_string(),
                "https://lexfridman.com/feed/podcast/".to_string(),
            ),
            (
                "waveform".to_string(),
                "https://feeds.megaphone.fm/STU4418364045".to_string(),
            ),
            (
                "waveform-2".to_string(),
                "https://feeds.megaphone.fm/STU4418364045".to_string(),
            ),
        ];
        assert!(
            channels_to_fetch(&feeds, &BTreeMap::new()).is_empty(),
            "no mapping, no fetch"
        );
        let mapping = BTreeMap::from([(
            "https://feeds.megaphone.fm/STU4418364045".to_string(),
            " UCEcrRXW3oEYfUctetZTAWLw ".to_string(),
        )]);
        assert_eq!(
            channels_to_fetch(&feeds, &mapping),
            vec![(
                "UCEcrRXW3oEYfUctetZTAWLw".to_string(),
                vec!["waveform".to_string(), "waveform-2".to_string()]
            )]
        );
        assert!(valid_channel_id("UCEcrRXW3oEYfUctetZTAWLw"));
        assert!(!valid_channel_id("@WVFRMPodcast"));
        assert_eq!(
            feed_url("UCEcrRXW3oEYfUctetZTAWLw"),
            "https://www.youtube.com/feeds/videos.xml?channel_id=UCEcrRXW3oEYfUctetZTAWLw"
        );
    }

    #[test]
    fn cache_round_trips_beside_the_notes() {
        let dir = std::env::temp_dir().join(format!("kpod-yt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = Cached {
            video: "v".into(),
            chapters: vec![Chapter {
                start: 0,
                title: "Intro".into(),
            }],
        };
        std::fs::write(cache_path(&dir, "ep"), serde_json::to_vec(&c).unwrap()).unwrap();
        assert_eq!(load_cached(&dir, "ep"), Some(c));
        assert_eq!(load_cached(&dir, "other"), None);
        assert!(cache_path(&dir, "ep")
            .to_string_lossy()
            .ends_with(".yt.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
