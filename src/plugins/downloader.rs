//! Plugin nativo Descargador offline: exporta audio desde caché con nombre limpio y contenedor real.

use std::io::Read;
use std::path::{Path, PathBuf};

pub fn resolve_download_dir(configured: &str) -> PathBuf {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        if let Some(rest) = trimmed.strip_prefix("~/") {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home).join(rest);
            }
        }
        return PathBuf::from(trimmed);
    }
    #[cfg(target_os = "windows")]
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join("Music").join("Eigen");
    }
    if let Ok(music) = std::env::var("XDG_MUSIC_DIR") {
        if !music.trim().is_empty() {
            return PathBuf::from(music).join("Eigen");
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Music").join("Eigen")
}

pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(['.', ' ']);
    if trimmed.is_empty() {
        "track".into()
    } else {
        trimmed.chars().take(120).collect()
    }
}

pub fn detect_audio_extension(header: &[u8]) -> &'static str {
    if header.len() >= 8 && &header[4..8] == b"ftyp" {
        return "m4a";
    }
    if header.len() >= 4 && header[0..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        return "webm";
    }
    if header.len() >= 4 && &header[0..4] == b"OggS" {
        return "ogg";
    }
    if header.len() >= 3 && &header[0..3] == b"ID3" {
        return "mp3";
    }
    if header.len() >= 2 && header[0] == 0xFF && (header[1] & 0xE0) == 0xE0 {
        return "mp3";
    }
    "m4a"
}

pub fn export_cached_track(
    cached_path: &Path,
    dest_dir: &Path,
    artist: &str,
    title: &str,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("No se pudo crear carpeta: {e}"))?;
    let mut header = [0u8; 16];
    let n = std::fs::File::open(cached_path)
        .and_then(|mut f| f.read(&mut header))
        .map_err(|e| format!("No se pudo leer caché: {e}"))?;
    let ext = detect_audio_extension(&header[..n]);
    let stem_raw = if artist.trim().is_empty() {
        title.to_string()
    } else {
        format!("{artist} - {title}")
    };
    let stem = sanitize_filename(&stem_raw);

    let mut target = dest_dir.join(format!("{stem}.{ext}"));
    let mut counter = 2usize;
    while target.exists() {
        target = dest_dir.join(format!("{stem} ({counter}).{ext}"));
        counter += 1;
    }

    std::fs::copy(cached_path, &target).map_err(|e| format!("Error copiando audio: {e}"))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_filenames() {
        assert_eq!(sanitize_filename("Daft / Punk: *Alive*?"), "Daft Punk Alive");
        assert_eq!(sanitize_filename("   ///   "), "track");
    }

    #[test]
    fn detects_audio_containers() {
        assert_eq!(detect_audio_extension(b"\x00\x00\x00\x18ftypM4A "), "m4a");
        assert_eq!(detect_audio_extension(&[0x1A, 0x45, 0xDF, 0xA3, 0x01]), "webm");
        assert_eq!(detect_audio_extension(b"OggS\x00\x02"), "ogg");
        assert_eq!(detect_audio_extension(b"ID3\x04\x00"), "mp3");
    }

    #[test]
    fn exports_cached_file_without_overwrite() {
        let dir = std::env::temp_dir().join(format!("eigen_dl_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("sample.audio");
        std::fs::write(&src, b"\x00\x00\x00\x18ftypM4A data12345").unwrap();

        let dest = dir.join("out");
        let p1 = export_cached_track(&src, &dest, "Artist", "Title").unwrap();
        let p2 = export_cached_track(&src, &dest, "Artist", "Title").unwrap();
        assert!(p1.ends_with("Artist - Title.m4a"));
        assert!(p2.ends_with("Artist - Title (2).m4a"));
        assert!(p1.exists() && p2.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
