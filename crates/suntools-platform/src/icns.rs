use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder as _, ImageFormat, ImageReader};
use std::io::{BufWriter, Cursor};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const ICNS_MAGIC: &[u8; 4] = b"icns";
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const ICON_SIZE_PX: u32 = 64;
const MAX_ICNS_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DECODED_DIM: u32 = 4096;

static ICNS_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Normalizes a `CFBundleIconFile` value from `Info.plist` into a safe relative `.icns` filename.
pub(crate) fn normalize_icns_filename(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.contains(':')
    {
        return None;
    }
    if trimmed
        .split(['/', '\\'])
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return None;
    }
    if trimmed.len() >= 5 && trimmed[trimmed.len() - 5..].eq_ignore_ascii_case(".icns") {
        Some(trimmed.to_owned())
    } else {
        Some(format!("{trimmed}.icns"))
    }
}

fn png_block_nominal_dim(tag: &[u8; 4]) -> Option<u32> {
    match tag {
        b"ic11" => Some(32),
        b"ic12" => Some(64),
        b"ic07" => Some(128),
        b"ic08" | b"ic13" => Some(256),
        b"ic09" | b"ic14" => Some(512),
        b"ic10" => Some(1024),
        _ => None,
    }
}

fn png_ihdr_min_dim(png: &[u8]) -> Option<u32> {
    if png.len() < 24 || &png[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    (w > 0 && h > 0).then(|| w.min(h))
}

/// Parses a big-endian `.icns` container and returns the best embedded PNG block:
/// prefers the smallest block `>= 64px`, otherwise the largest available block `< 64px`.
pub(crate) fn select_best_icns_png(data: &[u8]) -> Option<&[u8]> {
    if data.len() < 8 || &data[0..4] != ICNS_MAGIC {
        return None;
    }
    let declared_len = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
    if declared_len < 8 {
        return None;
    }
    let limit = declared_len.min(data.len());
    let mut offset = 8usize;
    let mut best: Option<(u32, &[u8])> = None;

    while offset.saturating_add(8) <= limit {
        let tag: [u8; 4] = data[offset..offset + 4].try_into().ok()?;
        let entry_len = u32::from_be_bytes([
            data[offset + 4],
            data[offset + 5],
            data[offset + 6],
            data[offset + 7],
        ]) as usize;
        if entry_len < 8 {
            break;
        }
        let Some(end) = offset.checked_add(entry_len) else {
            break;
        };
        if end > limit {
            break;
        }
        let payload = &data[offset + 8..end];
        offset = end;

        let Some(nominal_dim) = png_block_nominal_dim(&tag) else {
            continue;
        };
        if !payload.starts_with(PNG_MAGIC) {
            continue;
        }
        let dim = png_ihdr_min_dim(payload).unwrap_or(nominal_dim);
        if dim == 0 {
            continue;
        }
        let replace = match best {
            None => true,
            Some((cur, _)) => {
                (cur < ICON_SIZE_PX && dim > cur)
                    || (cur >= ICON_SIZE_PX && dim >= ICON_SIZE_PX && dim < cur)
            }
        };
        if replace {
            best = Some((dim, payload));
        }
    }

    best.map(|(_, bytes)| bytes)
}

/// Decodes the best embedded PNG block from raw `.icns` bytes, resizes it to 64×64 RGBA8,
/// and atomically writes the resulting PNG to `dest`.
pub(crate) fn extract_icns_bytes_to_png(
    icns_bytes: &[u8],
    icons_dir: &Path,
    dest: &Path,
) -> Option<PathBuf> {
    let png_bytes = select_best_icns_png(icns_bytes)?;
    let (w, h) = ImageReader::with_format(Cursor::new(png_bytes), ImageFormat::Png)
        .into_dimensions()
        .ok()?;
    if w == 0 || h == 0 || w > MAX_DECODED_DIM || h > MAX_DECODED_DIM {
        return None;
    }
    let mut rgba = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)
        .ok()?
        .to_rgba8();
    if rgba.width() != ICON_SIZE_PX || rgba.height() != ICON_SIZE_PX {
        rgba = image::imageops::resize(
            &rgba,
            ICON_SIZE_PX,
            ICON_SIZE_PX,
            image::imageops::FilterType::Triangle,
        );
    }

    let seq = ICNS_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let stem = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("icns-icon");
    let tmp = icons_dir.join(format!("{stem}.{}.{seq}.tmp", std::process::id()));
    let write_ok = std::fs::File::create(&tmp).ok().is_some_and(|file| {
        let writer = BufWriter::new(file);
        let encoder = PngEncoder::new_with_quality(writer, CompressionType::Fast, FilterType::Sub);
        encoder
            .write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                ColorType::Rgba8.into(),
            )
            .is_ok()
    });
    if !write_ok {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    if std::fs::rename(&tmp, dest).is_err() {
        let _ = std::fs::remove_file(&tmp);
        if !dest.exists() {
            return None;
        }
    }
    Some(dest.to_path_buf())
}

/// Reads an `.icns` file from disk and extracts a cached 64×64 PNG to `dest`.
pub(crate) fn extract_icns_file_to_png(
    icns_path: &Path,
    icons_dir: &Path,
    dest: &Path,
) -> Option<PathBuf> {
    let meta = std::fs::metadata(icns_path).ok()?;
    if !meta.is_file() || meta.len() > MAX_ICNS_BYTES {
        return None;
    }
    let bytes = std::fs::read(icns_path).ok()?;
    extract_icns_bytes_to_png(&bytes, icons_dir, dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn make_solid_png(dim: u32, color: [u8; 4]) -> Vec<u8> {
        let img = RgbaImage::from_pixel(dim, dim, Rgba(color));
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, ImageFormat::Png).unwrap();
        buf.into_inner()
    }

    fn build_icns(entries: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (tag, payload) in entries {
            let len = (8 + payload.len()) as u32;
            body.extend_from_slice(*tag);
            body.extend_from_slice(&len.to_be_bytes());
            body.extend_from_slice(payload);
        }
        let total = (8 + body.len()) as u32;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(ICNS_MAGIC);
        out.extend_from_slice(&total.to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn normalize_icns_filename_appends_suffix_and_blocks_traversal() {
        assert_eq!(
            normalize_icns_filename("AppIcon"),
            Some("AppIcon.icns".to_string())
        );
        assert_eq!(
            normalize_icns_filename("AppIcon.ICNS"),
            Some("AppIcon.ICNS".to_string())
        );
        assert_eq!(normalize_icns_filename(""), None);
        assert_eq!(normalize_icns_filename("../escape"), None);
        assert_eq!(normalize_icns_filename("/etc/passwd"), None);
        assert_eq!(normalize_icns_filename("bad\0name"), None);
    }

    #[test]
    fn select_best_icns_png_prefers_smallest_ge_64_else_largest_lt_64() {
        let png32 = make_solid_png(32, [10, 0, 0, 255]);
        let png128 = make_solid_png(128, [0, 200, 0, 255]);
        let png256 = make_solid_png(256, [0, 0, 250, 255]);
        let jp2_stub = b"\x00\x00\x00\x0cjP  fake-jp2";

        // 64px block is JPEG2000 (skipped), so smallest PNG >= 64px is 128px (ic07).
        let icns = build_icns(&[
            (b"ic11", &png32),
            (b"ic12", jp2_stub),
            (b"ic08", &png256),
            (b"ic07", &png128),
        ]);
        assert_eq!(select_best_icns_png(&icns), Some(png128.as_slice()));

        // Only < 64px available: picks the largest (32px over 16px).
        let png16 = make_solid_png(16, [5, 5, 5, 255]);
        let small_icns = build_icns(&[(b"ic11", &png16), (b"ic12", &png32)]);
        assert_eq!(select_best_icns_png(&small_icns), Some(png32.as_slice()));

        // Malformed headers/truncated blocks fail safely without panicking.
        assert!(select_best_icns_png(b"not-icns").is_none());
        assert!(select_best_icns_png(b"icns\x00\x00\x00\x04").is_none());
        let bad_entry = b"icns\x00\x00\x00\x14ic07\x00\x00\x00\x02abcd";
        assert!(select_best_icns_png(bad_entry).is_none());
    }

    #[test]
    fn extract_icns_file_to_png_writes_resized_64x64_png() {
        let dir = tempfile::tempdir().unwrap();
        let png128 = make_solid_png(128, [12, 180, 90, 255]);
        let icns = build_icns(&[(b"ic07", &png128)]);
        let icns_path = dir.path().join("AppIcon.icns");
        std::fs::write(&icns_path, &icns).unwrap();

        let dest = dir.path().join("cached.png");
        let saved = extract_icns_file_to_png(&icns_path, dir.path(), &dest).unwrap();
        assert_eq!(saved, dest);
        let decoded = image::open(&dest).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (64, 64));
        assert_eq!(decoded.get_pixel(32, 32).0, [12, 180, 90, 255]);
    }
}
