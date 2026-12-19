//! Cover art as small grayscale thumbnails under `var/art/`, one file per
//! image URL (`<hash>.jpg`), so a changed URL is a new file and an unchanged
//! one is never fetched again. A downloaded episode with no image URL at all
//! (its own or the show's) uses the file's ID3 picture (key `apic:<id>`).
//! The WAF only ever loads these thumbnails.

use std::collections::HashSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageReader, Limits};

use crate::catalog::CatalogEpisode;

/// Longest side of a thumbnail, in pixels.
pub const THUMB_PX: u32 = 300;
/// Largest source image downloaded.
pub const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
/// Total size of `var/art/` before new art is skipped.
pub const STORE_CAP_BYTES: u64 = 20 * 1024 * 1024;
const JPEG_QUALITY: u8 = 80;

/// Thumbnail file name for an image URL (or any other key).
pub fn file_name(key: &str) -> String {
    format!("{:016x}.jpg", crate::catalog::stable_hash(key))
}

pub fn path_for(dir: &Path, key: &str) -> PathBuf {
    dir.join(file_name(key))
}

/// Art key of a downloaded file's ID3 picture.
pub fn picture_key(id: &str) -> String {
    format!("apic:{id}")
}

/// Where a thumbnail comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Url(String),
    /// The ID3 picture of the downloaded episode `id`.
    Picture(String),
}

impl Source {
    pub fn key(&self) -> String {
        match self {
            Source::Url(url) => url.clone(),
            Source::Picture(id) => picture_key(id),
        }
    }
}

/// Art keys for a row, best first: a queued or downloaded row's
/// (`specific`) own image, the show cover, then (with neither URL) the
/// file's ID3 picture.
pub fn candidates(ep: &CatalogEpisode, specific: bool) -> Vec<String> {
    let mut keys = Vec::new();
    if specific {
        keys.extend(ep.image.clone());
    }
    keys.extend(ep.feed_image.clone());
    if specific && ep.image.is_none() && ep.feed_image.is_none() {
        keys.push(picture_key(&ep.id));
    }
    keys
}

/// Thumbnail file name for a row, or "" when none of its art is stored.
pub fn row_art(ep: &CatalogEpisode, specific: bool, stored: impl Fn(&str) -> bool) -> String {
    candidates(ep, specific)
        .iter()
        .map(|key| file_name(key))
        .find(|name| stored(name))
        .unwrap_or_default()
}

/// Every thumbnail the store should hold: each show cover, plus the own
/// image of queued and downloaded episodes (or, for a downloaded one with no
/// image URL at all, its ID3 picture). No duplicates.
pub fn wanted(
    catalog: &[CatalogEpisode],
    specific: impl Fn(&str) -> bool,
    downloaded: impl Fn(&str) -> bool,
) -> Vec<Source> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push = |src: Source| {
        if seen.insert(src.key()) {
            out.push(src);
        }
    };
    for ep in catalog {
        if let Some(url) = &ep.feed_image {
            push(Source::Url(url.clone()));
        }
    }
    for ep in catalog.iter().filter(|e| specific(&e.id)) {
        match (&ep.image, &ep.feed_image) {
            (Some(url), _) => push(Source::Url(url.clone())),
            (None, None) if downloaded(&ep.id) => push(Source::Picture(ep.id.clone())),
            _ => {}
        }
    }
    out
}

/// Decode a JPEG or PNG and return a grayscale JPEG that fits in
/// [`THUMB_PX`] square, keeping the aspect ratio. Smaller images are not
/// enlarged.
pub fn thumbnail(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("image: {e}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8000);
    limits.max_image_height = Some(8000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| format!("image: {e}"))?;
    let small = if img.width() > THUMB_PX || img.height() > THUMB_PX {
        img.thumbnail(THUMB_PX, THUMB_PX)
    } else {
        img
    };
    let gray = DynamicImage::ImageLuma8(small.to_luma8());
    let mut out = Vec::new();
    gray.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
        &mut out,
        JPEG_QUALITY,
    ))
    .map_err(|e| format!("encode thumbnail: {e}"))?;
    Ok(out)
}

/// Total bytes of the files in `dir`.
pub fn store_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

/// Remove thumbnails whose names are not in `keep`. Returns the count.
pub fn prune(dir: &Path, keep: &HashSet<String>) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = name.len() == 20
            && name.ends_with(".jpg")
            && name[..16].bytes().all(|b| b.is_ascii_hexdigit());
        if ours && !keep.contains(&name) && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, ImageFormat, Rgb, RgbImage};

    fn encoded(w: u32, h: u32, format: ImageFormat) -> Vec<u8> {
        let img = RgbImage::from_fn(w, h, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 128]));
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img)
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    fn decode(bytes: &[u8]) -> DynamicImage {
        image::load_from_memory_with_format(bytes, ImageFormat::Jpeg).unwrap()
    }

    #[test]
    fn large_png_shrinks_to_a_grayscale_jpeg_keeping_aspect() {
        let thumb = thumbnail(&encoded(1200, 800, ImageFormat::Png)).unwrap();
        assert_eq!(&thumb[..2], b"\xff\xd8", "JPEG output");
        let img = decode(&thumb);
        assert_eq!(img.dimensions(), (300, 200));
        assert_eq!(img.color(), image::ColorType::L8);
    }

    #[test]
    fn tall_jpeg_fits_the_box() {
        let img = decode(&thumbnail(&encoded(500, 1000, ImageFormat::Jpeg)).unwrap());
        assert_eq!(img.dimensions(), (150, 300));
    }

    #[test]
    fn small_images_are_not_enlarged() {
        let img = decode(&thumbnail(&encoded(120, 90, ImageFormat::Png)).unwrap());
        assert_eq!(img.dimensions(), (120, 90));
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(thumbnail(b"<html>not an image</html>").is_err());
        assert!(thumbnail(&[]).is_err());
    }

    fn row(id: &str, cover: Option<&str>, own: Option<&str>) -> CatalogEpisode {
        CatalogEpisode {
            id: id.into(),
            feed_id: "show".into(),
            feed: "Show".into(),
            title: id.into(),
            url: format!("https://x/{id}.mp3"),
            file: format!("show/{id}.mp3"),
            content_type: "audio/mpeg".into(),
            size: None,
            duration: None,
            pub_date: None,
            transcript_url: None,
            transcript_type: None,
            chapters_url: None,
            feed_image: cover.map(str::to_string),
            image: own.map(str::to_string),
        }
    }

    #[test]
    fn rows_use_their_own_art_only_when_queued_or_downloaded() {
        let ep = row("e1", Some("https://x/cover.jpg"), Some("https://x/e1.jpg"));
        let all = |_: &str| true;
        assert_eq!(row_art(&ep, true, all), file_name("https://x/e1.jpg"));
        assert_eq!(row_art(&ep, false, all), file_name("https://x/cover.jpg"));
        let cover_only = |name: &str| name == file_name("https://x/cover.jpg");
        assert_eq!(
            row_art(&ep, true, cover_only),
            file_name("https://x/cover.jpg")
        );
        assert_eq!(row_art(&ep, true, |_| false), "");

        let plain = row("e2", Some("https://x/cover.jpg"), None);
        assert_eq!(row_art(&plain, true, all), file_name("https://x/cover.jpg"));
        let bare = row("e3", None, None);
        assert_eq!(row_art(&bare, true, all), file_name("apic:e3"));
        assert_eq!(row_art(&bare, false, all), "");
    }

    #[test]
    fn wanted_lists_covers_then_queued_art_once() {
        let cat = vec![
            row("a", Some("https://x/cover.jpg"), Some("https://x/a.jpg")),
            row("b", Some("https://x/cover.jpg"), Some("https://x/b.jpg")),
            row("c", Some("https://x/cover.jpg"), None),
            row("d", None, None),
            row("e", None, None),
        ];
        let queued = |id: &str| id != "b";
        let downloaded = |id: &str| id == "c" || id == "d";
        assert_eq!(
            wanted(&cat, queued, downloaded),
            vec![
                Source::Url("https://x/cover.jpg".into()),
                Source::Url("https://x/a.jpg".into()),
                Source::Picture("d".into()),
            ]
        );
    }

    #[test]
    fn file_names_follow_the_url_and_prune_keeps_listed_ones() {
        assert_eq!(file_name("https://x/a.jpg"), file_name("https://x/a.jpg"));
        assert_ne!(file_name("https://x/a.jpg"), file_name("https://x/b.jpg"));
        let dir = std::env::temp_dir().join(format!("kpod-art-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let keep = file_name("keep");
        std::fs::write(dir.join(&keep), b"12345").unwrap();
        std::fs::write(dir.join(file_name("old")), b"123").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        assert_eq!(store_size(&dir), 9);
        assert_eq!(prune(&dir, &HashSet::from([keep.clone()])), 1);
        assert!(dir.join(&keep).exists());
        assert!(dir.join("notes.txt").exists(), "other files are left alone");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
