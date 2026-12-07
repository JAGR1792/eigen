//! Búsqueda y audio de YouTube Music.
//!
//! La búsqueda usa el cliente web de YouTube Music. El archivo sale del cliente
//! Android, en el formato progresivo (audio y video en el mismo mp4): las pistas
//! solo-audio se cortan al primer megabyte. La descarga va por rangos porque una
//! petición abierta responde 403.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

const ANDROID_UA: &str = "com.google.android.youtube/21.26.364 (Linux; U; Android 11) gzip";
const SEARCH_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_label: String,
    pub length: Duration,
    pub thumbnail: String,
}

pub async fn search(query: String) -> Result<Vec<Track>, String> {
    let body = json!({
        "context": {
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": "1.20241127.01.00",
                "hl": "es",
                "gl": "US"
            }
        },
        "query": query,
        "params": "EgWKAQIIAWoKEAkQBRAKEAMQBA=="
    });

    let response = client()?
        .post("https://music.youtube.com/youtubei/v1/search?prettyPrint=false")
        .header("user-agent", SEARCH_UA)
        .header("origin", "https://music.youtube.com")
        .header("referer", "https://music.youtube.com/")
        .json(&body)
        .send()
        .await
        .map_err(|error| format!("no se pudo buscar: {error}"))?;

    let status = response.status();
    let payload: Value = response
        .json()
        .await
        .map_err(|error| format!("respuesta de búsqueda ilegible: {error}"))?;
    if !status.is_success() {
        return Err(format!("YouTube respondió {status} al buscar"));
    }

    let mut items = Vec::new();
    collect_songs(&payload, &mut items);

    let mut tracks = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let Some(id) = video_id(&item) else { continue };
        if !valid_id(&id) || !seen.insert(id.clone()) {
            continue;
        }
        let title = column_text(&item, 0);
        if title.is_empty() {
            continue;
        }
        let (artist, album, duration_label) = split_meta(&column_text(&item, 1));
        tracks.push(Track {
            id,
            title,
            artist,
            album,
            length: parse_clock(&duration_label),
            duration_label,
            thumbnail: thumbnail_url(&item),
        });
        if tracks.len() == 25 {
            break;
        }
    }
    Ok(tracks)
}

/// Resuelve la URL de audio y la deja en la caché local.
pub async fn prepare(id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err("id de video inválido".into());
    }
    let path = cache_path(id);
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 10_000 {
            return Ok(path);
        }
    }
    let url = audio_url(id).await?;
    download(&url, &path).await?;
    Ok(path)
}

pub async fn thumbnail(url: String) -> Option<Vec<u8>> {
    if !url.starts_with("https://") {
        return None;
    }
    let response = client().ok()?.get(&url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    if bytes.len() > 2_000_000 {
        return None;
    }
    Some(bytes.to_vec())
}

async fn audio_url(id: &str) -> Result<String, String> {
    let body = json!({
        "context": {
            "client": {
                "clientName": "ANDROID",
                "clientVersion": "21.26.364",
                "androidSdkVersion": 30,
                "userAgent": ANDROID_UA,
                "osName": "Android",
                "osVersion": "11",
                "hl": "es",
                "gl": "US"
            }
        },
        "videoId": id,
        "contentCheckOk": true,
        "racyCheckOk": true
    });

    let response = client()?
        .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .header("user-agent", ANDROID_UA)
        .header("x-youtube-client-name", "3")
        .header("x-youtube-client-version", "21.26.364")
        .json(&body)
        .send()
        .await
        .map_err(|error| format!("no se pudo pedir el audio: {error}"))?;

    let payload: Value = response
        .json()
        .await
        .map_err(|error| format!("respuesta de audio ilegible: {error}"))?;

    let status = payload
        .pointer("/playabilityStatus/status")
        .and_then(Value::as_str)
        .unwrap_or("ERROR");
    if status != "OK" {
        let reason = payload
            .pointer("/playabilityStatus/reason")
            .and_then(Value::as_str)
            .unwrap_or("sin detalle");
        return Err(format!("YouTube no deja reproducir esto ({reason})"));
    }

    let formats = payload
        .pointer("/streamingData/formats")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let format =
        pick_stream(&formats).ok_or("YouTube no dio un archivo que se pueda reproducir entero")?;
    format
        .get("url")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "el formato de audio no trae URL".into())
}

fn pick_stream(formats: &[Value]) -> Option<&Value> {
    let playable = |format: &&Value| format.get("url").and_then(Value::as_str).is_some();
    formats
        .iter()
        .find(|format| format.get("itag").and_then(Value::as_u64) == Some(18) && playable(format))
        .or_else(|| formats.iter().find(playable))
}

async fn download(url: &str, dest: &Path) -> Result<(), String> {
    let http = client()?;
    let total = content_length(&http, url).await?;
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| format!("no se pudo crear la caché: {error}"))?;
    }
    let partial = dest.with_extension("mp4.partial");
    let mut file = tokio::fs::File::create(&partial)
        .await
        .map_err(|error| format!("no se pudo crear el archivo: {error}"))?;

    let mut start = 0u64;
    const CHUNK: u64 = 1024 * 1024;
    while start < total {
        let end = (start + CHUNK - 1).min(total - 1);
        let response = http
            .get(url)
            .header("user-agent", ANDROID_UA)
            .header("range", format!("bytes={start}-{end}"))
            .send()
            .await
            .map_err(|error| format!("falló la descarga: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(format!("el audio respondió {status}"));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| format!("falló la descarga: {error}"))?;
        if bytes.is_empty() {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err("la descarga se cortó".into());
        }
        tokio::io::AsyncWriteExt::write_all(&mut file, &bytes)
            .await
            .map_err(|error| format!("no se pudo escribir el audio: {error}"))?;
        start += bytes.len() as u64;
    }
    tokio::io::AsyncWriteExt::flush(&mut file)
        .await
        .map_err(|error| format!("no se pudo cerrar el audio: {error}"))?;
    drop(file);
    tokio::fs::rename(&partial, dest)
        .await
        .map_err(|error| format!("no se pudo guardar el audio: {error}"))?;
    Ok(())
}

async fn content_length(http: &reqwest::Client, url: &str) -> Result<u64, String> {
    for range in ["bytes=0-0", "bytes=0-1023"] {
        let response = http
            .get(url)
            .header("user-agent", ANDROID_UA)
            .header("range", range)
            .send()
            .await
            .map_err(|error| format!("no se pudo medir el audio: {error}"))?;
        if let Some(total) = response
            .headers()
            .get("content-range")
            .and_then(|value| value.to_str().ok())
            .and_then(total_from_content_range)
        {
            return Ok(total);
        }
    }
    Err("YouTube no dijo cuánto pesa el audio".into())
}

fn total_from_content_range(value: &str) -> Option<u64> {
    let total = value.rsplit('/').next()?;
    if total == "*" {
        return None;
    }
    total.parse().ok()
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .build()
        .map_err(|error| format!("no se pudo crear el cliente http: {error}"))
}

fn cache_path(id: &str) -> PathBuf {
    cache_dir().join(format!("{id}.mp4"))
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("eigen")
}

fn valid_id(id: &str) -> bool {
    id.len() == 11
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn collect_songs(value: &Value, out: &mut Vec<Value>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_songs(item, out);
            }
        }
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                out.push(item.clone());
            } else {
                for child in map.values() {
                    collect_songs(child, out);
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn video_id(item: &Value) -> Option<String> {
    item.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| find_string_key(item, "videoId"))
}

fn find_string_key(value: &Value, key: &str) -> Option<String> {
    match value {
        Value::Object(map) => {
            if let Some(found) = map.get(key).and_then(Value::as_str) {
                return Some(found.to_string());
            }
            map.values().find_map(|child| find_string_key(child, key))
        }
        Value::Array(items) => items.iter().find_map(|child| find_string_key(child, key)),
        _ => None,
    }
}

fn column_text(item: &Value, index: usize) -> String {
    item.get("flexColumns")
        .and_then(Value::as_array)
        .and_then(|columns| columns.get(index))
        .and_then(|column| column.pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs"))
        .and_then(Value::as_array)
        .map(|runs| {
            runs.iter()
                .filter_map(|run| run.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default()
}

fn thumbnail_url(item: &Value) -> String {
    let Some(thumbs) = item
        .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
        .and_then(Value::as_array)
    else {
        return String::new();
    };
    let best = thumbs.iter().min_by_key(|thumb| {
        let width = thumb.get("width").and_then(Value::as_u64).unwrap_or(10_000);
        (width as i64 - 240).unsigned_abs()
    });
    best.and_then(|thumb| thumb.get("url").and_then(Value::as_str))
        .map(normalize_url)
        .unwrap_or_default()
}

fn normalize_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

fn split_meta(meta: &str) -> (String, String, String) {
    let parts: Vec<&str> = meta
        .split(" • ")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let duration = parts
        .last()
        .copied()
        .filter(|part| is_clock(part))
        .unwrap_or("");
    let info: Vec<&str> = if duration.is_empty() {
        parts
    } else {
        parts[..parts.len() - 1].to_vec()
    };
    let artist = info.first().copied().unwrap_or("").to_string();
    let album = info.get(1).copied().unwrap_or("").to_string();
    (artist, album, duration.to_string())
}

fn is_clock(value: &str) -> bool {
    let mut colon = false;
    !value.is_empty()
        && value.chars().all(|c| {
            if c == ':' {
                colon = true;
                true
            } else {
                c.is_ascii_digit()
            }
        })
        && colon
}

fn parse_clock(value: &str) -> Duration {
    let parts: Vec<u64> = value
        .split(':')
        .filter_map(|part| part.parse().ok())
        .collect();
    let seconds = match parts.as_slice() {
        [minutes, secs] => minutes * 60 + secs,
        [hours, minutes, secs] => hours * 3600 + minutes * 60 + secs,
        _ => 0,
    };
    Duration::from_secs(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_artist_album_and_duration() {
        let (artist, album, duration) = split_meta("Daft Punk • Random Access Memories • 5:38");
        assert_eq!(artist, "Daft Punk");
        assert_eq!(album, "Random Access Memories");
        assert_eq!(duration, "5:38");
        assert_eq!(parse_clock(&duration), Duration::from_secs(338));
    }

    #[test]
    fn reads_content_range_total() {
        assert_eq!(
            total_from_content_range("bytes 0-0/2061125"),
            Some(2_061_125)
        );
    }
}
