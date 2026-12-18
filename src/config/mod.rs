//! Configuración persistente de `eigen` multiplataforma (Linux/macOS/Windows).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioQuality {
    Auto,
    High,
    Medium,
    Low,
}

impl AudioQuality {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automática (mejor AAC/Opus)",
            Self::High => "Alta (AAC 128k / Opus 160k)",
            Self::Medium => "Media (Opus ~70k)",
            Self::Low => "Ahorro de datos (AAC 48k / Opus 50k)",
        }
    }

    pub fn preferred_itags(self) -> &'static [u64] {
        match self {
            Self::Auto | Self::High => &[140, 251, 139, 250, 249],
            Self::Medium => &[250, 140, 251, 249, 139],
            Self::Low => &[139, 249, 250, 140, 251],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemePreset {
    #[default]
    YouTubeDark,
    AmoledBlack,
    MidnightSlate,
    CatppuccinMocha,
    Nord,
    RosePine,
}

impl ThemePreset {
    pub const ALL: [Self; 6] = [
        Self::YouTubeDark,
        Self::AmoledBlack,
        Self::MidnightSlate,
        Self::CatppuccinMocha,
        Self::Nord,
        Self::RosePine,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::YouTubeDark => "YouTube Music Oscuro",
            Self::AmoledBlack => "AMOLED Negro Puro",
            Self::MidnightSlate => "Pizarra Medianoche",
            Self::CatppuccinMocha => "Catppuccin Mocha",
            Self::Nord => "Nord",
            Self::RosePine => "Rosé Pine",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum EqPreset {
    #[default]
    Flat,
    BassBoost,
    Rock,
    Pop,
    Jazz,
    Classical,
    Vocal,
    Electronic,
    Acoustic,
    Custom,
}

impl EqPreset {
    pub const ALL: [Self; 10] = [
        Self::Flat,
        Self::BassBoost,
        Self::Rock,
        Self::Pop,
        Self::Jazz,
        Self::Classical,
        Self::Vocal,
        Self::Electronic,
        Self::Acoustic,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Flat => "Plano",
            Self::BassBoost => "Refuerzo de graves",
            Self::Rock => "Rock",
            Self::Pop => "Pop",
            Self::Jazz => "Jazz",
            Self::Classical => "Clásica",
            Self::Vocal => "Vocal",
            Self::Electronic => "Electrónica",
            Self::Acoustic => "Acústica",
            Self::Custom => "Personalizado",
        }
    }

    pub fn gains(self) -> [f64; 10] {
        match self {
            Self::Flat => [0.0; 10],
            Self::BassBoost => [6.0, 5.5, 4.0, 2.0, 0.5, 0.0, 0.0, 0.5, 1.0, 1.5],
            Self::Rock => [4.5, 3.5, 2.0, -0.5, -1.5, 0.0, 2.0, 3.5, 4.0, 4.0],
            Self::Pop => [-1.0, 1.5, 3.5, 4.0, 2.5, 0.0, -0.5, -1.0, 1.5, 2.5],
            Self::Jazz => [3.5, 2.5, 1.0, 1.5, -1.5, -1.5, 0.0, 1.5, 2.5, 3.5],
            Self::Classical => [4.0, 3.0, 2.0, 1.5, -1.0, -1.0, 0.0, 2.0, 3.0, 3.5],
            Self::Vocal => [-2.0, -1.5, 0.0, 2.0, 4.5, 4.5, 3.0, 1.0, -0.5, -1.0],
            Self::Electronic => [5.0, 4.0, 1.5, 0.0, -1.5, 1.0, 0.5, 2.0, 4.0, 4.5],
            Self::Acoustic => [4.0, 3.5, 2.0, 1.0, 1.5, 1.5, 2.5, 3.0, 2.5, 2.0],
            Self::Custom => [0.0; 10],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct EqualizerConfig {
    pub enabled: bool,
    pub preset: EqPreset,
    pub bands: [f64; 10],
}

impl Default for EqualizerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: EqPreset::Flat,
            bands: [0.0; 10],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SponsorBlockConfig {
    pub enabled: bool,
    pub categories: Vec<String>,
}

impl Default for SponsorBlockConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            categories: vec![
                "music_offtopic".into(),
                "sponsor".into(),
                "intro".into(),
                "outro".into(),
                "selfpromo".into(),
                "interaction".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DiscordConfig {
    pub enabled: bool,
    pub client_id: String,
    pub hide_on_pause: bool,
}

impl Default for DiscordConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            client_id: "1090660574196674713".into(),
            hide_on_pause: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ScrobblerConfig {
    pub listenbrainz_enabled: bool,
    pub lastfm_enabled: bool,
    pub lastfm_api_key: String,
    pub scrobble_percent: u8,
}

impl Default for ScrobblerConfig {
    fn default() -> Self {
        Self {
            listenbrainz_enabled: false,
            lastfm_enabled: false,
            lastfm_api_key: String::new(),
            scrobble_percent: 50,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StartingPage {
    #[default]
    Home,
    Explore,
    Library,
    History,
}

impl StartingPage {
    pub const ALL: [Self; 4] = [Self::Home, Self::Explore, Self::Library, Self::History];

    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Inicio",
            Self::Explore => "Explorar",
            Self::Library => "Biblioteca",
            Self::History => "Historial",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum VideoToggleAlign {
    Left,
    #[default]
    Middle,
    Right,
}

impl VideoToggleAlign {
    pub const ALL: [Self; 3] = [Self::Left, Self::Middle, Self::Right];

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Izquierda",
            Self::Middle => "Centro",
            Self::Right => "Derecha",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppConfig {
    pub language: String,
    pub starting_page: StartingPage,
    pub audio_quality: AudioQuality,
    pub cache_max_mb: u64,
    pub ambient_mode: bool,
    pub album_color_theme: bool,
    pub synced_lyrics: bool,
    pub video_mode: bool,
    pub hide_video: bool,
    pub video_toggle_align: VideoToggleAlign,
    pub remote_api_enabled: bool,
    pub remote_allow_lan: bool,
    pub remote_api_port: u16,
    pub remote_api_token: String,
    pub tuna_obs_enabled: bool,
    pub volume: f32,
    pub shuffle: bool,

    pub theme_preset: ThemePreset,
    pub custom_accent_rgb: Option<[u8; 3]>,

    pub equalizer: EqualizerConfig,
    pub audio_compressor: bool,
    pub exponential_volume: bool,
    pub playback_rate: f64,
    pub skip_silences: bool,
    pub silence_threshold_db: f64,
    pub crossfade_secs: f32,
    pub visualizer_enabled: bool,
    pub audio_output_device: String,

    pub sponsorblock: SponsorBlockConfig,
    pub discord: DiscordConfig,
    pub scrobbler: ScrobblerConfig,

    pub download_dir: String,
    pub desktop_notifications: bool,
    pub skip_disliked: bool,
    pub autoplay_radio: bool,
    pub resume_on_startup: bool,
    pub always_on_top: bool,
    pub auto_updates: bool,
    pub proxy: String,
    pub oauth_client_id: String,

    pub window_size: [f32; 2],
    pub window_pos: Option<[f32; 2]>,
    pub window_maximized: bool,
    pub recent_searches: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: "es".into(),
            starting_page: StartingPage::Home,
            audio_quality: AudioQuality::Auto,
            cache_max_mb: 256,
            ambient_mode: true,
            album_color_theme: true,
            synced_lyrics: true,
            video_mode: false,
            hide_video: false,
            video_toggle_align: VideoToggleAlign::Middle,
            remote_api_enabled: false,
            remote_allow_lan: false,
            remote_api_port: 26538,
            remote_api_token: String::new(),
            tuna_obs_enabled: false,
            volume: 0.85,
            shuffle: false,
            theme_preset: ThemePreset::YouTubeDark,
            custom_accent_rgb: None,
            equalizer: EqualizerConfig::default(),
            audio_compressor: false,
            exponential_volume: false,
            playback_rate: 1.0,
            skip_silences: false,
            silence_threshold_db: -45.0,
            crossfade_secs: 0.0,
            visualizer_enabled: true,
            audio_output_device: String::new(),
            sponsorblock: SponsorBlockConfig::default(),
            discord: DiscordConfig::default(),
            scrobbler: ScrobblerConfig::default(),
            download_dir: String::new(),
            desktop_notifications: true,
            skip_disliked: false,
            autoplay_radio: true,
            resume_on_startup: true,
            always_on_top: false,
            auto_updates: false,
            proxy: String::new(),
            oauth_client_id: String::new(),
            window_size: [1240.0, 780.0],
            window_pos: None,
            window_maximized: false,
            recent_searches: Vec::new(),
        }
    }
}

pub fn config_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata).join("eigen").join("config.json");
    }
    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join("Library/Application Support/eigen/config.json");
    }
    std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".config")
        })
        .join("eigen")
        .join("config.json")
}

pub fn load_config() -> AppConfig {
    load_config_from(&config_path())
}

pub fn save_config(cfg: &AppConfig) -> std::io::Result<()> {
    save_config_to(&config_path(), cfg)
}

pub fn load_config_from(path: &Path) -> AppConfig {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return AppConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_config_to(path: &Path, cfg: &AppConfig) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(path, json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_config_file() {
        let dir = std::env::temp_dir().join(format!("eigen_cfg_test_{}", std::process::id()));
        let path = dir.join("config.json");
        let cfg = AppConfig {
            audio_quality: AudioQuality::Low,
            cache_max_mb: 512,
            ambient_mode: false,
            album_color_theme: true,
            synced_lyrics: false,
            remote_api_enabled: true,
            remote_api_port: 29999,
            remote_api_token: "secret123".into(),
            volume: 0.42,
            theme_preset: ThemePreset::CatppuccinMocha,
            custom_accent_rgb: Some([120, 200, 255]),
            equalizer: EqualizerConfig {
                enabled: true,
                preset: EqPreset::Rock,
                bands: EqPreset::Rock.gains(),
            },
            audio_compressor: true,
            exponential_volume: true,
            playback_rate: 1.25,
            skip_silences: true,
            silence_threshold_db: -40.0,
            crossfade_secs: 3.5,
            visualizer_enabled: false,
            ..Default::default()
        };
        save_config_to(&path, &cfg).expect("save");
        let loaded = load_config_from(&path);
        assert_eq!(loaded, cfg);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deserializes_legacy_minimal_config() {
        let legacy = r#"{"audio_quality":"High","cache_max_mb":128,"volume":0.5}"#;
        let parsed: AppConfig = serde_json::from_str(legacy).expect("legacy parse");
        assert_eq!(parsed.audio_quality, AudioQuality::High);
        assert_eq!(parsed.cache_max_mb, 128);
        assert!((parsed.volume - 0.5).abs() < 1e-6);
        assert_eq!(parsed.theme_preset, ThemePreset::YouTubeDark);
        assert_eq!(parsed.language, "es");
        assert_eq!(parsed.starting_page, StartingPage::Home);
        assert_eq!(parsed.window_size, [1240.0, 780.0]);
        assert!(!parsed.video_mode);
        assert!(!parsed.remote_allow_lan);
        assert!(parsed.sponsorblock.enabled);
        assert_eq!(parsed.playback_rate, 1.0);
        assert_eq!(parsed.scrobbler.scrobble_percent, 50);
    }
}
