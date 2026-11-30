//! Pictures of media too big to decode, found without decoding them:
//!
//! 1. the freedesktop thumbnail cache (`~/.cache/thumbnails/…`, filled by
//!    file managers), checked against the file's mtime;
//! 2. a downscaling tool that never holds the full picture: `vipsthumbnail`
//!    (shrinks while decoding), else ImageMagick (`-define jpeg:size` lets a
//!    JPEG decode at a fraction of its size);
//! 3. the thumbnail a camera put in the JPEG's EXIF data (read from the first
//!    bytes of the file).
//!
//! Every function here blocks: run them off the main thread.

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use md5::{Digest, Md5};

use crate::media::{CANCELLED, Cancel, MAX_PIXELS, Picture, on_path, run};

/// The cache's sizes, biggest first (1024, 512, 256, 128 px).
const CACHE_SIZES: &[&str] = &["xx-large", "x-large", "large", "normal"];
/// How far into a JPEG its EXIF data is looked for.
const EXIF_SCAN: u64 = 256 * 1024;

/// The cached thumbnail of `path`, if a file manager made one and the file
/// hasn't changed since.
pub fn cached(path: &Path) -> Option<Picture> {
    let dir = cache_dir()?;
    let abs = std::path::absolute(path).ok()?;
    let mtime = std::fs::metadata(&abs).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    // The cache is keyed by the URI the file manager saw: the path as given,
    // or with symlinks resolved.
    let mut paths = vec![abs.clone()];
    if let Ok(real) = abs.canonicalize()
        && real != abs
    {
        paths.push(real);
    }
    for p in paths {
        let hash = hex(&Md5::digest(file_uri(&p).as_bytes()));
        for size in CACHE_SIZES {
            let Ok(png) = std::fs::read(dir.join(size).join(format!("{hash}.png"))) else { continue };
            // A thumbnail of an older version of the file is stale.
            if png_text(&png, "Thumb::MTime").is_some_and(|t| t.trim().parse::<u64>().ok() != Some(mtime)) {
                continue;
            }
            if let Some(picture) = from_png(png) {
                return Some(picture);
            }
        }
    }
    None
}

/// A picture of the image at `path` made without decoding it whole here.
pub fn of_image(path: &Path, cancel: Cancel) -> Result<Picture, String> {
    if let Some(p) = cached(path) {
        return Ok(p);
    }
    if let Some(p) = downscaled(path, cancel) {
        return Ok(p);
    }
    if cancel() {
        return Err(CANCELLED.into());
    }
    if let Some(jpeg) = exif(path) {
        let img = image::load_from_memory(&jpeg).map_err(|e| e.to_string())?;
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
        return Ok(Picture { png, width: img.width(), height: img.height() });
    }
    Err("too big to decode here, and no thumbnail found (a file manager's, ImageMagick, EXIF)".into())
}

fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("thumbnails"))
}

/// `file://` and the path, escaped the way GLib does (`g_filename_to_uri`),
/// which is what the cache's names hash.
fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A `tEXt` chunk's value from PNG bytes.
fn png_text(png: &[u8], key: &str) -> Option<String> {
    let mut i = 8;
    while i + 8 <= png.len() {
        let len = u32::from_be_bytes(png[i..i + 4].try_into().ok()?) as usize;
        let kind = &png[i + 4..i + 8];
        let data = png.get(i + 8..i + 8 + len)?;
        if kind == b"tEXt"
            && let Some(rest) = data.strip_prefix(key.as_bytes()).and_then(|r| r.strip_prefix(b"\0"))
        {
            return Some(String::from_utf8_lossy(rest).into_owned());
        }
        if kind == b"IDAT" || kind == b"IEND" {
            return None;
        }
        i += 12 + len;
    }
    None
}

/// PNG bytes as a picture: the size from its header, scaled down if huge.
fn from_png(png: Vec<u8>) -> Option<Picture> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(png[20..24].try_into().ok()?);
    if width.max(height) <= MAX_PIXELS {
        return Some(Picture { png, width, height });
    }
    let img = image::load_from_memory(&png).ok()?.thumbnail(MAX_PIXELS, MAX_PIXELS);
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(Picture { png: out, width: img.width(), height: img.height() })
}

/// The picture scaled to [`MAX_PIXELS`] by an outside tool.
fn downscaled(path: &Path, cancel: Cancel) -> Option<Picture> {
    let size = format!("{MAX_PIXELS}x{MAX_PIXELS}");
    let file = path.to_string_lossy().to_string();
    if on_path("vipsthumbnail") {
        let out =
            std::env::temp_dir().join(format!("ab-nui-thumb-{}-{}.png", std::process::id(), crate::media::next_id()));
        let ok =
            run(Command::new("vipsthumbnail").args([file.as_str(), "--size", size.as_str(), "-o"]).arg(&out), cancel)
                .is_some_and(|o| o.status.success());
        let png = std::fs::read(&out).ok();
        let _ = std::fs::remove_file(&out);
        if let Some(p) = png.filter(|_| ok).and_then(from_png) {
            return Some(p);
        }
    }
    let magick = ["magick", "convert"].into_iter().find(|p| on_path(p))?;
    // `jpeg:size` lets a JPEG decode at a fraction of its size; `[0]`: the
    // first frame/page only.
    let hint = format!("jpeg:size={}x{}", MAX_PIXELS * 2, MAX_PIXELS * 2);
    let out = run(
        Command::new(magick).args([
            "-define",
            hint.as_str(),
            &format!("{file}[0]"),
            "-auto-orient",
            "-thumbnail",
            &format!("{size}>"),
            "png:-",
        ]),
        cancel,
    )?;
    if !out.status.success() {
        return None;
    }
    from_png(out.stdout)
}

/// The JPEG thumbnail in a JPEG's EXIF data (IFD1).
fn exif(path: &Path) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    File::open(path).ok()?.take(EXIF_SCAN).read_to_end(&mut head).ok()?;
    exif_in(&head)
}

fn exif_in(jpeg: &[u8]) -> Option<Vec<u8>> {
    if !jpeg.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2;
    while i + 4 <= jpeg.len() {
        if jpeg[i] != 0xFF {
            return None;
        }
        let marker = jpeg[i + 1];
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        // The image data starts: no EXIF before it.
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        let len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
        let segment = jpeg.get(i + 4..i + 2 + len)?;
        if marker == 0xE1
            && let Some(tiff) = segment.strip_prefix(b"Exif\0\0")
        {
            return tiff_thumbnail(tiff);
        }
        i += 2 + len;
    }
    None
}

/// The thumbnail a TIFF structure (EXIF's) points at from its second IFD.
fn tiff_thumbnail(tiff: &[u8]) -> Option<Vec<u8>> {
    let le = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<usize> {
        let b: [u8; 2] = tiff.get(o..o + 2)?.try_into().ok()?;
        Some(if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) } as usize)
    };
    let u32_at = |o: usize| -> Option<usize> {
        let b: [u8; 4] = tiff.get(o..o + 4)?.try_into().ok()?;
        Some(if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) } as usize)
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd0 = u32_at(4)?;
    let ifd1 = u32_at(ifd0 + 2 + 12 * u16_at(ifd0)?)?;
    if ifd1 == 0 {
        return None;
    }
    let (mut offset, mut length) = (None, None);
    for n in 0..u16_at(ifd1)? {
        let entry = ifd1 + 2 + 12 * n;
        match u16_at(entry)? {
            0x0201 => offset = u32_at(entry + 8),
            0x0202 => length = u32_at(entry + 8),
            _ => {},
        }
    }
    let (offset, length) = (offset?, length?);
    let thumb = tiff.get(offset..offset.checked_add(length)?)?;
    thumb.starts_with(&[0xFF, 0xD8]).then(|| thumb.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_names_follow_the_freedesktop_spec() {
        // The example in the Thumbnail Managing Standard.
        let uri = file_uri(Path::new("/home/jens/photos/me.png"));
        assert_eq!(uri, "file:///home/jens/photos/me.png");
        assert_eq!(hex(&Md5::digest(uri.as_bytes())), "c6ee772d9e49320e97ec29a7eb5b1697");
        assert_eq!(file_uri(Path::new("/a b/ü#.jpg")), "file:///a%20b/%C3%BC%23.jpg");
    }

    fn png_with_text(key: &str, value: &str) -> Vec<u8> {
        let mut png = Vec::new();
        image::DynamicImage::new_rgb8(3, 2)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        // A tEXt chunk right after IHDR (8 + 25 bytes); the CRC isn't checked here.
        let data = format!("{key}\0{value}");
        let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(b"tEXt");
        chunk.extend_from_slice(data.as_bytes());
        chunk.extend_from_slice(&[0; 4]);
        png.splice(33..33, chunk);
        png
    }

    #[test]
    fn png_text_chunks_and_sizes() {
        let png = png_with_text("Thumb::MTime", "1700000000");
        assert_eq!(png_text(&png, "Thumb::MTime").as_deref(), Some("1700000000"));
        assert_eq!(png_text(&png, "Thumb::URI"), None);
        let p = from_png(png).unwrap();
        assert_eq!((p.width, p.height), (3, 2));
        assert!(from_png(b"not a png at all, no".to_vec()).is_none());
    }

    #[test]
    fn a_cached_thumbnail_is_used_only_while_fresh() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("big.jpg");
        std::fs::write(&file, b"pretend").unwrap();
        let mtime = std::fs::metadata(&file).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let hash = hex(&Md5::digest(file_uri(&std::path::absolute(&file).unwrap()).as_bytes()));
        let dir = home.path().join("cache/thumbnails/x-large");
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY: tests in this module don't read the environment concurrently.
        unsafe { std::env::set_var("XDG_CACHE_HOME", home.path().join("cache")) };

        std::fs::write(dir.join(format!("{hash}.png")), png_with_text("Thumb::MTime", &mtime.to_string())).unwrap();
        assert!(cached(&file).is_some());
        std::fs::write(dir.join(format!("{hash}.png")), png_with_text("Thumb::MTime", "1")).unwrap();
        assert!(cached(&file).is_none(), "stale thumbnails are skipped");
    }

    #[test]
    fn the_exif_thumbnail_is_found() {
        let mut thumb = Vec::new();
        image::DynamicImage::new_rgb8(8, 6)
            .write_to(&mut Cursor::new(&mut thumb), image::ImageFormat::Jpeg)
            .unwrap();
        // TIFF (little-endian): header, IFD0 with no entries → IFD1 with the
        // thumbnail's offset and length, then the thumbnail.
        let ifd1 = 8 + 2 + 4;
        let data_at = ifd1 + 2 + 2 * 12 + 4;
        let mut tiff = b"II\x2a\x00".to_vec();
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&0u16.to_le_bytes());
        tiff.extend_from_slice(&(ifd1 as u32).to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        for (tag, value) in [(0x0201u16, data_at as u32), (0x0202, thumb.len() as u32)] {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&4u16.to_le_bytes()); // LONG
            tiff.extend_from_slice(&1u32.to_le_bytes());
            tiff.extend_from_slice(&value.to_le_bytes());
        }
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&thumb);

        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xDA, 0, 2]); // the image data would follow

        assert_eq!(exif_in(&jpeg), Some(thumb));
        assert_eq!(exif_in(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]), None);
        assert_eq!(exif_in(b"GIF89a"), None);
    }

    /// Needs ImageMagick: `cargo test -p ab-nui thumbnail -- --ignored`.
    #[test]
    #[ignore]
    fn imagemagick_shrinks_a_huge_jpeg_without_us_decoding_it() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("huge.jpg");
        // 12000×9000 px of noise: ~108 Mpx, hundreds of MB once decoded.
        let made = Command::new("magick")
            .args(["-size", "12000x9000", "xc:", "+noise", "Random", "-quality", "92"])
            .arg(&big)
            .status()
            .unwrap();
        assert!(made.success());
        let start = std::time::Instant::now();
        let p = downscaled(&big, &|| false).expect("a thumbnail");
        eprintln!(
            "{} MiB jpeg -> {}x{} in {:?}",
            std::fs::metadata(&big).unwrap().len() >> 20,
            p.width,
            p.height,
            start.elapsed()
        );
        assert!(p.width.max(p.height) <= MAX_PIXELS);
        assert_eq!(p.width * 3, p.height * 4);
    }
}
