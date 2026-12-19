//! Episode details for the WAF (`details.json`: notes and chapters) and the
//! current episode's chapters in status.json.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;

use kpodd::catalog::CatalogEpisode;
use kpodd::chapters::{self, Chapter};
use kpodd::status::DetailsView;
use kpodd::sync::{self, log_line};
use kpodd::{http, notes, youtube, LOG_PATH, NOTES_DIR, STATUS_DIR};

use super::{catalog_mutex, index_mutex, lock_status, set_status, status_mutex};

/// Episode whose chapters were last requested for status.
static CHAPTERS_FOR: Mutex<String> = Mutex::new(String::new());

fn find(id: &str) -> Option<CatalogEpisode> {
    catalog_mutex()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .find(|e| e.id == id)
        .cloned()
}

fn read_notes(id: &str) -> String {
    std::fs::read_to_string(notes::notes_path(Path::new(NOTES_DIR), id)).unwrap_or_default()
}

/// The first source that has chapters: the feed's chapters JSON (cached),
/// ID3 CHAP frames in the downloaded file, timestamps in the notes, then a
/// matched YouTube video's description (approximate).
fn chapters_for(ep: &CatalogEpisode, notes_text: &str) -> (Vec<Chapter>, &'static str) {
    let mut feed = || {
        ep.chapters_url
            .as_ref()
            .map(|url| json_chapters(&ep.id, url))
            .unwrap_or_default()
    };
    let mut file = || id3_chapters(&ep.id);
    let mut notes = || notes::chapters_from_text(notes_text, ep.duration);
    let mut youtube = || {
        youtube::load_cached(Path::new(NOTES_DIR), &ep.id)
            .map(|c| c.chapters)
            .unwrap_or_default()
    };
    chapters::first_found(&mut [
        ("feed", &mut feed),
        ("file", &mut file),
        ("notes", &mut notes),
        ("youtube", &mut youtube),
    ])
}

fn json_chapters(id: &str, url: &str) -> Vec<Chapter> {
    let cache = notes::chapters_cache_path(Path::new(NOTES_DIR), id);
    if let Some(list) = std::fs::read(&cache)
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<Chapter>>(&b).ok())
    {
        return list;
    }
    match http::fetch_limited(url, chapters::MAX_JSON_BYTES).and_then(|b| chapters::from_json(&b)) {
        Ok(list) => {
            let body = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into());
            let _ = notes::write_if_changed(&cache, &body);
            list
        }
        Err(error) => {
            log_line(
                Path::new(LOG_PATH),
                &format!("warning: chapters for {id}: {error}"),
            );
            Vec::new()
        }
    }
}

fn id3_chapters(id: &str) -> Vec<Chapter> {
    id3_tag(id)
        .map(|tag| chapters::from_id3(&tag))
        .unwrap_or_default()
}

/// The ID3v2 tag at the start of a downloaded episode's file.
pub(super) fn id3_tag(id: &str) -> Option<Vec<u8>> {
    let path = {
        let cat = catalog_mutex().lock().unwrap_or_else(|p| p.into_inner());
        let idx = index_mutex().lock().unwrap_or_else(|p| p.into_inner());
        sync::find_playable(&cat, &idx, id).map(|(_, _, path)| path)
    };
    let mut file = File::open(path?).ok()?;
    let mut header = [0u8; 10];
    file.read_exact(&mut header).ok()?;
    let len = chapters::id3_tag_len(&header).filter(|&n| n <= chapters::MAX_ID3_BYTES)?;
    let mut tag = header.to_vec();
    tag.resize(len, 0);
    file.read_exact(&mut tag[10..]).ok()?;
    Some(tag)
}

/// Load the chapters of `id` (the episode now current) into status.
pub(super) fn load_current(id: &str) {
    if id.is_empty() {
        return;
    }
    {
        let s = lock_status(status_mutex());
        if s.chapters_id == id && !s.chapters.is_empty() {
            return;
        }
    }
    *CHAPTERS_FOR.lock().unwrap_or_else(|p| p.into_inner()) = id.to_string();
    set_status(|s| {
        if s.chapters_id != id {
            s.chapters_id = id.to_string();
            s.chapters.clear();
        }
    });
    let id = id.to_string();
    std::thread::spawn(move || {
        let Some(ep) = find(&id) else {
            return;
        };
        let (list, _) = chapters_for(&ep, &read_notes(&id));
        publish_chapters(&id, list);
    });
}

fn publish_chapters(id: &str, list: Vec<Chapter>) {
    if *CHAPTERS_FOR.lock().unwrap_or_else(|p| p.into_inner()) != id {
        return;
    }
    set_status(|s| {
        s.chapters_id = id.to_string();
        s.chapters = list;
    });
}

/// Chapter starts (seconds) of the current episode.
pub(super) fn current_starts() -> Vec<u64> {
    let s = lock_status(status_mutex());
    if s.chapters_id == s.current_id {
        chapters::starts(&s.chapters)
    } else {
        Vec::new()
    }
}

/// Build `details.json` for `id` and tell the WAF through status.
pub(super) fn open(id: String) {
    set_status(|s| {
        s.details = DetailsView {
            id: id.clone(),
            state: "loading".into(),
            error: String::new(),
            seq: s.details.seq,
        };
    });
    std::thread::spawn(move || {
        let result = build(&id).and_then(|doc| write_doc(&doc));
        set_status(|s| {
            if s.details.id != id {
                return;
            }
            match result {
                Ok(()) => {
                    s.details.state = "ready".into();
                    s.details.seq += 1;
                }
                Err(error) => {
                    s.details.state = "error".into();
                    s.details.error = error;
                }
            }
        });
    });
}

fn build(id: &str) -> Result<serde_json::Value, String> {
    let ep = find(id).ok_or_else(|| "This episode is no longer in the catalog.".to_string())?;
    let notes_text = read_notes(id);
    let (list, source) = chapters_for(&ep, &notes_text);
    if *CHAPTERS_FOR.lock().unwrap_or_else(|p| p.into_inner()) == id {
        publish_chapters(id, list.clone());
    }
    Ok(serde_json::json!({
        "id": id,
        "title": ep.title,
        "feed": ep.feed,
        "pubDate": ep.pub_date,
        "duration": ep.duration,
        "chapters": list,
        "chaptersSource": source,
        "notes": notes_text,
        "art": super::art::name_for(&ep),
    }))
}

fn write_doc(doc: &serde_json::Value) -> Result<(), String> {
    let dir = Path::new(STATUS_DIR);
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir details: {e}"))?;
    let tmp = dir.join("details.json.tmp");
    let bytes = serde_json::to_vec(doc).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes).map_err(|e| format!("write details: {e}"))?;
    std::fs::rename(&tmp, dir.join("details.json")).map_err(|e| format!("rename details: {e}"))
}
