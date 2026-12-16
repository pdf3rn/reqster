//! Helpers to look at binary bodies: a hex dump, which kind of picture
//! the bytes hold, and a file extension to open them with.

/// A size in bytes, KB or MB.
pub fn human_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MB", n as f64 / 1024.0 / 1024.0)
    }
}

/// Bytes shown in the hex view at most; the rest is left out.
pub const HEX_LIMIT: usize = 256 * 1024;

/// Classic hex dump: offset, 16 bytes in two groups of 8, and the
/// printable characters. Returns the text and whether it was cut.
pub fn hex_dump(bytes: &[u8], limit: usize) -> (String, bool) {
    let shown = &bytes[..bytes.len().min(limit)];
    let mut out = String::with_capacity(shown.len() / 16 * 78 + 80);
    for (row, chunk) in shown.chunks(16).enumerate() {
        out.push_str(&format!("{:08x}  ", row * 16));
        for i in 0..16 {
            match chunk.get(i) {
                Some(b) => out.push_str(&format!("{b:02x} ")),
                None => out.push_str("   "),
            }
            if i == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        for &b in chunk {
            out.push(if (0x20..0x7f).contains(&b) { b as char } else { '.' });
        }
        out.push_str("|\n");
    }
    if shown.is_empty() {
        out.push_str("(empty)\n");
    }
    (out, shown.len() < bytes.len())
}

/// Kind of picture in the bytes, read from their first bytes and then
/// from the content type: "png", "jpeg", "gif", "webp", "bmp", "ico",
/// "tiff" or "svg".
pub fn image_kind(content_type: &str, bytes: &[u8]) -> Option<&'static str> {
    let magic: &[(&[u8], &str)] = &[
        (b"\x89PNG\r\n\x1a\n", "png"),
        (b"\xff\xd8\xff", "jpeg"),
        (b"GIF87a", "gif"),
        (b"GIF89a", "gif"),
        (b"BM", "bmp"),
        (b"\x00\x00\x01\x00", "ico"),
        (b"II*\x00", "tiff"),
        (b"MM\x00*", "tiff"),
    ];
    for (m, kind) in magic {
        if bytes.starts_with(m) {
            return Some(kind);
        }
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    let ct = content_type.to_ascii_lowercase();
    let ct = ct.split(';').next().unwrap_or("").trim();
    if ct == "image/svg+xml" {
        return Some("svg");
    }
    None
}

/// File extension for the body, from its content type or, failing
/// that, from the last part of the address. Without a dot.
pub fn extension(content_type: &str, url: &str, bytes: &[u8]) -> String {
    if let Some(kind) = image_kind(content_type, bytes) {
        return if kind == "jpeg" { "jpg".into() } else { kind.into() };
    }
    if bytes.starts_with(b"%PDF") {
        return "pdf".into();
    }
    let ct = content_type.to_ascii_lowercase();
    let ct = ct.split(';').next().unwrap_or("").trim().to_string();
    let known = [
        ("application/pdf", "pdf"),
        ("application/zip", "zip"),
        ("application/gzip", "gz"),
        ("application/x-gzip", "gz"),
        ("application/x-tar", "tar"),
        ("application/x-7z-compressed", "7z"),
        ("application/msword", "doc"),
        ("application/vnd.openxmlformats-officedocument.wordprocessingml.document", "docx"),
        ("application/vnd.ms-excel", "xls"),
        ("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "xlsx"),
        ("application/vnd.openxmlformats-officedocument.presentationml.presentation", "pptx"),
        ("audio/mpeg", "mp3"),
        ("audio/ogg", "ogg"),
        ("audio/wav", "wav"),
        ("video/mp4", "mp4"),
        ("video/webm", "webm"),
        ("font/woff2", "woff2"),
        ("font/woff", "woff"),
        ("font/ttf", "ttf"),
    ];
    if let Some((_, ext)) = known.iter().find(|(m, _)| *m == ct) {
        return (*ext).into();
    }
    let path = url.split(['?', '#']).next().unwrap_or("");
    let last = path.rsplit('/').next().unwrap_or("");
    match last.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric()) => {
            ext.to_ascii_lowercase()
        }
        _ => "bin".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_dump_rows_and_text() {
        let (text, cut) = hex_dump(b"Hello, world!\n\x00\x01\xff", HEX_LIMIT);
        assert!(!cut);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "00000000  48 65 6c 6c 6f 2c 20 77  6f 72 6c 64 21 0a 00 01  |Hello, world!...|");
        assert!(lines[1].starts_with("00000010  ff "));
        assert!(lines[1].ends_with("|.|"));
        assert_eq!(lines[0].find('|'), lines[1].find('|'));
    }

    #[test]
    fn hex_dump_is_cut_at_the_limit() {
        let (text, cut) = hex_dump(&[0u8; 100], 32);
        assert!(cut);
        assert_eq!(text.lines().count(), 2);
    }

    #[test]
    fn image_kind_from_bytes_and_type() {
        assert_eq!(image_kind("", b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(image_kind("application/octet-stream", b"\xff\xd8\xff\xe0"), Some("jpeg"));
        assert_eq!(image_kind("", b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(image_kind("image/svg+xml; charset=utf-8", b"<svg/>"), Some("svg"));
        assert_eq!(image_kind("application/pdf", b"%PDF-1.7"), None);
    }

    #[test]
    fn extension_from_type_bytes_or_address() {
        assert_eq!(extension("application/pdf", "", b""), "pdf");
        assert_eq!(extension("application/octet-stream", "", b"%PDF-1.4"), "pdf");
        assert_eq!(extension("image/jpeg", "", b"\xff\xd8\xff"), "jpg");
        assert_eq!(extension("application/octet-stream", "https://x.io/files/report.XLSX?v=2", b"PK"), "xlsx");
        assert_eq!(extension("", "https://x.io/download", b"\x00"), "bin");
    }
}
