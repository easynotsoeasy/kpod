//! Show notes: feed item descriptions as plain text, stored one file per
//! episode under `var/notes/` (never in catalog.json or status.json), and
//! chapter timestamps found in them.

use std::path::{Path, PathBuf};

use crate::chapters::Chapter;

/// Notes files are capped at about this many bytes.
pub const MAX_NOTES_BYTES: usize = 20 * 1024;

/// `<dir>/<hash>.txt` for an episode id.
pub fn notes_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{}.txt", file_stem(id)))
}

/// `<dir>/<hash>.chapters.json`: cached `podcast:chapters` result.
pub fn chapters_cache_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{}.chapters.json", file_stem(id)))
}

/// Stable file name part for an episode id.
pub fn file_stem(id: &str) -> String {
    format!("{:016x}", crate::catalog::stable_hash(id))
}

/// Write `text` unless the file already holds exactly that. True when written.
pub fn write_if_changed(path: &Path, text: &str) -> std::io::Result<bool> {
    if std::fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(true)
}

/// Store an episode's notes from raw feed text. True when the file changed.
pub fn store(dir: &Path, id: &str, raw: &str) -> std::io::Result<bool> {
    let text = truncate(&html_to_text(raw), MAX_NOTES_BYTES);
    write_if_changed(&notes_path(dir, id), &text)
}

/// Delete notes and chapter caches for episodes not in `keep_ids`.
/// Returns how many files were removed.
pub fn prune<'a>(dir: &Path, keep_ids: impl IntoIterator<Item = &'a str>) -> usize {
    let keep: std::collections::HashSet<String> = keep_ids.into_iter().map(file_stem).collect();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stem = name.split('.').next().unwrap_or("");
        let ours = stem.len() == 16 && stem.bytes().all(|b| b.is_ascii_hexdigit());
        if ours && !keep.contains(stem) && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Cut `text` to at most `max` bytes on a character boundary, marking the cut.
pub fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", text[..end].trim_end())
}

/// Description HTML (or plain text) to readable text: paragraphs and line
/// breaks kept, tags dropped, entities decoded, links as `text (url)`.
pub fn html_to_text(input: &str) -> String {
    if !looks_like_html(input) {
        return tidy(&decode_entities(&input.replace("\r\n", "\n")), false);
    }
    let mut out = String::new();
    // Open links: (href, byte offset in `out` where the link text starts).
    let mut links: Vec<(String, usize)> = Vec::new();
    let mut rest = input;
    while let Some(lt) = rest.find('<') {
        push_text(&mut out, &rest[..lt]);
        let after = &rest[lt + 1..];
        let Some(gt) = after.find('>') else {
            push_text(&mut out, &rest[lt..]);
            rest = "";
            break;
        };
        let tag = &after[..gt];
        rest = &after[gt + 1..];
        if tag.starts_with("!--") {
            if let Some(end) = rest.find("-->").filter(|_| !tag.ends_with("--")) {
                rest = &rest[end + 3..];
            }
            continue;
        }
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match name.as_str() {
            "script" | "style" if !closing => {
                let end_tag = format!("</{name}");
                rest = match rest.to_ascii_lowercase().find(&end_tag) {
                    Some(i) => rest[i..].find('>').map_or("", |j| &rest[i + j + 1..]),
                    None => "",
                };
            }
            "br" => out.push('\n'),
            "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "ul" | "ol"
            | "table" | "tr" | "section" | "article" | "pre" | "hr" => {
                out.push_str("\n\n");
            }
            "li" if !closing => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str("• ");
            }
            "li" => out.push('\n'),
            "a" if !closing => links.push((attr(tag, "href").unwrap_or_default(), out.len())),
            "a" => {
                if let Some((href, start)) = links.pop() {
                    let text = out[start.min(out.len())..].trim().to_string();
                    if show_href(&text, &href) {
                        out.push_str(&format!(" ({href})"));
                    }
                }
            }
            _ => {}
        }
    }
    push_text(&mut out, rest);
    tidy(&out, true)
}

fn looks_like_html(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        "<p", "<br", "<a ", "<div", "<li", "</", "<b>", "<i>", "<strong", "<em>",
    ]
    .iter()
    .any(|t| lower.contains(t))
}

/// Append HTML text, collapsing whitespace runs to one space.
fn push_text(out: &mut String, raw: &str) {
    let decoded = decode_entities(raw);
    for c in decoded.chars() {
        if c.is_whitespace() && c != '\u{a0}' {
            if !out.ends_with(' ') && !out.ends_with('\n') && !out.is_empty() {
                out.push(' ');
            }
        } else {
            out.push(if c == '\u{a0}' { ' ' } else { c });
        }
    }
}

/// Trim lines and allow at most one blank line in a row.
fn tidy(text: &str, html: bool) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in text.lines() {
        let line = if html { line.trim() } else { line.trim_end() };
        if line.is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(line);
    }
    out
}

/// Value of `name="..."` (or single quotes, or bare) in a tag body.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before_ok = at > 0 && lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = tag[at + name.len()..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let rest = rest[1..].trim_start();
        let value = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
            _ => rest.split(|c: char| c.is_whitespace()).next().unwrap_or(""),
        };
        return Some(decode_entities(value.trim_end_matches('/')));
    }
    None
}

/// Whether to print a link's URL after its text: not when the text already
/// is that URL (or a URL at all), and only for web or mail links.
fn show_href(text: &str, href: &str) -> bool {
    let href_l = href.to_ascii_lowercase();
    if !(href_l.starts_with("http://")
        || href_l.starts_with("https://")
        || href_l.starts_with("mailto:"))
    {
        return false;
    }
    if text.is_empty() {
        return true;
    }
    let bare = |s: &str| {
        s.to_ascii_lowercase()
            .trim_start_matches("mailto:")
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_start_matches("www.")
            .trim_end_matches('/')
            .to_string()
    };
    let text_is_url = text.contains("://") || text.starts_with("www.");
    !text_is_url && bare(text) != bare(href)
}

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let semi = after.find(';').filter(|&i| i <= 10);
        let decoded = semi.and_then(|i| entity(&after[..i]));
        match (semi, decoded) {
            (Some(i), Some(c)) => {
                out.push(c);
                rest = &after[i + 1..];
            }
            _ => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(code);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "bull" => '•',
        "middot" => '·',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "deg" => '°',
        "eacute" => 'é',
        _ => return None,
    })
}

/// Seconds for `M:SS`, `MM:SS` or `H:MM:SS` (two-part times are minutes
/// and seconds: `1:05` is 65 s, `01:05:00` is 3900 s).
pub fn parse_timestamp(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split(':').collect();
    let num = |p: &str, min: usize, max: usize| -> Option<u64> {
        (p.len() >= min && p.len() <= max && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse().ok())
            .flatten()
    };
    match parts.as_slice() {
        [m, s] => {
            let (m, s) = (num(m, 1, 3)?, num(s, 2, 2)?);
            (s < 60).then_some(m * 60 + s)
        }
        [h, m, s] => {
            let (h, m, s) = (num(h, 1, 2)?, num(m, 2, 2)?, num(s, 2, 2)?);
            (m < 60 && s < 60).then_some(h * 3600 + m * 60 + s)
        }
        _ => None,
    }
}

const SEPARATORS: &[char] = &[' ', '\t', '-', '–', '—', ':', '|', '.', ')', ']'];

/// Chapters from timestamps in show notes: a time at the start of a line
/// (`00:07 – Intro`, `(1:23:45) Topic`, `- 12:00 Topic`) or in brackets at
/// the end (`Topic (12:00)`). A list needs at least two entries in rising
/// order; times past `duration` are dropped.
pub fn chapters_from_text(text: &str, duration: Option<u64>) -> Vec<Chapter> {
    let mut out: Vec<Chapter> = Vec::new();
    for line in text.lines() {
        let Some((start, title)) = line_chapter(line) else {
            continue;
        };
        if duration.is_some_and(|d| d > 0 && start >= d) {
            continue;
        }
        if out.last().is_some_and(|last| start <= last.start) {
            continue;
        }
        out.push(Chapter { start, title });
    }
    if out.len() < 2 {
        out.clear();
    }
    out
}

fn line_chapter(line: &str) -> Option<(u64, String)> {
    let line = line
        .trim()
        .trim_start_matches(['•', '*', '·', '-', '–', '—'])
        .trim_start();
    if let Some(found) = leading_time(line) {
        return Some(found);
    }
    trailing_time(line)
}

fn leading_time(line: &str) -> Option<(u64, String)> {
    let (open, body) = match line.chars().next()? {
        c @ ('(' | '[') => (Some(c), &line[1..]),
        _ => (None, line),
    };
    let len = body
        .find(|c: char| !(c.is_ascii_digit() || c == ':'))
        .unwrap_or(body.len());
    let start = parse_timestamp(&body[..len])?;
    let mut rest = &body[len..];
    if let Some(open) = open {
        let close = if open == '(' { ')' } else { ']' };
        rest = rest.strip_prefix(close)?;
    } else if !rest.starts_with(SEPARATORS) {
        return None; // "10:30am", "12:00pm"
    }
    let title = rest.trim_start_matches(SEPARATORS).trim();
    let first_word = title
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if title.is_empty() || matches!(first_word.as_str(), "am" | "pm" | "a.m." | "p.m.") {
        return None;
    }
    Some((start, title.to_string()))
}

fn trailing_time(line: &str) -> Option<(u64, String)> {
    let close = line.chars().last()?;
    let open = match close {
        ')' => '(',
        ']' => '[',
        _ => return None,
    };
    let inner_start = line.rfind(open)?;
    let start = parse_timestamp(&line[inner_start + 1..line.len() - 1])?;
    let title = line[..inner_start]
        .trim_end()
        .trim_end_matches(SEPARATORS)
        .trim();
    if title.is_empty() {
        return None;
    }
    Some((start, title.to_string()))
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

    #[test]
    fn html_paragraphs_breaks_and_entities() {
        let html = "<p>Hello &amp; welcome.<br />\nSecond&nbsp;line &#8211; dash</p><p><br></p>\n<p>Third &lt;para&gt; &rsquo;s</p>";
        assert_eq!(
            html_to_text(html),
            "Hello & welcome.\nSecond line – dash\n\nThird <para> ’s"
        );
    }

    #[test]
    fn html_links_keep_text_and_url() {
        let html = r##"<p>Sponsor: <a href="https://lexfridman.com/s/shop">https://shop.md/lex</a><br/>
Read <a href="https://example.com/post?a=1&amp;b=2">the post</a>.<br/>
Site: <a href="https://lexfridman.com/podcast">https://lexfridman.com/podcast</a><br/>
<a href="http://www.lucybiggers.com/">www.lucybiggers.com</a> <a href="#top">top</a></p>"##;
        assert_eq!(
            html_to_text(html),
            "Sponsor: https://shop.md/lex\nRead the post (https://example.com/post?a=1&b=2).\nSite: https://lexfridman.com/podcast\nwww.lucybiggers.com top"
        );
    }

    #[test]
    fn html_lists_scripts_and_whitespace() {
        let html = "<div>Intro</div><ul><li>One</li><li> Two  words </li></ul><script>var x = '<p>';</script><style>p{}</style><!-- note --><b>Bold</b>   end";
        assert_eq!(
            html_to_text(html),
            "Intro\n\n• One\n• Two words\n\nBold end"
        );
    }

    #[test]
    fn plain_text_keeps_its_lines() {
        let text = "Line one\r\nLine two &amp; more\n\n\n\nAfter gap   ";
        assert_eq!(html_to_text(text), "Line one\nLine two & more\n\nAfter gap");
    }

    #[test]
    fn truncates_on_a_char_boundary() {
        let s = "ééééé";
        let t = truncate(s, 6);
        assert!(t.len() <= 6, "{t}");
        assert!(t.ends_with('…'));
        assert_eq!(truncate("short", 100), "short");
    }

    #[test]
    fn timestamps_parse_minutes_and_hours() {
        assert_eq!(parse_timestamp("1:05"), Some(65));
        assert_eq!(parse_timestamp("01:05"), Some(65));
        assert_eq!(parse_timestamp("01:05:00"), Some(3900));
        assert_eq!(parse_timestamp("1:23:45"), Some(5025));
        assert_eq!(parse_timestamp("00:07"), Some(7));
        assert_eq!(parse_timestamp("120:00"), Some(7200));
        assert_eq!(parse_timestamp("1:5"), None);
        assert_eq!(parse_timestamp("1:65"), None);
        assert_eq!(parse_timestamp("1:60:00"), None);
        assert_eq!(parse_timestamp("1:2:03"), None);
        assert_eq!(parse_timestamp("12"), None);
        assert_eq!(parse_timestamp("a:00"), None);
    }

    #[test]
    fn lex_style_outline() {
        let notes = "OUTLINE:\n(00:00) – Introduction\n(02:26) – Sponsors, Comments, and Reflections\n(1:00:32) – Leaving OpenAI\n(3:41:41) – The nature of good and evil";
        assert_eq!(
            chapters_from_text(notes, Some(4 * 3600)),
            vec![
                ch(0, "Introduction"),
                ch(146, "Sponsors, Comments, and Reflections"),
                ch(3632, "Leaving OpenAI"),
                ch(13301, "The nature of good and evil"),
            ]
        );
    }

    #[test]
    fn other_timestamp_layouts() {
        let notes = "00:07 – Cold open\n1:23 - First topic\n- 12:00 Second topic\n[25:30] Third\nWrap-up (1:01:05)";
        assert_eq!(
            chapters_from_text(notes, None),
            vec![
                ch(7, "Cold open"),
                ch(83, "First topic"),
                ch(720, "Second topic"),
                ch(1530, "Third"),
                ch(3665, "Wrap-up"),
            ]
        );
    }

    #[test]
    fn time_like_text_is_not_a_chapter() {
        let notes = "Recorded at 10:30 in Austin.\nLive at 12:00pm ET\n7:30 PM show tonight\nScore was 2:1 (great game)\nRatio 16:9 screen\nCall (555) 123:4567";
        assert!(chapters_from_text(notes, None).is_empty());
    }

    #[test]
    fn a_single_time_is_not_a_list() {
        assert!(chapters_from_text("Skip to 05:00 – the good part", None).is_empty());
    }

    #[test]
    fn out_of_order_and_too_late_times_are_dropped() {
        let notes =
            "00:00 Intro\n10:00 Middle\n05:00 Stray mention\n20:00 End\n2:00:00 Beyond the end";
        assert_eq!(
            chapters_from_text(notes, Some(3000)),
            vec![ch(0, "Intro"), ch(600, "Middle"), ch(1200, "End")]
        );
    }

    #[test]
    fn note_files_are_rewritten_only_on_change() {
        let dir = std::env::temp_dir().join(format!("kpod-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = notes_path(&dir, "feed__episode.mp3");
        assert!(path.to_string_lossy().ends_with(".txt"));
        assert!(write_if_changed(&path, "one").unwrap());
        assert!(!write_if_changed(&path, "one").unwrap());
        assert!(write_if_changed(&path, "two").unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        assert_ne!(file_stem("a"), file_stem("b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_converts_and_prune_keeps_only_listed_episodes() {
        let dir = std::env::temp_dir().join(format!("kpod-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(store(&dir, "keep", "<p>Hi &amp; bye</p>").unwrap());
        assert!(!store(&dir, "keep", "<p>Hi &amp; bye</p>").unwrap());
        assert_eq!(
            std::fs::read_to_string(notes_path(&dir, "keep")).unwrap(),
            "Hi & bye"
        );
        store(&dir, "gone", "old").unwrap();
        std::fs::write(chapters_cache_path(&dir, "gone"), "[]").unwrap();
        std::fs::write(dir.join("README"), "not ours").unwrap();
        assert_eq!(prune(&dir, ["keep"]), 2);
        assert!(notes_path(&dir, "keep").exists());
        assert!(!notes_path(&dir, "gone").exists());
        assert!(dir.join("README").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
