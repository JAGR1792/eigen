//! Proveedores externos e internos de letras (LRCLIB, YouTube Captions JSON3,
//! Genius, Megalobiz, NetEase y Lyrics.ovh).

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::lyrics::{attach_romanization, parse_lrc, LrcLine, LyricsCandidate, WordToken};

fn build_http(timeout_secs: u64) -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
        .ok()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibRecord {
    track_name: Option<String>,
    artist_name: Option<String>,
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
}

pub async fn fetch_lrclib(
    title: &str,
    artist: &str,
    clean_title: &str,
    clean_artist: &str,
    duration_secs: Option<u64>,
) -> Vec<LyricsCandidate> {
    let Some(http) = build_http(6) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    for (t, a) in [(title, artist), (clean_title, clean_artist)] {
        if t.trim().is_empty() {
            continue;
        }
        let mut params = vec![
            ("track_name", t.to_string()),
            ("artist_name", a.to_string()),
        ];
        if let Some(d) = duration_secs.filter(|&d| d > 0) {
            params.push(("duration", d.to_string()));
        }
        if let Ok(resp) = http.get("https://lrclib.net/api/get").query(&params).send().await {
            if resp.status().is_success() {
                if let Ok(rec) = resp.json::<LrcLibRecord>().await {
                    if let Some(cand) = lrclib_to_candidate(rec, t, a) {
                        out.push(cand);
                    }
                }
            }
        }
        if !out.is_empty() {
            break;
        }
    }

    let search_q = if clean_artist.is_empty() {
        clean_title.to_string()
    } else {
        format!("{clean_artist} {clean_title}")
    };
    if !search_q.trim().is_empty() {
        if let Ok(resp) = http
            .get("https://lrclib.net/api/search")
            .query(&[("q", search_q)])
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(list) = resp.json::<Vec<LrcLibRecord>>().await {
                    for rec in list.into_iter().take(5) {
                        if let Some(cand) = lrclib_to_candidate(rec, clean_title, clean_artist) {
                            out.push(cand);
                        }
                    }
                }
            }
        }
    }
    out
}

fn lrclib_to_candidate(
    rec: LrcLibRecord,
    fallback_title: &str,
    fallback_artist: &str,
) -> Option<LyricsCandidate> {
    let synced = rec
        .synced_lyrics
        .as_deref()
        .map(parse_lrc)
        .unwrap_or_default();
    let plain = rec
        .plain_lyrics
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if synced.is_empty() && plain.is_none() {
        return None;
    }
    Some(LyricsCandidate {
        provider: "LRCLIB".into(),
        title: rec.track_name.unwrap_or_else(|| fallback_title.into()),
        artist: rec.artist_name.unwrap_or_else(|| fallback_artist.into()),
        synced,
        plain,
    })
}

/// Descarga subtítulos de YouTube (`timedtext` `fmt=json3`) como letras sincronizadas.
pub async fn fetch_caption_lyrics(
    tracks: &[(String, String, String)],
    title: &str,
    artist: &str,
) -> Vec<LyricsCandidate> {
    let Some(http) = build_http(5) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (base_url, lang, name) in tracks.iter().take(3) {
        if base_url.is_empty() {
            continue;
        }
        let url = if base_url.contains("fmt=") {
            base_url.clone()
        } else if base_url.contains('?') {
            format!("{base_url}&fmt=json3")
        } else {
            format!("{base_url}?fmt=json3")
        };
        let Ok(resp) = http.get(&url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(body) = resp.text().await else {
            continue;
        };
        let lines = parse_youtube_json3_captions(&body);
        if !lines.is_empty() {
            let label = if name.is_empty() {
                lang.clone()
            } else {
                name.clone()
            };
            out.push(LyricsCandidate {
                provider: format!("YouTube Captions ({label})"),
                title: title.into(),
                artist: artist.into(),
                synced: lines,
                plain: None,
            });
        }
    }
    out
}

pub fn parse_youtube_json3_captions(raw: &str) -> Vec<LrcLine> {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(events) = val.get("events").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for ev in events {
        let start_ms = ev.get("tStartMs").and_then(Value::as_f64).unwrap_or(0.0);
        let Some(segs) = ev.get("segs").and_then(Value::as_array) else {
            continue;
        };
        let mut text = String::new();
        let mut words = Vec::new();
        for seg in segs {
            let piece = seg.get("utf8").and_then(Value::as_str).unwrap_or("");
            if piece == "\n" || piece.is_empty() {
                continue;
            }
            let offset_ms = seg.get("tOffsetMs").and_then(Value::as_f64).unwrap_or(0.0);
            let w_text = piece.replace('\n', " ");
            if !w_text.trim().is_empty() {
                words.push(WordToken {
                    time_secs: (start_ms + offset_ms) / 1000.0,
                    text: w_text.trim().to_string(),
                });
            }
            text.push_str(&w_text);
        }
        let cleaned = text.trim().to_string();
        if !cleaned.is_empty() {
            let mut line = LrcLine::simple(start_ms / 1000.0, cleaned);
            line.words = words;
            lines.push(line);
        }
    }
    lines.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
    attach_romanization(&mut lines);
    lines
}

pub async fn fetch_genius(clean_title: &str, clean_artist: &str) -> Vec<LyricsCandidate> {
    let Some(http) = build_http(6) else {
        return Vec::new();
    };
    let q = if clean_artist.is_empty() {
        clean_title.to_string()
    } else {
        format!("{clean_artist} {clean_title}")
    };
    if q.trim().is_empty() {
        return Vec::new();
    }
    let Ok(resp) = http
        .get("https://genius.com/api/search/multi")
        .query(&[("q", q)])
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(val) = resp.json::<Value>().await else {
        return Vec::new();
    };
    let mut hit_info: Option<(String, String, String)> = None;
    if let Some(sections) = val.pointer("/response/sections").and_then(Value::as_array) {
        for sec in sections {
            if sec.get("type").and_then(Value::as_str) == Some("song") {
                if let Some(res) = sec
                    .pointer("/hits/0/result")
                    .filter(|v| v.is_object())
                {
                    let url = res.get("url").and_then(Value::as_str).unwrap_or("").to_string();
                    let title = res.get("title").and_then(Value::as_str).unwrap_or(clean_title).to_string();
                    let artist = res.get("artist_names").and_then(Value::as_str).unwrap_or(clean_artist).to_string();
                    if !url.is_empty() {
                        hit_info = Some((url, title, artist));
                        break;
                    }
                }
            }
        }
    }
    let Some((url, title, artist)) = hit_info else {
        return Vec::new();
    };
    let Ok(page) = http.get(&url).send().await else {
        return Vec::new();
    };
    if !page.status().is_success() {
        return Vec::new();
    }
    let Ok(html) = page.text().await else {
        return Vec::new();
    };
    let Some(plain) = extract_genius_lyrics(&html) else {
        return Vec::new();
    };
    vec![LyricsCandidate {
        provider: "Genius".into(),
        title,
        artist,
        synced: Vec::new(),
        plain: Some(plain),
    }]
}

fn extract_genius_lyrics(html: &str) -> Option<String> {
    let mut chunks = Vec::new();
    let marker = "data-lyrics-container=\"true\"";
    let mut start = 0usize;
    while let Some(rel) = html[start..].find(marker) {
        let pos = start + rel;
        let Some(gt) = html[pos..].find('>') else {
            break;
        };
        let inner_start = pos + gt + 1;
        let Some(end) = html[inner_start..].find("</div>") else {
            break;
        };
        chunks.push(strip_html_basic(&html[inner_start..inner_start + end]));
        start = inner_start + end + 6;
        if chunks.len() >= 6 {
            break;
        }
    }
    let joined = chunks.join("\n").trim().to_string();
    (!joined.is_empty()).then_some(joined)
}

pub async fn fetch_megalobiz(clean_title: &str, clean_artist: &str) -> Vec<LyricsCandidate> {
    let Some(http) = build_http(5) else {
        return Vec::new();
    };
    let q = format!("{clean_artist} {clean_title}").trim().to_string();
    if q.is_empty() {
        return Vec::new();
    }
    let Ok(resp) = http
        .get("https://www.megalobiz.com/search/all")
        .query(&[("qry", q)])
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(html) = resp.text().await else {
        return Vec::new();
    };
    let Some(href_pos) = html.find("/lrc/maker/") else {
        return Vec::new();
    };
    let end_q = html[href_pos..]
        .find(['"', '\'', ' '])
        .unwrap_or(0);
    let path = &html[href_pos..href_pos + end_q];
    if path.len() < 12 {
        return Vec::new();
    }
    let url = format!("https://www.megalobiz.com{path}");
    let Ok(page) = http.get(&url).send().await else {
        return Vec::new();
    };
    let Ok(body) = page.text().await else {
        return Vec::new();
    };
    let Some(span_pos) = body.find("lrc_details") else {
        return Vec::new();
    };
    let slice = &body[span_pos..body.len().min(span_pos + 16000)];
    let Some(gt) = slice.find('>') else {
        return Vec::new();
    };
    let Some(end) = slice[gt + 1..].find("</span>") else {
        return Vec::new();
    };
    let text = strip_html_basic(&slice[gt + 1..gt + 1 + end]);
    let lines = parse_lrc(&text);
    if lines.is_empty() {
        return Vec::new();
    }
    vec![LyricsCandidate {
        provider: "Megalobiz".into(),
        title: clean_title.into(),
        artist: clean_artist.into(),
        synced: lines,
        plain: None,
    }]
}

pub async fn fetch_netease(clean_title: &str, clean_artist: &str) -> Vec<LyricsCandidate> {
    let Some(http) = build_http(5) else {
        return Vec::new();
    };
    let q = format!("{clean_artist} {clean_title}").trim().to_string();
    if q.is_empty() {
        return Vec::new();
    }
    let Ok(resp) = http
        .get("https://music.163.com/api/search/get")
        .header("referer", "https://music.163.com/")
        .query(&[("s", q.as_str()), ("type", "1"), ("limit", "3")])
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(val) = resp.json::<Value>().await else {
        return Vec::new();
    };
    let Some(song) = val.pointer("/result/songs/0") else {
        return Vec::new();
    };
    let Some(id) = song.get("id").and_then(Value::as_u64) else {
        return Vec::new();
    };
    let title = song
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(clean_title)
        .to_string();
    let artist = song
        .pointer("/artists/0/name")
        .and_then(Value::as_str)
        .unwrap_or(clean_artist)
        .to_string();
    let Ok(lresp) = http
        .get("https://music.163.com/api/song/lyric")
        .header("referer", "https://music.163.com/")
        .query(&[("id", id.to_string()), ("lv", "1".into())])
        .send()
        .await
    else {
        return Vec::new();
    };
    let Ok(lval) = lresp.json::<Value>().await else {
        return Vec::new();
    };
    let Some(lrc_raw) = lval.pointer("/lrc/lyric").and_then(Value::as_str) else {
        return Vec::new();
    };
    let lines = parse_lrc(lrc_raw);
    if lines.is_empty() {
        return Vec::new();
    }
    vec![LyricsCandidate {
        provider: "NetEase".into(),
        title,
        artist,
        synced: lines,
        plain: None,
    }]
}

pub async fn fetch_lyrics_ovh(clean_title: &str, clean_artist: &str) -> Vec<LyricsCandidate> {
    if clean_title.trim().is_empty() || clean_artist.trim().is_empty() {
        return Vec::new();
    }
    let Some(http) = build_http(5) else {
        return Vec::new();
    };
    let Ok(mut url) = url::Url::parse("https://api.lyrics.ovh/v1/") else {
        return Vec::new();
    };
    if let Ok(mut segs) = url.path_segments_mut() {
        segs.push(clean_artist);
        segs.push(clean_title);
    }
    let Ok(resp) = http.get(url).send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(val) = resp.json::<Value>().await else {
        return Vec::new();
    };
    let Some(plain) = val
        .get("lyrics")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Vec::new();
    };
    vec![LyricsCandidate {
        provider: "Lyrics.ovh".into(),
        title: clean_title.into(),
        artist: clean_artist.into(),
        synced: Vec::new(),
        plain: Some(plain.to_string()),
    }]
}

fn strip_html_basic(raw: &str) -> String {
    let mut s = raw
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.drain(..) {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}
