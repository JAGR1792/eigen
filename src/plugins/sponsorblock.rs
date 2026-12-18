//! Plugin nativo SponsorBlock: omite intros, outros y segmentos no musicales vía API pública.

use std::collections::HashSet;
use std::time::Duration;

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq)]
pub struct SponsorSegment {
    pub uuid: String,
    pub start_secs: f64,
    pub end_secs: f64,
    pub category: String,
}

#[derive(Debug, Deserialize)]
struct ApiSegment {
    #[serde(rename = "UUID")]
    uuid: String,
    segment: [f64; 2],
    category: String,
}

pub fn parse_segments_json(raw: &str) -> Vec<SponsorSegment> {
    let Ok(list) = serde_json::from_str::<Vec<ApiSegment>>(raw) else {
        return Vec::new();
    };
    list.into_iter()
        .filter(|s| s.segment[1] > s.segment[0])
        .map(|s| SponsorSegment {
            uuid: s.uuid,
            start_secs: s.segment[0],
            end_secs: s.segment[1],
            category: s.category,
        })
        .collect()
}

pub async fn fetch_segments(
    video_id: &str,
    categories: &[String],
) -> Result<Vec<SponsorSegment>, String> {
    if video_id.is_empty() || categories.is_empty() {
        return Ok(Vec::new());
    }
    let cats_json = serde_json::to_string(categories).map_err(|e| e.to_string())?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .user_agent("eigen/0.2 (https://github.com/pear-devs/pear-desktop)")
        .build()
        .map_err(|e| e.to_string())?;
    let resp = http
        .get("https://sponsor.ajay.app/api/skipSegments")
        .query(&[("videoID", video_id), ("categories", &cats_json)])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    if !resp.status().is_success() {
        return Err(format!("SponsorBlock HTTP {}", resp.status()));
    }
    let text = resp.text().await.map_err(|e| e.to_string())?;
    Ok(parse_segments_json(&text))
}

pub fn active_segment<'a>(
    segments: &'a [SponsorSegment],
    pos_secs: f64,
    skipped: &HashSet<String>,
) -> Option<&'a SponsorSegment> {
    segments.iter().find(|seg| {
        !skipped.contains(&seg.uuid)
            && pos_secs >= seg.start_secs
            && pos_secs < (seg.end_secs - 0.35)
    })
}

pub fn category_label(cat: &str) -> &'static str {
    match cat {
        "music_offtopic" => "No musical",
        "sponsor" => "Patrocinio",
        "intro" => "Intro",
        "outro" => "Outro",
        "selfpromo" => "Autopromoción",
        "interaction" => "Interacción",
        _ => "Segmento",
    }
}

pub fn category_color(cat: &str) -> [u8; 3] {
    match cat {
        "sponsor" => [0, 212, 0],
        "music_offtopic" => [255, 153, 0],
        "intro" => [0, 200, 255],
        "outro" => [2, 1, 237],
        "selfpromo" => [255, 255, 0],
        "interaction" => [204, 0, 255],
        _ => [255, 180, 0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_segments_and_avoids_repeat_skip() {
        let raw = r#"[
            {"UUID":"seg-1","segment":[0.0,15.5],"category":"music_offtopic"},
            {"UUID":"seg-2","segment":[120.0,118.0],"category":"sponsor"},
            {"UUID":"seg-3","segment":[90.0,105.0],"category":"sponsor"}
        ]"#;
        let segs = parse_segments_json(raw);
        assert_eq!(segs.len(), 2);

        let mut skipped = HashSet::new();
        let hit = active_segment(&segs, 5.0, &skipped).expect("debe detectar seg-1");
        assert_eq!(hit.uuid, "seg-1");

        skipped.insert("seg-1".into());
        assert!(active_segment(&segs, 5.0, &skipped).is_none());
        assert!(active_segment(&segs, 104.9, &skipped).is_none());
        assert_eq!(active_segment(&segs, 92.0, &skipped).unwrap().uuid, "seg-3");
    }
}
