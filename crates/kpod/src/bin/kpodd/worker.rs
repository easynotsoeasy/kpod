use super::{
    catalog_mutex, current_config, index_mutex, play_skip, playlist_mutex, publish,
    remember_progress, set_current_id, set_status, status_mutex, write_status_file, PLAYING_JOB,
    PLAY_STOP, QUEUE_UPDATE_RUNNING, STOP, SYNC_RUNNING, WORKER_RUNNING,
};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use kpodd::lock_status;
use kpodd::playback;
use kpodd::status;
use kpodd::sync::{self, log_line};
use kpodd::LOG_PATH;

const SUSPEND_LEASE_SECS: &str = "30";
const SUSPEND_RENEW_AFTER: Duration = Duration::from_secs(15);

struct SuspendDeferral {
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl SuspendDeferral {
    fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&stop);
        let worker = std::thread::spawn(move || {
            let mut last_renewal: Option<Instant> = None;
            while !done.load(Ordering::SeqCst) {
                let playing = lock_status(status_mutex()).playing;
                let ready = (playing || last_renewal.is_some()) && powerd_ready_to_suspend();
                if playing
                    && ready
                    && last_renewal.is_none_or(|at| at.elapsed() >= SUSPEND_RENEW_AFTER)
                    && set_suspend_deferral(SUSPEND_LEASE_SECS)
                {
                    last_renewal = Some(Instant::now());
                }
                if !playing && last_renewal.is_some() && ready {
                    let _ = set_suspend_deferral("0");
                }
                if !playing || !ready {
                    last_renewal = None;
                }
                for _ in 0..10 {
                    if done.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            if last_renewal.is_some() && powerd_ready_to_suspend() {
                let _ = set_suspend_deferral("0");
            }
        });
        Self {
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for SuspendDeferral {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn powerd_ready_to_suspend() -> bool {
    Command::new("lipc-get-prop")
        .args(["com.lab126.powerd", "state"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .is_some_and(|output| {
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .eq_ignore_ascii_case("readyToSuspend")
        })
}

fn set_suspend_deferral(seconds: &str) -> bool {
    Command::new("lipc-set-prop")
        .args(["-i", "com.lab126.powerd", "deferSuspend", seconds])
        .status()
        .is_ok_and(|status| status.success())
}

pub(crate) enum Job {
    /// Queue mode: mirror the server queue and download its files.
    Sync,
    /// Re-read OPML + rebuild views; no downloads.
    Refresh,
    /// Stream one episode (then auto-advance) to the audio sink.
    Play(String),
}

pub(super) fn start_job(job: Job) {
    if WORKER_RUNNING.swap(true, Ordering::SeqCst) {
        set_status(|s| {
            s.state = status::STATE_ERROR.to_string();
            s.last_error = Some("a sync or play is already running".to_string());
        });
        return;
    }
    if !SYNC_RUNNING.load(Ordering::SeqCst) {
        STOP.store(false, Ordering::SeqCst);
    }
    std::thread::spawn(move || run_job(job));
}

/// Start a sync. In OPML mode it runs on its own low-priority thread so it
/// can overlap playback; queue mode keeps using the shared worker.
pub(super) fn start_sync() {
    if !current_config().queue_url.is_empty() {
        start_job(Job::Sync);
        return;
    }
    if SYNC_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    STOP.store(false, Ordering::SeqCst);
    std::thread::spawn(|| {
        sync::lower_thread_priority();
        run_sync_job();
        STOP.store(false, Ordering::SeqCst);
        SYNC_RUNNING.store(false, Ordering::SeqCst);
        set_status(|s| {
            s.phase = status::PHASE_DONE.to_string();
            if s.state != status::STATE_ERROR {
                s.state = status::STATE_DONE.to_string();
            }
            s.finished_at = Some(kpodd::now_epoch());
        });
        log_line(Path::new(LOG_PATH), "sync end");
    });
}

/// Background single-episode downloads run one at a time.
static DOWNLOAD_LANE: Mutex<()> = Mutex::new(());

/// Download one queued episode (OPML mode) beside playback and sync.
pub(super) fn start_download(id: String) {
    std::thread::spawn(move || {
        sync::lower_thread_priority();
        let _lane = DOWNLOAD_LANE.lock().unwrap_or_else(|p| p.into_inner());
        run_download(&id);
    });
}

fn run_download(id: &str) {
    let on_update = || write_status_file();
    let log_path = Path::new(LOG_PATH);
    log_line(log_path, &format!("download: {}", id));
    let cat = catalog_mutex()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    if let Err(e) = sync::download_one(
        index_mutex(),
        &cat,
        id,
        status_mutex(),
        log_path,
        &on_update,
        None,
    ) {
        set_status(|s| {
            s.last_error = Some(e);
        });
    }
    publish();
    super::art::refresh();
}

fn run_sync_job() {
    let on_update = || write_status_file();
    let log_path = Path::new(LOG_PATH);
    log_line(log_path, "sync start");
    set_status(|s| {
        s.state = status::STATE_RUNNING.to_string();
        s.started_at = Some(kpodd::now_epoch());
    });
    sync::run_sync(
        sync::SyncStores {
            index: index_mutex(),
            catalog: catalog_mutex(),
            playlist: playlist_mutex(),
            status: status_mutex(),
            log_path,
        },
        &current_config(),
        &STOP,
        &on_update,
        &|id| super::prefetch_transcript(id),
    );
    if STOP.load(Ordering::SeqCst) {
        log_line(log_path, "sync stopped by user");
    }
    super::art::refresh_after_sync();
}

pub(super) fn start_queue_update() {
    if QUEUE_UPDATE_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let on_update = || write_status_file();
        if let Err(error) = sync::update_queue_while_playing(
            index_mutex(),
            catalog_mutex(),
            playlist_mutex(),
            &current_config(),
            status_mutex(),
            Path::new(LOG_PATH),
            &on_update,
        ) {
            set_status(|s| s.last_error = Some(error));
        }
        publish();
        QUEUE_UPDATE_RUNNING.store(false, Ordering::SeqCst);
    });
}

pub(super) fn request_play(id: String) {
    let same = lock_status(status_mutex()).current_id == id;
    if !same {
        let saved = playlist_mutex()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .progress_of(&id);
        set_status(|s| {
            s.play_position = saved;
        });
    }
    if PLAYING_JOB.load(Ordering::SeqCst) {
        let already = same;
        if already {
            return;
        }
        set_current_id(&id);
        publish();
        *play_skip() = Some(id);
        playback::request_stop(&PLAY_STOP);
        return;
    }
    if WORKER_RUNNING.load(Ordering::SeqCst) {
        set_status(|s| {
            s.last_error = Some("busy - stop sync before playing".to_string());
        });
        return;
    }
    set_current_id(&id);
    publish();
    start_job(Job::Play(id));
}

fn run_job(job: Job) {
    let on_update = || write_status_file();
    let log_path = Path::new(LOG_PATH);
    match job {
        Job::Sync => run_sync_job(),
        Job::Refresh => {
            log_line(log_path, "refresh start");
            sync::run_refresh(
                index_mutex(),
                catalog_mutex(),
                playlist_mutex(),
                &current_config(),
                status_mutex(),
                log_path,
                &on_update,
            );
        }
        Job::Play(start_id) => {
            PLAYING_JOB.store(true, Ordering::SeqCst);
            let deferral = SuspendDeferral::start();
            let mut id = start_id;
            let mut played = std::collections::HashSet::new();
            loop {
                played.insert(id.clone());
                *play_skip() = None;
                PLAY_STOP.store(false, Ordering::SeqCst);
                set_current_id(&id);
                let cat = catalog_mutex()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let idx = index_mutex()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let Some((title, file, path)) = sync::find_playable(&cat, &idx, &id) else {
                    set_status(|s| {
                        s.last_error = Some(format!("episode not found: {}", id));
                    });
                    break;
                };
                if !file.to_ascii_lowercase().ends_with(".mp3") {
                    set_status(|s| {
                        s.last_error = Some(format!(
                            "cannot play {}: only mp3 episodes are playable on-device",
                            title
                        ));
                    });
                    log_line(log_path, &format!("play rejected (non-mp3): {}", title));
                    break;
                }
                if !path.is_file() {
                    // Download then play (same worker).
                    log_line(log_path, &format!("play download: {} ({})", title, id));
                    match sync::download_one(
                        index_mutex(),
                        &cat,
                        &id,
                        status_mutex(),
                        log_path,
                        &on_update,
                        Some(&PLAY_STOP),
                    ) {
                        Ok(_) => {}
                        Err(e) => {
                            set_status(|s| {
                                s.last_error = Some(e);
                            });
                            break;
                        }
                    }
                    if !path.is_file() {
                        set_status(|s| {
                            s.last_error = Some(format!("could not download {}", title));
                        });
                        break;
                    }
                    super::art::refresh();
                }
                log_line(log_path, &format!("play start: {} ({})", title, id));
                super::report_playback(&id, true);
                let mut start = lock_status(status_mutex()).play_position;
                loop {
                    set_status(|s| {
                        s.current = title.clone();
                        s.current_id = id.clone();
                        s.last_error = None;
                        s.play_position = start;
                        s.state = status::STATE_RUNNING.to_string();
                    });
                    publish();
                    let on_play = || {
                        write_status_file();
                        remember_progress(false);
                    };
                    let tick = |pos_ms: u64| super::sleep_timer().tick(super::now_ms(), pos_ms);
                    match playback::play_file(
                        &path,
                        start,
                        &current_config().gst,
                        &tick,
                        &PLAY_STOP,
                        status_mutex(),
                        log_path,
                        &on_play,
                    ) {
                        Ok(playback::PlayEnd::Seek(at)) => {
                            start = at;
                            remember_progress(true);
                            continue;
                        }
                        Ok(playback::PlayEnd::Stopped) => {
                            remember_progress(true);
                            break;
                        }
                        Ok(playback::PlayEnd::Sleep) => {
                            let rewind = current_config().rewind_on_resume;
                            set_status(|s| {
                                s.play_position =
                                    kpodd::sleep::resume_position(s.play_position, rewind);
                            });
                            remember_progress(true);
                            super::sleep_timer().cancel();
                            super::publish_sleep();
                            PLAY_STOP.store(true, Ordering::SeqCst);
                            log_line(log_path, "sleep timer stopped playback");
                            break;
                        }
                        Ok(playback::PlayEnd::Finished) => {
                            // Pause kills the sink, which can look like end-of-stream.
                            if PLAY_STOP.load(Ordering::SeqCst) {
                                remember_progress(true);
                                break;
                            }
                            set_status(|s| {
                                s.play_position = 0;
                            });
                            remember_progress(true);
                            super::report_playback(&id, false);
                            if super::sleep_timer().stops_at_episode_end() {
                                super::sleep_timer().cancel();
                                super::publish_sleep();
                                PLAY_STOP.store(true, Ordering::SeqCst);
                                log_line(log_path, "sleep timer: stopped at end of episode");
                            }
                            break;
                        }
                        Err(err) => {
                            set_status(|s| {
                                s.playing = false;
                                s.last_error = Some(err.clone());
                            });
                            log_line(log_path, &format!("playback error: {}", err));
                            break;
                        }
                    }
                }
                if PLAY_STOP.load(Ordering::SeqCst) {
                    break;
                }
                if let Some(skip) = play_skip().take() {
                    id = skip;
                    let saved = playlist_mutex()
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .progress_of(&id);
                    set_status(|s| {
                        s.play_position = saved;
                    });
                    continue;
                }
                // Natural end: advance.
                let next = {
                    let pl = playlist_mutex().lock().unwrap_or_else(|p| p.into_inner());
                    pl.next_unplayed(&id, &played)
                };
                match next {
                    Some(n) => {
                        id = n;
                        let saved = playlist_mutex()
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .progress_of(&id);
                        set_status(|s| {
                            s.play_position = saved;
                        });
                    }
                    None => break,
                }
            }
            drop(deferral);
            set_status(|s| {
                s.playing = false;
            });
            PLAYING_JOB.store(false, Ordering::SeqCst);
        }
    }
    if !SYNC_RUNNING.load(Ordering::SeqCst) {
        STOP.store(false, Ordering::SeqCst);
    }
    WORKER_RUNNING.store(false, Ordering::SeqCst);
    let sync_beside = SYNC_RUNNING.load(Ordering::SeqCst);
    set_status(|s| {
        if sync_beside {
            // The OPML sync thread owns phase and state until it ends.
            return;
        }
        s.phase = status::PHASE_DONE.to_string();
        if s.state != status::STATE_ERROR {
            s.state = status::STATE_DONE.to_string();
        }
        s.finished_at = Some(kpodd::now_epoch());
    });
    log_line(log_path, "task end");
}
