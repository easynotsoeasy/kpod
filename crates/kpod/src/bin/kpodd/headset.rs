//! Headset buttons and Bluetooth disconnects. Runs `lipc-wait-event` on
//! btfd's events and turns them into the same ops the WAF sends, so it works
//! with the screen off. The child gets SIGTERM when kpodd exits.

use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use kpodd::command::Op;
use kpodd::headset::{parse_line, Action, BtEvent, Headset, Player, Settings, LISTEN_ARGS};
use kpodd::sync::log_line;
use kpodd::LOG_PATH;

const RETRY_MIN: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(120);

pub(super) fn spawn() {
    std::thread::spawn(|| {
        let mut headset = Headset::default();
        let mut retry = RETRY_MIN;
        loop {
            let started = std::time::Instant::now();
            let result = listen(&mut headset);
            let why = match result {
                Ok(()) => "exited".to_string(),
                Err(err) => err.to_string(),
            };
            log_line(
                Path::new(LOG_PATH),
                &format!("headset listener {why}; retrying in {}s", retry.as_secs()),
            );
            std::thread::sleep(retry);
            retry = if started.elapsed() > RETRY_MAX {
                RETRY_MIN
            } else {
                (retry * 2).min(RETRY_MAX)
            };
        }
    });
}

fn listen(headset: &mut Headset) -> std::io::Result<()> {
    let mut cmd = Command::new("lipc-wait-event");
    cmd.args(LISTEN_ARGS)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: prctl is async-signal-safe; nothing else runs between fork
    // and exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        return Ok(());
    };
    for line in BufReader::new(stdout).lines() {
        if let Some(event) = parse_line(&line?) {
            handle(headset, event);
        }
    }
    let _ = child.wait();
    Ok(())
}

fn handle(headset: &mut Headset, event: BtEvent) {
    let cfg = super::current_config();
    let settings = Settings {
        controls: cfg.headset_controls,
        pause_on_disconnect: cfg.pause_on_disconnect,
    };
    let player = {
        let s = super::status_mutex()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        Player {
            playing: s.playing,
            has_episode: !s.current_id.is_empty() || !s.playlist.is_empty(),
        }
    };
    let action = headset.decide(event, super::now_ms(), player, settings);
    let (op, what) = match action {
        Action::Pause if event == BtEvent::Disconnected => {
            (Op::PlayStop, "bluetooth disconnected: pause")
        }
        Action::Pause => (Op::PlayStop, "headset: pause"),
        Action::Resume => (
            Op::PlayStart {
                id: String::new(),
                at: None,
            },
            "headset: play",
        ),
        Action::Unknown(n) => {
            if cfg.debug_log {
                log_line(
                    Path::new(LOG_PATH),
                    &format!("headset: ignored command {n}"),
                );
            }
            return;
        }
        Action::Ignore => return,
    };
    log_line(Path::new(LOG_PATH), what);
    if let Some(tx) = crate::OP_TX.get() {
        let _ = tx.send(op);
    }
}
