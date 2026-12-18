//! Letras sincronizadas (LRC + eLRC), romanización CJK, caché en disco y orquestador
//! multi-proveedor (LRCLIB, YouTube Music, YouTube Captions, Genius, Megalobiz, NetEase, Lyrics.ovh).

pub mod providers;
pub mod romanize;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::player::stream;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WordToken {
    pub time_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LrcLine {
    pub time_secs: f64,
    pub text: String,
    #[serde(default)]
    pub words: Vec<WordToken>,
    #[serde(default)]
    pub romanized: Option<String>,
}

impl LrcLine {
    pub fn simple(time_secs: f64, text: impl Into<String>) -> Self {
        let text = text.into();
        let romanized = romanize::romanize_if_cjk(&text);
        Self {
            time_secs,
            text,
            words: Vec::new(),
            romanized,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncedLyrics {
    pub lines: Vec<LrcLine>,
    pub plain: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricsCandidate {
    pub provider: String,
    pub title: String,
    pub artist: String,
    pub synced: Vec<LrcLine>,
    pub plain: Option<String>,
}

impl LyricsCandidate {
    pub fn label(&self) -> String {
        let sync_tag = if self.synced.is_empty() {
            "texto"
        } else {
            "sinc."
        };
        format!("{} ({sync_tag})", self.provider)
    }

    pub fn to_synced(&self) -> SyncedLyrics {
        SyncedLyrics {
            lines: self.synced.clone(),
            plain: self.plain.clone(),
            source: self.provider.clone(),
        }
    }
}

/// Limpia etiquetas típicas de YouTube Music / covers (`(Cover Español)`, `[Official Video]`, etc.).
pub fn normalize_query(title: &str, artist: &str) -> (String, String) {
    let clean_title = strip_noise_tags(title);
    let clean_artist = strip_noise_tags(artist)
        .split(['•', '·', ','])
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    (clean_title, clean_artist)
}

fn strip_noise_tags(input: &str) -> String {
    let mut s = input
        .replace(['☆', '★', '♪', '♫', '「', '」'], " ")
        .trim()
        .to_string();
    for (open, close) in [('(', ')'), ('[', ']'), ('【', '】')] {
        let mut out = String::with_capacity(s.len());
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == open {
                let mut inner = String::new();
                let mut closed = false;
                for ic in chars.by_ref() {
                    if ic == close {
                        closed = true;
                        break;
                    }
                    inner.push(ic);
                }
                let lower = inner.to_lowercase();
                let is_noise = [
                    "official", "video", "audio", "lyric", "lyrics", "cover", "feat", "ft.",
                    "mv", "m/v", "hd", "4k", "remaster", "version", "español", "sub", "karaoke",
                    "visualizer", "live",
                ]
                .iter()
                .any(|kw| lower.contains(kw));
                if !is_noise && closed {
                    out.push(open);
                    out.push_str(&inner);
                    out.push(close);
                }
            } else {
                out.push(c);
            }
        }
        s = out;
    }
    if let Some(idx) = s.to_lowercase().find(" feat.") {
        s.truncate(idx);
    }
    if let Some(idx) = s.to_lowercase().find(" ft.") {
        s.truncate(idx);
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parsea texto en formato LRC (`[mm:ss.xx]texto`) y eLRC palabra-por-palabra (`<mm:ss.xx>palabra`).
pub fn parse_lrc(raw: &str) -> Vec<LrcLine> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut rest = line.trim();
        let mut timestamps = Vec::new();
        while rest.starts_with('[') {
            let Some(close) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..close];
            if let Some(ts) = parse_lrc_timestamp(tag) {
                timestamps.push(ts);
                rest = rest[close + 1..].trim_start();
            } else {
                break;
            }
        }
        if timestamps.is_empty() {
            continue;
        }
        let (text, words) = parse_elrc_words(rest);
        let romanized = romanize::romanize_if_cjk(&text);
        for time_secs in timestamps {
            out.push(LrcLine {
                time_secs,
                text: text.clone(),
                words: words.clone(),
                romanized: romanized.clone(),
            });
        }
    }
    out.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
    out
}

fn parse_elrc_words(input: &str) -> (String, Vec<WordToken>) {
    if !input.contains('<') || !input.contains('>') {
        return (input.trim().to_string(), Vec::new());
    }
    let mut words = Vec::new();
    let mut plain = String::new();
    let mut rest = input;
    let mut cur_ts: Option<f64> = None;

    while let Some(lt) = rest.find('<') {
        let before = &rest[..lt];
        if !before.is_empty() {
            plain.push_str(before);
            if let Some(ts) = cur_ts {
                let t = before.trim();
                if !t.is_empty() {
                    words.push(WordToken {
                        time_secs: ts,
                        text: t.to_string(),
                    });
                }
            }
        }
        let after_lt = &rest[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            plain.push_str(&rest[lt..]);
            rest = "";
            break;
        };
        let tag = &after_lt[..gt];
        if let Some(ts) = parse_lrc_timestamp(tag) {
            cur_ts = Some(ts);
        } else {
            plain.push('<');
            plain.push_str(tag);
            plain.push('>');
        }
        rest = &after_lt[gt + 1..];
    }
    if !rest.is_empty() {
        plain.push_str(rest);
        if let Some(ts) = cur_ts {
            let t = rest.trim();
            if !t.is_empty() {
                words.push(WordToken {
                    time_secs: ts,
                    text: t.to_string(),
                });
            }
        }
    }
    (plain.split_whitespace().collect::<Vec<_>>().join(" "), words)
}

pub fn attach_romanization(lines: &mut [LrcLine]) {
    for l in lines {
        if l.romanized.is_none() {
            l.romanized = romanize::romanize_if_cjk(&l.text);
        }
    }
}

fn parse_lrc_timestamp(tag: &str) -> Option<f64> {
    let (mins_s, secs_s) = tag.split_once(':')?;
    let mins: f64 = mins_s.trim().parse().ok()?;
    let secs: f64 = secs_s.trim().parse().ok()?;
    if mins < 0.0 || secs < 0.0 {
        return None;
    }
    Some(mins * 60.0 + secs)
}

/// Devuelve el índice de la línea activa para la posición actual de reproducción.
pub fn active_line_index(lines: &[LrcLine], pos_secs: f64) -> Option<usize> {
    if lines.is_empty() || pos_secs < lines[0].time_secs {
        return None;
    }
    let idx = lines.partition_point(|l| l.time_secs <= pos_secs + 0.05);
    idx.checked_sub(1)
}

pub fn lyrics_cache_dir() -> PathBuf {
    stream::cache_dir().join("lyrics")
}

pub fn load_cached_candidates(video_id: &str) -> Option<Vec<LyricsCandidate>> {
    if !stream::valid_video_id(video_id) {
        return None;
    }
    load_cached_candidates_from(&lyrics_cache_dir().join(format!("{video_id}.json")))
}

pub fn save_cached_candidates(video_id: &str, candidates: &[LyricsCandidate]) {
    if !stream::valid_video_id(video_id) || candidates.is_empty() {
        return;
    }
    let _ = save_cached_candidates_to(&lyrics_cache_dir().join(format!("{video_id}.json")), candidates);
}

pub fn load_cached_candidates_from(path: &Path) -> Option<Vec<LyricsCandidate>> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_cached_candidates_to(path: &Path, candidates: &[LyricsCandidate]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string(candidates)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(path, json)
}

/// Consulta únicamente LRCLIB (compatibilidad con llamadas directas existentes).
pub async fn fetch_synced_lyrics(
    title: &str,
    artist: &str,
    duration_secs: Option<u64>,
) -> Result<Option<SyncedLyrics>, String> {
    let (ct, ca) = normalize_query(title, artist);
    let cands = providers::fetch_lrclib(title, artist, &ct, &ca, duration_secs).await;
    Ok(cands.into_iter().next().map(|c| c.to_synced()))
}

/// Orquesta todos los proveedores en paralelo, priorizando letras sincronizadas y caché en disco.
pub async fn fetch_all_candidates(
    video_id: &str,
    title: &str,
    artist: &str,
    duration_secs: Option<u64>,
    ytm_candidate: Option<LyricsCandidate>,
    caption_tracks: &[(String, String, String)],
    force_refresh: bool,
) -> Vec<LyricsCandidate> {
    if !force_refresh {
        if let Some(cached) = load_cached_candidates(video_id) {
            if !cached.is_empty() {
                return cached;
            }
        }
    }

    let (ct, ca) = normalize_query(title, artist);
    let (lrclib, captions, genius, megalobiz, netease, ovh) = tokio::join!(
        providers::fetch_lrclib(title, artist, &ct, &ca, duration_secs),
        providers::fetch_caption_lyrics(caption_tracks, title, artist),
        providers::fetch_genius(&ct, &ca),
        providers::fetch_megalobiz(&ct, &ca),
        providers::fetch_netease(&ct, &ca),
        providers::fetch_lyrics_ovh(&ct, &ca),
    );

    let mut all = Vec::new();
    all.extend(lrclib);
    if let Some(ytm) = ytm_candidate {
        all.push(ytm);
    }
    all.extend(captions);
    all.extend(netease);
    all.extend(megalobiz);
    all.extend(genius);
    all.extend(ovh);

    // Ordenar sincronizadas primero y deduplicar por proveedor+título+líneas
    all.sort_by_key(|c| if c.synced.is_empty() { 1 } else { 0 });
    let mut deduped: Vec<LyricsCandidate> = Vec::new();
    for cand in all {
        let dup = deduped.iter().any(|x| {
            x.provider == cand.provider
                && x.title.eq_ignore_ascii_case(&cand.title)
                && x.synced.len() == cand.synced.len()
        });
        if !dup {
            deduped.push(cand);
        }
    }

    save_cached_candidates(video_id, &deduped);
    deduped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_and_finds_active_line() {
        let raw = "[00:10.50]Primera\n[00:25.00][01:02.25]Estribillo\n[00:40.00]Verso";
        let lines = parse_lrc(raw);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].text, "Primera");
        assert_eq!(lines[1].text, "Estribillo");
        assert_eq!(lines[2].text, "Verso");
        assert_eq!(lines[3].text, "Estribillo");

        assert_eq!(active_line_index(&lines, 5.0), None);
        assert_eq!(active_line_index(&lines, 10.6), Some(0));
        assert_eq!(active_line_index(&lines, 26.0), Some(1));
        assert_eq!(active_line_index(&lines, 63.0), Some(3));
    }

    #[test]
    fn parses_elrc_word_timestamps() {
        let raw = "[00:05.00]<00:05.00>Hola <00:05.50>mundo <00:06.10>cruel";
        let lines = parse_lrc(raw);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hola mundo cruel");
        assert_eq!(lines[0].words.len(), 3);
        assert_eq!(lines[0].words[1].text, "mundo");
    }

    #[test]
    fn normalizes_cover_and_video_titles() {
        let (t, a) = normalize_query(
            "Idol (Cover Español) [Official Music Video] ☆",
            "LordM • 2024",
        );
        assert_eq!(t, "Idol");
        assert_eq!(a, "LordM");
    }

    #[test]
    fn parses_youtube_json3_captions() {
        let raw = r#"{
            "events": [
                { "tStartMs": 1200, "segs": [{ "utf8": "Hello " }, { "utf8": "world", "tOffsetMs": 300 }] },
                { "tStartMs": 4000, "segs": [{ "utf8": "\n" }] }
            ]
        }"#;
        let lines = providers::parse_youtube_json3_captions(raw);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hello world");
        assert_eq!(lines[0].words.len(), 2);
    }

    #[test]
    fn caches_lyrics_candidates_on_disk() {
        let dir = std::env::temp_dir().join(format!("eigen_lyr_test_{}", std::process::id()));
        let path = dir.join("abc123def45.json");
        let data = vec![LyricsCandidate {
            provider: "LRCLIB".into(),
            title: "Song".into(),
            artist: "Art".into(),
            synced: vec![LrcLine::simple(1.0, "Line 1")],
            plain: None,
        }];
        save_cached_candidates_to(&path, &data).expect("save");
        let loaded = load_cached_candidates_from(&path).expect("load");
        assert_eq!(loaded, data);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
