//! Persistencia de la sesión de reproducción (cola, índice, posición, shuffle y repeat).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config;
use crate::ytmusic::Track;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct PlaybackSession {
    pub queue: Vec<Track>,
    pub queue_index: Option<usize>,
    pub position_secs: f64,
    pub repeat: String,
    pub shuffle: bool,
}

pub fn session_path() -> PathBuf {
    config::config_path()
        .parent()
        .map(|p| p.join("session.json"))
        .unwrap_or_else(|| PathBuf::from("session.json"))
}

pub fn load_session() -> Option<PlaybackSession> {
    load_session_from(&session_path())
}

pub fn save_session(session: &PlaybackSession) -> std::io::Result<()> {
    save_session_to(&session_path(), session)
}

pub fn load_session_from(path: &Path) -> Option<PlaybackSession> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_session_to(path: &Path, session: &PlaybackSession) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(session)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(path, json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn round_trips_playback_session() {
        let dir = std::env::temp_dir().join(format!("eigen_sess_test_{}", std::process::id()));
        let path = dir.join("session.json");
        let sess = PlaybackSession {
            queue: vec![Track {
                id: "dQw4w9WgXcQ".into(),
                title: "Track 1".into(),
                artist: "Artist 1".into(),
                album: "Album".into(),
                duration_label: "3:30".into(),
                length: Duration::from_secs(210),
                thumbnail: String::new(),
                artist_id: Some("UC1".into()),
                album_id: None,
            }],
            queue_index: Some(0),
            position_secs: 45.2,
            repeat: "all".into(),
            shuffle: true,
        };
        save_session_to(&path, &sess).expect("save");
        let loaded = load_session_from(&path).expect("load");
        assert_eq!(loaded, sess);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
