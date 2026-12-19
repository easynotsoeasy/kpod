//! Episode chapters from Podcasting 2.0 chapter JSON and ID3v2 CHAP frames.
//! (Timestamps in show notes are in [`crate::notes::chapters_from_text`].)

use serde::{Deserialize, Serialize};

/// Largest ID3 tag read from an episode file.
pub const MAX_ID3_BYTES: usize = 16 * 1024 * 1024;
/// Largest `podcast:chapters` document fetched.
pub const MAX_JSON_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    /// Seconds into the episode.
    pub start: u64,
    pub title: String,
}

/// Index of the chapter playing at `pos` seconds.
pub fn index_at(chapters: &[Chapter], pos: u64) -> Option<usize> {
    chapters.iter().rposition(|c| c.start <= pos)
}

pub fn starts(chapters: &[Chapter]) -> Vec<u64> {
    chapters.iter().map(|c| c.start).collect()
}

/// Sort by start, drop blank titles and repeated starts.
fn normalize(mut list: Vec<Chapter>) -> Vec<Chapter> {
    for c in &mut list {
        c.title = c.title.trim().to_string();
    }
    list.retain(|c| !c.title.is_empty());
    list.sort_by_key(|c| c.start);
    list.dedup_by_key(|c| c.start);
    list
}

/// Podcasting 2.0 chapters (`{"chapters":[{"startTime":0,"title":"…"}]}`).
/// Entries marked `"toc": false` are not listed.
pub fn from_json(body: &[u8]) -> Result<Vec<Chapter>, String> {
    let doc: serde_json::Value =
        serde_json::from_slice(body).map_err(|e| format!("chapters JSON: {e}"))?;
    let items = doc
        .get("chapters")
        .and_then(|c| c.as_array())
        .ok_or_else(|| "chapters JSON has no chapters list".to_string())?;
    let list = items
        .iter()
        .filter(|c| c.get("toc").and_then(|t| t.as_bool()) != Some(false))
        .filter_map(|c| {
            let start = c.get("startTime")?.as_f64()?;
            let title = c.get("title")?.as_str()?;
            (start >= 0.0).then(|| Chapter {
                start: start as u64,
                title: title.to_string(),
            })
        })
        .collect();
    Ok(normalize(list))
}

fn syncsafe(b: &[u8]) -> usize {
    b.iter()
        .take(4)
        .fold(0, |n, &x| (n << 7) | (x & 0x7f) as usize)
}

/// Total size (header included) of the ID3v2 tag whose 10-byte header is
/// `header`; `None` when the file does not start with one.
pub fn id3_tag_len(header: &[u8]) -> Option<usize> {
    if header.len() < 10 || &header[..3] != b"ID3" {
        return None;
    }
    let footer = if header[3] == 4 && header[5] & 0x10 != 0 {
        10
    } else {
        0
    };
    Some(10 + syncsafe(&header[6..10]) + footer)
}

/// Undo ID3 unsynchronisation (`FF 00` → `FF`).
fn unsync(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        out.push(data[i]);
        if data[i] == 0xff && data.get(i + 1) == Some(&0) {
            i += 1;
        }
        i += 1;
    }
    out
}

struct Frame<'a> {
    id: &'a [u8],
    body: std::borrow::Cow<'a, [u8]>,
}

/// Frames in `data` (v2.3 or v2.4 layout).
fn frames(data: &[u8], version: u8) -> Vec<Frame<'_>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 10 <= data.len() {
        let id = &data[i..i + 4];
        if !id
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            break;
        }
        let size = if version == 4 {
            syncsafe(&data[i + 4..i + 8])
        } else {
            u32::from_be_bytes([data[i + 4], data[i + 5], data[i + 6], data[i + 7]]) as usize
        };
        let format = data[i + 9];
        let end = i + 10 + size;
        if end > data.len() {
            break;
        }
        let mut body: std::borrow::Cow<[u8]> = (&data[i + 10..end]).into();
        if version == 4 {
            // Data length indicator, then per-frame unsynchronisation.
            if format & 0x01 != 0 && body.len() >= 4 {
                body = body[4..].to_vec().into();
            }
            if format & 0x02 != 0 {
                body = unsync(&body).into();
            }
        }
        out.push(Frame { id, body });
        i = end;
    }
    out
}

fn decode_text(body: &[u8]) -> String {
    let Some((&enc, text)) = body.split_first() else {
        return String::new();
    };
    let utf16 = |bytes: &[u8], big: bool| {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|p| {
                if big {
                    u16::from_be_bytes([p[0], p[1]])
                } else {
                    u16::from_le_bytes([p[0], p[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    let s = match enc {
        0 => text.iter().map(|&b| b as char).collect(),
        1 => match text {
            [0xff, 0xfe, rest @ ..] => utf16(rest, false),
            [0xfe, 0xff, rest @ ..] => utf16(rest, true),
            _ => utf16(text, false),
        },
        2 => utf16(text, true),
        _ => String::from_utf8_lossy(text).into_owned(),
    };
    s.trim_end_matches('\0')
        .split('\0')
        .next()
        .unwrap_or("")
        .to_string()
}

/// Chapters from the ID3v2.3/2.4 CHAP frames in `tag` (the tag bytes from
/// the start of the file). Empty when there are none.
/// The first source in `sources` (label, loader) that yields chapters, tried
/// in order and only as far as needed; `(empty, last label)` when none do.
pub fn first_found(
    sources: &mut [(&'static str, &mut dyn FnMut() -> Vec<Chapter>)],
) -> (Vec<Chapter>, &'static str) {
    let mut label = "";
    for (name, load) in sources.iter_mut() {
        label = name;
        let list = load();
        if !list.is_empty() {
            return (list, name);
        }
    }
    (Vec::new(), label)
}

/// The frame area of a v2.3/v2.4 tag (tag-level unsynchronisation undone,
/// extended header skipped) and its major version.
fn tag_frames(tag: &[u8]) -> Option<(Vec<u8>, u8)> {
    let len = id3_tag_len(tag)?;
    let version = tag[3];
    if version != 3 && version != 4 {
        return None;
    }
    let flags = tag[5];
    let end = len.min(tag.len());
    let mut body: Vec<u8> = tag[10..end].to_vec();
    if version == 3 && flags & 0x80 != 0 {
        body = unsync(&body);
    }
    let mut start = 0;
    if flags & 0x40 != 0 && body.len() >= 4 {
        start = if version == 4 {
            syncsafe(&body[..4])
        } else {
            4 + u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize
        };
    }
    Some((body.get(start..)?.to_vec(), version))
}

/// Chapters from ID3v2.3/2.4 `CHAP` frames.
pub fn from_id3(tag: &[u8]) -> Vec<Chapter> {
    let Some((data, version)) = tag_frames(tag) else {
        return Vec::new();
    };
    let mut list = Vec::new();
    for frame in frames(&data, version) {
        if frame.id != b"CHAP" {
            continue;
        }
        let b = &frame.body;
        let Some(nul) = b.iter().position(|&x| x == 0) else {
            continue;
        };
        let times = nul + 1;
        if b.len() < times + 16 {
            continue;
        }
        let start_ms = u32::from_be_bytes([b[times], b[times + 1], b[times + 2], b[times + 3]]);
        let title = frames(&b[times + 16..], version)
            .into_iter()
            .find(|f| f.id == b"TIT2")
            .map(|f| decode_text(&f.body))
            .unwrap_or_default();
        list.push(Chapter {
            start: u64::from(start_ms) / 1000,
            title,
        });
    }
    let n = list.len();
    for (i, c) in list.iter_mut().enumerate() {
        if c.title.trim().is_empty() {
            c.title = format!("Chapter {} of {n}", i + 1);
        }
    }
    normalize(list)
}

/// Image bytes of the tag's `APIC` picture: the front cover (type 3) if
/// there is one, else the first picture.
pub fn picture_from_id3(tag: &[u8]) -> Option<Vec<u8>> {
    let (data, version) = tag_frames(tag)?;
    let mut first = None;
    for frame in frames(&data, version) {
        if frame.id != b"APIC" {
            continue;
        }
        let b = &frame.body;
        let (&enc, rest) = b.split_first()?;
        let Some(mime_end) = rest.iter().position(|&x| x == 0) else {
            continue;
        };
        let Some((&kind, rest)) = rest[mime_end + 1..].split_first() else {
            continue;
        };
        // Description, terminated by 00 (Latin-1/UTF-8) or 00 00 (UTF-16).
        let desc_end = if enc == 1 || enc == 2 {
            (0..rest.len().saturating_sub(1))
                .step_by(2)
                .find(|&i| rest[i] == 0 && rest[i + 1] == 0)
                .map(|i| i + 2)
        } else {
            rest.iter().position(|&x| x == 0).map(|i| i + 1)
        };
        let Some(image) = desc_end
            .and_then(|i| rest.get(i..))
            .filter(|d| !d.is_empty())
        else {
            continue;
        };
        if kind == 3 {
            return Some(image.to_vec());
        }
        first.get_or_insert_with(|| image.to_vec());
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(start: u64, title: &str) -> Chapter {
        Chapter {
            start,
            title: title.to_string(),
        }
    }

    fn size_bytes(n: usize, version: u8) -> [u8; 4] {
        if version == 4 {
            [
                (n >> 21 & 0x7f) as u8,
                (n >> 14 & 0x7f) as u8,
                (n >> 7 & 0x7f) as u8,
                (n & 0x7f) as u8,
            ]
        } else {
            (n as u32).to_be_bytes()
        }
    }

    fn frame(id: &[u8], body: &[u8], version: u8) -> Vec<u8> {
        let mut f = id.to_vec();
        f.extend(size_bytes(body.len(), version));
        f.extend([0, 0]);
        f.extend(body);
        f
    }

    fn utf16_title(s: &str) -> Vec<u8> {
        let mut b = vec![1, 0xff, 0xfe];
        for u in s.encode_utf16() {
            b.extend(u.to_le_bytes());
        }
        b.extend([0, 0]);
        b
    }

    fn chap(elem: &str, start_ms: u32, end_ms: u32, title: Option<Vec<u8>>, v: u8) -> Vec<u8> {
        let mut body = elem.as_bytes().to_vec();
        body.push(0);
        body.extend(start_ms.to_be_bytes());
        body.extend(end_ms.to_be_bytes());
        body.extend([0xff; 8]);
        if let Some(t) = title {
            body.extend(frame(b"TIT2", &t, v));
        }
        frame(b"CHAP", &body, v)
    }

    fn tag(version: u8, frames: &[Vec<u8>]) -> Vec<u8> {
        let mut body: Vec<u8> = frames.concat();
        body.extend([0u8; 32]); // padding
        let mut t = b"ID3".to_vec();
        t.extend([version, 0, 0]);
        t.extend(size_bytes(body.len(), 4)); // header size is always syncsafe
        t.extend(body);
        t.extend(b"\xff\xfbaudio");
        t
    }

    fn apic(kind: u8, enc: u8, desc: &[u8], image: &[u8], v: u8) -> Vec<u8> {
        let mut body = vec![enc];
        body.extend(b"image/jpeg\0");
        body.push(kind);
        body.extend(desc);
        body.extend(image);
        frame(b"APIC", &body, v)
    }

    #[test]
    fn picture_prefers_the_front_cover() {
        let t = tag(
            3,
            &[
                frame(b"TIT2", b"\0Title", 3),
                apic(0, 0, b"other\0", b"\xff\xd8first", 3),
                apic(3, 1, b"\xff\xfec\0\0\0", b"\xff\xd8cover", 3),
            ],
        );
        assert_eq!(picture_from_id3(&t).unwrap(), b"\xff\xd8cover");
        let t = tag(4, &[apic(0, 3, b"\0", b"\x89PNG", 4)]);
        assert_eq!(picture_from_id3(&t).unwrap(), b"\x89PNG");
        assert_eq!(
            picture_from_id3(&tag(3, &[frame(b"TIT2", b"\0x", 3)])),
            None
        );
        assert_eq!(picture_from_id3(b"\xff\xfbno tag"), None);
    }

    #[test]
    fn first_found_stops_at_the_first_source_with_chapters() {
        let mut tried = Vec::new();
        let some = || vec![ch(0, "A"), ch(60, "B")];
        {
            let mut feed = || {
                tried.push("feed");
                Vec::new()
            };
            let mut file = || some();
            let mut notes = || -> Vec<Chapter> { panic!("notes must not be read") };
            let mut youtube = || -> Vec<Chapter> { panic!("youtube must not be read") };
            let (list, from) = first_found(&mut [
                ("feed", &mut feed),
                ("file", &mut file),
                ("notes", &mut notes),
                ("youtube", &mut youtube),
            ]);
            assert_eq!((list.len(), from), (2, "file"));
        }
        assert_eq!(tried, ["feed"]);
        let mut none = Vec::new;
        let mut yt = || some();
        let (list, from) = first_found(&mut [("notes", &mut none), ("youtube", &mut yt)]);
        assert_eq!(
            (list.len(), from),
            (2, "youtube"),
            "YouTube is the last fallback"
        );
        let mut a = Vec::new;
        let mut b = Vec::new;
        assert_eq!(
            first_found(&mut [("notes", &mut a), ("youtube", &mut b)]),
            (vec![], "youtube")
        );
    }

    #[test]
    fn json_chapters() {
        let body = br#"{"version":"1.2.0","chapters":[
            {"startTime":0,"title":"Intro"},
            {"startTime":95.6,"title":"Topic one","img":"x.jpg"},
            {"startTime":60,"title":"Ad","toc":false},
            {"startTime":300,"title":"  "},
            {"startTime":200}
        ]}"#;
        assert_eq!(
            from_json(body).unwrap(),
            vec![ch(0, "Intro"), ch(95, "Topic one")]
        );
        assert!(from_json(b"{\"chapters\":3}").is_err());
        assert!(from_json(b"not json").is_err());
    }

    #[test]
    fn id3v23_chap_frames_with_utf16_titles() {
        let t = tag(
            3,
            &[
                frame(b"TIT2", &utf16_title("Episode"), 3),
                chap("ch1", 146_000, 635_000, Some(utf16_title("Sponsors")), 3),
                chap("ch0", 0, 146_000, Some(utf16_title("Introduction")), 3),
                frame(b"CTOC", b"toc\0\x01\x02ch0\0ch1\0", 3),
            ],
        );
        assert_eq!(id3_tag_len(&t), Some(t.len() - b"\xff\xfbaudio".len()));
        assert_eq!(
            from_id3(&t),
            vec![ch(0, "Introduction"), ch(146, "Sponsors")]
        );
    }

    #[test]
    fn id3v24_syncsafe_sizes_and_latin1_utf8_titles() {
        let mut latin = vec![0];
        latin.extend(b"Caf\xe9");
        let mut utf8 = vec![3];
        utf8.extend("Über".as_bytes());
        utf8.push(0);
        // A body over 127 bytes needs a real syncsafe size.
        let long = "x".repeat(200);
        let mut long_title = vec![3];
        long_title.extend(long.as_bytes());
        let t = tag(
            4,
            &[
                chap("a", 1_000, 2_000, Some(latin), 4),
                chap("b", 62_500, 70_000, Some(utf8), 4),
                chap("c", 3_723_000, 3_800_000, Some(long_title), 4),
            ],
        );
        assert_eq!(
            from_id3(&t),
            vec![ch(1, "Café"), ch(62, "Über"), ch(3723, &long)]
        );
    }

    #[test]
    fn untitled_chapters_get_a_number() {
        let t = tag(3, &[chap("a", 0, 1, None, 3), chap("b", 5_000, 6, None, 3)]);
        assert_eq!(
            from_id3(&t),
            vec![ch(0, "Chapter 1 of 2"), ch(5, "Chapter 2 of 2")]
        );
    }

    #[test]
    fn no_tag_or_no_chapters() {
        assert!(from_id3(b"\xff\xfb\x90\x00 plain mp3 frame").is_empty());
        assert!(from_id3(&tag(3, &[frame(b"TIT2", b"\0Title", 3)])).is_empty());
        assert!(from_id3(b"ID3").is_empty(), "short header");
        let mut truncated = tag(3, &[chap("a", 0, 1, Some(utf16_title("A")), 3)]);
        truncated.truncate(20);
        assert!(from_id3(&truncated).is_empty());
    }

    #[test]
    fn current_chapter_index() {
        let list = vec![ch(0, "A"), ch(100, "B"), ch(200, "C")];
        assert_eq!(index_at(&list, 0), Some(0));
        assert_eq!(index_at(&list, 99), Some(0));
        assert_eq!(index_at(&list, 100), Some(1));
        assert_eq!(index_at(&list, 5000), Some(2));
        assert_eq!(index_at(&[ch(10, "late")], 5), None);
        assert_eq!(starts(&list), vec![0, 100, 200]);
    }
}
