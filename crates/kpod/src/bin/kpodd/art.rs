//! Cover-art job: thumbnail what `art::wanted` lists into `var/art/`, drop
//! the rest, copy the folder to where the WAF loads it, then republish rows.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use kpodd::art::{self, Source};
use kpodd::catalog::CatalogEpisode;
use kpodd::sync::{self, log_line};
use kpodd::{chapters, http, ART_DIR, LOG_PATH, WAF_ART_DIR};

use super::{catalog_mutex, current_config, index_mutex, playlist_mutex};

static RUNNING: AtomicBool = AtomicBool::new(false);
static AGAIN: AtomicBool = AtomicBool::new(false);
/// Keys that failed since the last sync; not retried until the next one.
static FAILED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Bring the art store up to date in the background. Calls made while a
/// pass runs fold into one more pass.
pub(super) fn refresh() {
    AGAIN.store(true, Ordering::SeqCst);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| loop {
        sync::lower_thread_priority();
        while AGAIN.swap(false, Ordering::SeqCst) {
            run();
        }
        RUNNING.store(false, Ordering::SeqCst);
        if !AGAIN.load(Ordering::SeqCst) || RUNNING.swap(true, Ordering::SeqCst) {
            break;
        }
    });
}

/// As `refresh`, retrying images that failed before (after a sync).
pub(super) fn refresh_after_sync() {
    failed().take();
    refresh();
}

fn failed() -> std::sync::MutexGuard<'static, Option<HashSet<String>>> {
    FAILED.lock().unwrap_or_else(|p| p.into_inner())
}

/// Thumbnail the WAF shows for `ep` in the Details overlay.
pub(super) fn name_for(ep: &CatalogEpisode) -> String {
    if !current_config().show_art {
        return String::new();
    }
    let specific = playlist_mutex()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(&ep.id)
        || index_mutex()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|e| e.id == ep.id);
    sync::art_name(ep, specific)
}

fn run() {
    if !current_config().show_art {
        return;
    }
    let log = Path::new(LOG_PATH);
    let cat = catalog_mutex()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let pl = playlist_mutex()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let on_disk: HashSet<String> = index_mutex()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .map(|e| e.id.clone())
        .collect();
    let wanted = art::wanted(
        &cat,
        |id| pl.contains(id) || on_disk.contains(id),
        |id| on_disk.contains(id),
    );

    let dir = Path::new(ART_DIR);
    if let Err(e) = std::fs::create_dir_all(dir) {
        log_line(log, &format!("warning: art folder: {e}"));
        return;
    }
    let mut used = art::store_size(dir);
    let (mut made, mut failures) = (0, 0);
    for src in &wanted {
        let key = src.key();
        let path = art::path_for(dir, &key);
        if path.is_file() || failed().as_ref().is_some_and(|f| f.contains(&key)) {
            continue;
        }
        let result = source_bytes(src)
            .and_then(|b| art::thumbnail(&b))
            .and_then(|thumb| {
                if used + thumb.len() as u64 > art::STORE_CAP_BYTES {
                    return Err("art store is full (20 MB)".into());
                }
                write_atomic(&path, &thumb)?;
                Ok(thumb.len() as u64)
            });
        match result {
            Ok(n) => {
                used += n;
                made += 1;
            }
            Err(e) => {
                failures += 1;
                log_line(log, &format!("warning: art {key}: {e}"));
                failed().get_or_insert_with(HashSet::new).insert(key);
            }
        }
    }
    let keep: HashSet<String> = wanted.iter().map(|s| art::file_name(&s.key())).collect();
    let pruned = art::prune(dir, &keep);
    let copied = mirror(dir, Path::new(WAF_ART_DIR));
    if made + failures + pruned > 0 {
        log_line(
            log,
            &format!("art: {made} made, {failures} failed, {pruned} pruned, {copied} copied"),
        );
    }
    super::publish();
}

fn source_bytes(src: &Source) -> Result<Vec<u8>, String> {
    match src {
        Source::Url(url) => http::fetch_limited(url, art::MAX_SOURCE_BYTES),
        Source::Picture(id) => super::details::id3_tag(id)
            .and_then(|tag| chapters::picture_from_id3(&tag))
            .ok_or_else(|| "no picture in the file's ID3 tag".to_string()),
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))
}

/// Make `dst` hold the thumbnails in `src`. Returns how many were copied.
fn mirror(src: &Path, dst: &Path) -> usize {
    if std::fs::create_dir_all(dst).is_err() {
        return 0;
    }
    let mut names = HashSet::new();
    let mut copied = 0;
    for entry in std::fs::read_dir(src).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".jpg") {
            continue;
        }
        let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let target = dst.join(&name);
        names.insert(name);
        if std::fs::metadata(&target).is_ok_and(|m| m.len() == len) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(entry.path()) {
            if write_atomic(&target, &bytes).is_ok() {
                copied += 1;
            }
        }
    }
    art::prune(dst, &names);
    copied
}
