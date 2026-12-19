//! On-device playback: decode an mp3 with the pure-Rust `minimp3` decoder and
//! stream the raw PCM into the device's GStreamer `mixersink` (the E-ink
//! mixer sink that feeds audiomgrd, which routes audio to the connected
//! Bluetooth speaker — the Oasis has no internal speaker).
//!
//! The WAF's WebKit (WebKitGTK 1.0.7.2) has NO HTML5 media backend, so the
//! original `<audio>`-in-WAF design cannot work on this device; this module is
//! the working on-device equivalent. The WAF controls it via the
//! `play_start`/`play_stop` ops.
//!
//! Pipeline: `gst-launch-0.10 fdsrc ! audio/x-raw-int,... ! mixersink` on
//! firmware 5.16, or `gst-launch-1.0 -q fdsrc fd=0 ! audio/x-raw,format=S16LE,...
//! ! queue ! mixersink` where only 1.0 exists (5.17+). See [`GstVersion`].

use minimp3::{Decoder, Frame};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::mutate_status;
use crate::status::Status;

/// Which `gst-launch` the device ships. Firmware 5.16 has 0.10; 5.17+ has
/// only 1.0. The two take different raw-audio caps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GstVersion {
    V010,
    V10,
}

impl GstVersion {
    pub fn binary(self) -> &'static str {
        match self {
            GstVersion::V010 => "gst-launch-0.10",
            GstVersion::V10 => "gst-launch-1.0",
        }
    }

    /// Caps for interleaved signed 16-bit little-endian PCM.
    pub fn caps(self, rate: u32, channels: u16) -> String {
        match self {
            GstVersion::V010 => format!(
                "audio/x-raw-int,rate={},channels={},width=16,depth=16,signed=true,endianness=1234",
                rate, channels
            ),
            GstVersion::V10 => format!(
                "audio/x-raw,format=S16LE,layout=interleaved,rate={},channels={}",
                rate, channels
            ),
        }
    }

    /// Pipeline arguments after the binary name; PCM arrives on stdin.
    pub fn args(self, rate: u32, channels: u16) -> Vec<String> {
        let caps = self.caps(rate, channels);
        let parts: &[&str] = match self {
            GstVersion::V010 => &["fdsrc", "!", "", "!", "mixersink"],
            GstVersion::V10 => &[
                "-q",
                "fdsrc",
                "fd=0",
                "!",
                "",
                "!",
                "queue",
                "!",
                "mixersink",
            ],
        };
        parts
            .iter()
            .map(|p| {
                if p.is_empty() {
                    caps.clone()
                } else {
                    p.to_string()
                }
            })
            .collect()
    }
}

/// Pick a gst-launch from the `gst` config value (`""`/`"auto"`, `"0.10"`,
/// `"1.0"`) and a predicate saying which binaries exist. A forced version
/// that is missing falls back to the other one.
pub fn choose_gst(pref: &str, exists: impl Fn(GstVersion) -> bool) -> Option<GstVersion> {
    let order = match pref.trim() {
        "1.0" | "1" => [GstVersion::V10, GstVersion::V010],
        _ => [GstVersion::V010, GstVersion::V10],
    };
    order.into_iter().find(|v| exists(*v))
}

/// The only places a sink binary is looked up, so the stop fallback can
/// match exact paths.
const GST_DIRS: [&str; 3] = ["/usr/local/bin", "/usr/bin", "/bin"];

fn find_binary(name: &str) -> Option<PathBuf> {
    GST_DIRS
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

type GstChoice = Option<(GstVersion, PathBuf)>;
static GST_CHOICE: Mutex<Option<(String, GstChoice)>> = Mutex::new(None);

/// Detect the sink binary once per `gst` config value and cache it.
fn detect_gst(pref: &str) -> GstChoice {
    let mut guard = GST_CHOICE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((cached_pref, choice)) = guard.as_ref() {
        if cached_pref == pref {
            return choice.clone();
        }
    }
    let choice = choose_gst(pref, |v| find_binary(v.binary()).is_some())
        .and_then(|v| find_binary(v.binary()).map(|p| (v, p)));
    *guard = Some((pref.to_string(), choice.clone()));
    choice
}

/// PID of the running sink child, 0 when none. Cleared before it is reaped,
/// so a stale PID is never signalled after reuse.
static GST_PID: AtomicI32 = AtomicI32::new(0);

/// Spawn the device's GStreamer pipeline consuming raw s16le PCM from stdin.
fn spawn_sink(pref: &str, rate: u32, channels: u16) -> Result<(Child, GstVersion), String> {
    let Some((version, bin)) = detect_gst(pref) else {
        return Err(format!("no gst-launch found: {}", gst_hint()));
    };
    let child = Command::new(&bin)
        .args(version.args(rate, channels))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start {} ({}): {}", bin.display(), e, gst_hint()))?;
    GST_PID.store(child.id() as i32, Ordering::SeqCst);
    Ok((child, version))
}

/// Forget the child's PID, then reap it.
fn reap_sink(child: &mut Child) {
    GST_PID.store(0, Ordering::SeqCst);
    drop(child.stdin.take());
    let _ = child.wait();
}

fn gst_hint() -> &'static str {
    "playback needs the device's GStreamer: gst-launch-0.10 (firmware 5.16) or gst-launch-1.0 (5.17+) with mixersink"
}

fn frame_bytes(f: &Frame) -> &[u8] {
    // Frame.data is Vec<i16> (interleaved, native endian — little on ARM).
    let ptr = f.data.as_ptr() as *const u8;
    // SAFETY: i16 slice viewed as bytes; length = 2 * data.len().
    unsafe { std::slice::from_raw_parts(ptr, f.data.len() * 2) }
}

// Keep the decoder from filling the sink with seconds of audio ahead of playback.
fn pace_output(started: Instant, samples_written: u64, rate: u32, stop: &AtomicBool) {
    let audio_time = Duration::from_secs_f64(samples_written as f64 / rate as f64);
    let allowed_ahead = Duration::from_millis(250);
    let target = audio_time.saturating_sub(allowed_ahead);
    while !stop.load(Ordering::SeqCst) {
        let now = started.elapsed();
        if now >= target {
            break;
        }
        std::thread::sleep((target - now).min(Duration::from_millis(50)));
    }
}

/// Clamp a seek target to `[0, duration]`; an unknown duration (0) only
/// clamps at zero.
pub fn clamp_seek(target: i64, duration: u64) -> u64 {
    let target = target.max(0) as u64;
    if duration > 0 {
        target.min(duration)
    } else {
        target
    }
}

/// How a `play_file` call ended. `Seek` means reopen the same file at that
/// second; `Sleep` means the sleep timer stopped it.
pub enum PlayEnd {
    Finished,
    Stopped,
    Seek(u64),
    Sleep,
}

static SEEK_TO: AtomicI64 = AtomicI64::new(-1);

/// Ask the active playback loop to move to an absolute position, in seconds.
pub fn request_seek(seconds: u64) {
    SEEK_TO.store(seconds as i64, Ordering::SeqCst);
}

fn take_seek() -> Option<u64> {
    let v = SEEK_TO.swap(-1, Ordering::SeqCst);
    if v >= 0 {
        Some(v as u64)
    } else {
        None
    }
}

struct Mp3Index {
    path: String,
    offsets: Vec<u64>,
    next_pos: u64,
    samples: u64,
    rate: u32,
}

static MP3_INDEX: Mutex<Option<Mp3Index>> = Mutex::new(None);

/// Byte offset of the MPEG frame that begins `target_secs` into `path`.
fn mp3_byte_at(path: &Path, target_secs: u64) -> Option<u64> {
    let key = path.to_string_lossy().into_owned();
    let mut guard = MP3_INDEX.lock().unwrap_or_else(|p| p.into_inner());
    let fresh = !matches!(guard.as_ref(), Some(idx) if idx.path == key);
    if fresh {
        *guard = Some(Mp3Index {
            path: key,
            offsets: Vec::new(),
            next_pos: 0,
            samples: 0,
            rate: 0,
        });
    }
    let idx = guard.as_mut()?;
    if idx.offsets.len() > target_secs as usize {
        return Some(idx.offsets[target_secs as usize]);
    }
    extend_mp3_index(path, idx, target_secs)?;
    idx.offsets.get(target_secs as usize).copied()
}

fn extend_mp3_index(path: &Path, idx: &mut Mp3Index, target_secs: u64) -> Option<()> {
    let mut file = std::fs::File::open(path).ok()?;
    if idx.offsets.is_empty() {
        let mut hdr = [0u8; 10];
        let n = file.read(&mut hdr).unwrap_or(0);
        idx.next_pos = if n >= 10 { id3v2_end(&hdr) } else { 0 };
    }
    file.seek(SeekFrom::Start(idx.next_pos)).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        if idx.offsets.len() > target_secs as usize {
            return Some(());
        }
        if buf.len() < 8 {
            let n = file.read(&mut chunk).unwrap_or(0);
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let mut i = 0usize;
        let mut progressed = false;
        while i + 4 <= buf.len() {
            let Some((len, rate, spf)) = mpeg_frame(&buf[i..i + 4]) else {
                i += 1;
                continue;
            };
            if i + len + 4 <= buf.len() && mpeg_frame(&buf[i + len..i + len + 4]).is_none() {
                i += 1;
                continue;
            }
            if i + len > buf.len() {
                break;
            }
            if idx.rate == 0 {
                idx.rate = rate;
            }
            let sec_now = if idx.rate == 0 {
                0
            } else {
                idx.samples / u64::from(idx.rate)
            };
            while idx.offsets.len() as u64 <= sec_now {
                idx.offsets.push(idx.next_pos + i as u64);
            }
            idx.samples += u64::from(spf);
            i += len;
            progressed = true;
            if idx.offsets.len() > target_secs as usize {
                idx.next_pos += i as u64;
                return Some(());
            }
        }
        if !progressed && i == 0 && buf.len() > 4 {
            i = 1;
        }
        idx.next_pos += i as u64;
        buf.drain(..i.min(buf.len()));
        if i == 0 {
            return None;
        }
    }
}

fn id3v2_end(hdr: &[u8]) -> u64 {
    if hdr.len() >= 10 && &hdr[0..3] == b"ID3" {
        let size = ((hdr[6] as u64 & 0x7f) << 21)
            | ((hdr[7] as u64 & 0x7f) << 14)
            | ((hdr[8] as u64 & 0x7f) << 7)
            | (hdr[9] as u64 & 0x7f);
        10 + size
    } else {
        0
    }
}

/// `(frame_bytes, sample_rate, samples_per_frame)` for a Layer III header.
fn mpeg_frame(h: &[u8]) -> Option<(usize, u32, u32)> {
    if h.len() < 4 || h[0] != 0xff || h[1] & 0xe0 != 0xe0 {
        return None;
    }
    let version = (h[1] >> 3) & 0x3;
    let layer = (h[1] >> 1) & 0x3;
    if version == 1 || layer != 1 {
        return None;
    }
    let br_idx = (h[2] >> 4) & 0xf;
    let sr_idx = (h[2] >> 2) & 0x3;
    let pad = ((h[2] >> 1) & 1) as usize;
    if br_idx == 0 || br_idx == 15 || sr_idx == 3 {
        return None;
    }
    let (bitrate, rate, spf, scale) = if version == 3 {
        (
            MPEG1_L3_BITRATE[br_idx as usize],
            MPEG1_RATE[sr_idx as usize],
            1152u32,
            144u32,
        )
    } else {
        (
            MPEG2_L3_BITRATE[br_idx as usize],
            if version == 2 {
                MPEG2_RATE[sr_idx as usize]
            } else {
                MPEG25_RATE[sr_idx as usize]
            },
            576u32,
            72u32,
        )
    };
    let len = ((scale as usize) * (bitrate as usize) * 1000) / (rate as usize) + pad;
    if len < 24 {
        return None;
    }
    Some((len, rate, spf))
}

const MPEG1_L3_BITRATE: [u32; 16] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
];
const MPEG2_L3_BITRATE: [u32; 16] = [
    0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
];
const MPEG1_RATE: [u32; 3] = [44100, 48000, 32000];
const MPEG2_RATE: [u32; 3] = [22050, 24000, 16000];
const MPEG25_RATE: [u32; 3] = [11025, 12000, 8000];

/// Decode `path` (mp3) and stream PCM to the device's audio sink until the
/// file ends, `stop` is set, or a seek asks to reopen at another second.
pub fn play_file(
    path: &Path,
    start_secs: u64,
    gst_pref: &str,
    tick: &dyn Fn(u64) -> crate::sleep::Tick,
    stop: &AtomicBool,
    status: &Mutex<Status>,
    log_path: &Path,
    on_update: &dyn Fn(),
) -> Result<PlayEnd, String> {
    let file = std::fs::File::open(path)
        .map_err(|e| format!("could not open {}: {}", path.display(), e))?;
    let mut decoder = Decoder::new(std::io::BufReader::new(file));

    // First frame: validates the file and gives us the sample rate/channels
    // the sink caps must match.
    let first = decoder
        .next_frame()
        .map_err(|e| format!("could not decode {}: {:?}", path.display(), e))?;
    let rate = first.sample_rate;
    let channels = first.channels;
    let mut frames_played: u64 = 0;
    let mut samples_written: u64 = 0;
    let mut output_started: Option<Instant> = None;
    let mut preload = Some(first);
    if start_secs > 0 {
        if let Some(off) = mp3_byte_at(path, start_secs) {
            let mut f = std::fs::File::open(path)
                .map_err(|e| format!("could not open {}: {}", path.display(), e))?;
            f.seek(SeekFrom::Start(off))
                .map_err(|e| format!("could not seek {}: {}", path.display(), e))?;
            decoder = Decoder::new(std::io::BufReader::new(f));
            frames_played = start_secs.saturating_mul(rate as u64);
            preload = None;
        }
    }
    let skip_until = if preload.is_some() {
        start_secs.saturating_mul(rate as u64)
    } else {
        frames_played
    };

    let (mut child, gst) = spawn_sink(gst_pref, rate as u32, channels as u16)?;
    // A broken pipe at stream end is normal: the sink closes its stdin once
    // it has rendered everything (EOS). Anything else is a real error.
    let mut write_frame = |f: &Frame| -> Result<(), String> {
        match child.stdin.as_mut() {
            None => Err("gst stdin closed".to_string()),
            Some(stdin) => match stdin.write_all(frame_bytes(f)) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
                    Err("gst sink closed (end of stream)".to_string())
                }
                Err(e) => Err(format!("gst write failed: {}", e)),
            },
        }
    };

    mutate_status(status, on_update, |s| {
        s.playing = true;
        s.play_position = frames_played / rate as u64;
    });

    if let Some(frame) = preload.as_ref() {
        if frames_played >= skip_until {
            write_frame(frame)?;
            output_started = Some(Instant::now());
            samples_written += frame.data.len() as u64 / channels as u64;
            pace_output(output_started.unwrap(), samples_written, rate as u32, stop);
        }
        frames_played += frame.data.len() as u64 / channels as u64;
    }

    let end;
    loop {
        if stop.load(Ordering::SeqCst) {
            end = PlayEnd::Stopped;
            break;
        }
        if let Some(target) = take_seek() {
            mutate_status(status, on_update, |s| {
                s.play_position = target;
            });
            // Reopen the sink for every seek so queued audio from the old
            // position cannot play after the transcript has moved.
            end = PlayEnd::Seek(target);
            break;
        }
        match decoder.next_frame() {
            Ok(mut f) => {
                let n = f.data.len() as u64 / channels as u64;
                if frames_played >= skip_until {
                    let t = tick(frames_played * 1000 / rate as u64);
                    if t.stop {
                        end = PlayEnd::Sleep;
                        break;
                    }
                    crate::sleep::apply_gain(&mut f.data, t.gain);
                    if let Err(e) = write_frame(&f) {
                        // The sink closing while frames remain = the output went
                        // away (speaker disconnected, EOS race). Not an error the
                        // user needs to see; playback simply ends.
                        if stop.load(Ordering::SeqCst) {
                            end = PlayEnd::Stopped;
                        } else if e.contains("end of stream") {
                            end = PlayEnd::Finished;
                        } else {
                            reap_sink(&mut child);
                            return Err(e);
                        }
                        break;
                    }
                    if output_started.is_none() {
                        output_started = Some(Instant::now());
                    }
                    samples_written += n;
                    pace_output(output_started.unwrap(), samples_written, rate as u32, stop);
                }
                frames_played += n;
                // About once a second, so the transcript can follow playback.
                if frames_played % (rate as u64) < n {
                    mutate_status(status, on_update, |s| {
                        s.play_position = frames_played / rate as u64;
                    });
                }
            }
            Err(minimp3::Error::Eof) => {
                end = PlayEnd::Finished;
                break;
            }
            Err(e) => {
                reap_sink(&mut child);
                return Err(format!("decode error: {:?}", e));
            }
        }
    }

    // A seek or stop must discard buffered audio; a finished file drains.
    if !matches!(end, PlayEnd::Finished) {
        let _ = child.kill();
    }
    // Close stdin (EOS for the sink) and reap the child.
    reap_sink(&mut child);

    if !matches!(end, PlayEnd::Seek(_)) {
        mutate_status(status, on_update, |s| {
            s.playing = false;
            s.play_position = frames_played / rate as u64;
        });
    }
    if !matches!(end, PlayEnd::Seek(_)) {
        crate::sync::log_line(
            log_path,
            &format!(
                "playback {}: {} ({}s of {}Hz/{}ch, {})",
                match end {
                    PlayEnd::Stopped => "stopped",
                    PlayEnd::Sleep => "stopped by sleep timer",
                    _ => "done",
                },
                path.display(),
                frames_played / rate as u64,
                rate,
                channels,
                gst.binary()
            ),
        );
    }
    Ok(end)
}

/// True for the NUL-separated `/proc/<pid>/cmdline` of a sink this module
/// spawns: `argv[0]` is exactly `<GST_DIRS entry>/gst-launch-{0.10,1.0}`,
/// an argument is `fdsrc`, and the last one is `mixersink`.
pub fn is_sink_cmdline(cmdline: &[u8]) -> bool {
    let args: Vec<&[u8]> = cmdline
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .collect();
    let Some(argv0) = args.first() else {
        return false;
    };
    let known = GST_DIRS.iter().any(|d| {
        [GstVersion::V010, GstVersion::V10]
            .iter()
            .any(|v| *argv0 == format!("{}/{}", d, v.binary()).as_bytes())
    });
    known && args.iter().any(|a| *a == b"fdsrc") && args.last().is_some_and(|a| *a == b"mixersink")
}

/// Kill the running sink child (used by `play_stop`). When no child is
/// tracked, e.g. one left by a crashed daemon, scan `/proc` for processes
/// matching [`is_sink_cmdline`] only.
pub fn kill_gst() {
    let pid = GST_PID.load(Ordering::SeqCst);
    if pid > 0 {
        // SAFETY: plain kill(2); the PID is ours and not yet reaped.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        return;
    }
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
        if is_sink_cmdline(&cmdline) {
            // SAFETY: plain kill(2) on a process matching the sink command.
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
    }
}

/// Convenience: stop playback by flipping the shared flag and killing the sink.
pub fn request_stop(stop: &AtomicBool) {
    stop.store(true, Ordering::SeqCst);
    kill_gst();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gst_010_caps_and_args() {
        let v = GstVersion::V010;
        assert_eq!(
            v.caps(44100, 2),
            "audio/x-raw-int,rate=44100,channels=2,width=16,depth=16,signed=true,endianness=1234"
        );
        assert_eq!(
            v.args(22050, 1),
            [
                "fdsrc",
                "!",
                "audio/x-raw-int,rate=22050,channels=1,width=16,depth=16,signed=true,endianness=1234",
                "!",
                "mixersink"
            ]
        );
        assert_eq!(v.binary(), "gst-launch-0.10");
    }

    #[test]
    fn gst_10_caps_and_args() {
        let v = GstVersion::V10;
        assert_eq!(
            v.caps(48000, 2),
            "audio/x-raw,format=S16LE,layout=interleaved,rate=48000,channels=2"
        );
        assert_eq!(
            v.args(44100, 2).join(" "),
            "-q fdsrc fd=0 ! audio/x-raw,format=S16LE,layout=interleaved,rate=44100,channels=2 ! queue ! mixersink"
        );
        assert_eq!(v.binary(), "gst-launch-1.0");
    }

    #[test]
    fn gst_selection_prefers_010_then_falls_back() {
        let both = |_: GstVersion| true;
        let only10 = |v: GstVersion| v == GstVersion::V10;
        let only010 = |v: GstVersion| v == GstVersion::V010;
        assert_eq!(choose_gst("", both), Some(GstVersion::V010));
        assert_eq!(choose_gst("auto", both), Some(GstVersion::V010));
        assert_eq!(choose_gst("", only10), Some(GstVersion::V10));
        assert_eq!(choose_gst("1.0", both), Some(GstVersion::V10));
        assert_eq!(choose_gst("1.0", only010), Some(GstVersion::V010));
        assert_eq!(choose_gst("0.10", only10), Some(GstVersion::V10));
        assert_eq!(choose_gst("", |_| false), None);
    }

    #[test]
    fn stop_fallback_matches_only_our_sink_commands() {
        let cmd = |args: &[&str]| args.join("\0").into_bytes();
        let with = |bin: &str, v: GstVersion| {
            let mut args = vec![bin.to_string()];
            args.extend(v.args(44100, 2));
            args.join("\0").into_bytes()
        };
        assert!(is_sink_cmdline(&with(
            "/usr/bin/gst-launch-1.0",
            GstVersion::V10
        )));
        assert!(is_sink_cmdline(&with(
            "/usr/local/bin/gst-launch-0.10",
            GstVersion::V010
        )));
        // A shell or ssh command that merely mentions the pipeline.
        assert!(!is_sink_cmdline(&cmd(&[
            "sh",
            "-c",
            "/usr/bin/gst-launch-1.0 -q fdsrc fd=0 ! mixersink"
        ])));
        assert!(!is_sink_cmdline(&cmd(&[
            "/bin/sh",
            "/usr/local/bin/gst-launch-0.10",
            "fdsrc",
            "!",
            "mixersink"
        ])));
        // Relative names, other dirs, other pipelines.
        assert!(!is_sink_cmdline(&cmd(&[
            "gst-launch-1.0",
            "fdsrc",
            "!",
            "mixersink"
        ])));
        assert!(!is_sink_cmdline(&cmd(&[
            "/tmp/gst-launch-1.0",
            "fdsrc",
            "!",
            "mixersink"
        ])));
        assert!(!is_sink_cmdline(&cmd(&[
            "/usr/bin/gst-launch-1.0",
            "audiotestsrc",
            "!",
            "mixersink"
        ])));
        assert!(!is_sink_cmdline(&cmd(&[
            "/usr/bin/gst-launch-1.0",
            "fdsrc",
            "!",
            "fakesink"
        ])));
        assert!(!is_sink_cmdline(b""));
    }

    #[test]
    fn seek_targets_clamp_to_the_episode() {
        assert_eq!(clamp_seek(-30, 600), 0);
        assert_eq!(clamp_seek(0, 600), 0);
        assert_eq!(clamp_seek(300, 600), 300);
        assert_eq!(clamp_seek(600, 600), 600);
        assert_eq!(clamp_seek(9000, 600), 600);
        assert_eq!(clamp_seek(9000, 0), 9000, "unknown duration");
        assert_eq!(clamp_seek(-1, 0), 0);
    }

    #[test]
    fn frame_bytes_length_matches() {
        let f = Frame {
            data: vec![0i16; 2304],
            sample_rate: 44100,
            channels: 2,
            layer: 3,
            bitrate: 128,
        };
        assert_eq!(frame_bytes(&f).len(), 2304 * 2);
    }

    #[test]
    fn mpeg1_layer3_frame_is_417_bytes() {
        // 128 kbps, 44100 Hz, no padding.
        let header = [0xff, 0xfb, 0x90, 0x00];
        let (len, rate, spf) = mpeg_frame(&header).expect("frame");
        assert_eq!(len, 417);
        assert_eq!(rate, 44100);
        assert_eq!(spf, 1152);
    }

    #[test]
    fn index_finds_a_later_second() {
        let header = [0xff, 0xfb, 0x90, 0x00];
        let frame = vec![header[0], header[1], header[2], header[3]];
        let body = vec![0u8; 417 - 4];
        let mut data = Vec::new();
        // ~39 frames per second. Two seconds is enough.
        for _ in 0..80 {
            data.extend_from_slice(&frame);
            data.extend_from_slice(&body);
        }
        let path = std::env::temp_dir().join(format!("kpod-mp3-{}", crate::now_epoch()));
        std::fs::write(&path, &data).unwrap();
        let off = mp3_byte_at(&path, 1).expect("offset");
        assert!(off > 400, "{off}");
        assert!(off < 40 * 417, "{off}");
        let _ = std::fs::remove_file(&path);
        MP3_INDEX.lock().unwrap().take();
    }

    #[test]
    fn status_playing_flag_roundtrip() {
        let s = Status {
            playing: true,
            ..Status::default()
        };
        let json = s.to_json();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["playing"], true);
        let back: Status = serde_json::from_str(&json).unwrap();
        assert!(back.playing);
    }
}
