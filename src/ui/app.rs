//! Aplicación principal de Eigen (`eframe::App`), integrando OAuth persistente,
//! InnerTube (`ytmusic`) con dashboards y paginación, reproducción DSP + vídeo RGBA (`AudioEngine`),
//! letras multi-proveedor (`LyricsPicker` + eLRC + romanización), plugins nativos,
//! Chromecast sincronizado con heartbeat, WebSocket `/api/v1/ws` + Tuna OBS,
//! protección contra *race conditions* (`request_id`) y cachés LRU de texturas y carátulas.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{
    pos2, vec2, Align, Button, Color32, ColorImage, Frame, Key, Layout, Margin, Rect, RichText,
    Rounding, ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Vec2, ViewportCommand,
};
use rand::Rng;

use crate::auth::{
    self, authenticate_interactive, delete_browser_session, delete_tokens, ensure_valid_tokens,
    fetch_userinfo, load_browser_session, open_ytmusic_in_browser, revoke_token,
    save_browser_session, save_tokens, scan_ytm_browser_session, AuthUiEvent, AuthUiState,
    BrowserSession, GoogleProfile, OAuthConfig, TokenBundle,
};
use crate::config::{self, AppConfig, AudioQuality, StartingPage, ThemePreset, VideoToggleAlign};
use crate::error::AuthError;
use crate::lyrics::{self, LyricsCandidate, SyncedLyrics};
use crate::platform::{self, os_media::MediaHandle, MediaCommand, MediaFeed};
use crate::player::{self, stream, AudioEngine};
use crate::plugins::{
    discord::{DiscordActivity, DiscordRpcHandle},
    downloader,
    scrobbler::{self, ScrobbleSecrets},
    session::{self, PlaybackSession},
    sponsorblock::{self, SponsorSegment},
};
use crate::remote::{
    self,
    cast::{self, CastDevice, CastSession},
    RemoteCommand, RemoteLrcLine, RemotePlaybackState, RemoteQueueItem, RemoteServerHandle,
};
use crate::ui::equalizer_view;
use crate::ui::icons::{self, Icon};
use crate::ui::mini_player;
use crate::ui::plugins_view;
use crate::ui::theme::{self, AmbientColor, Palette};
use crate::ui::visualizer::VisualizerState;
use crate::ytmusic::{
    AlbumPage, ArtistPage, AuthCreds, CatalogItem, ItemKind, LikeStatus, MoodChip,
    MoodGenreCategory, PagedShelves, PagedTracks, PlaylistPage, SearchFilter, Shelf, Track,
    YtMusicClient,
};

const MAX_GPU_TEXTURES: usize = 180;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Home,
    Explore,
    Library,
    History,
    Search,
    Playlist(String),
    Album(String),
    Artist(String),
    Equalizer,
    Plugins,
    Settings,
    Account,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrawerTab {
    Queue,
    Lyrics,
    Related,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExploreTab {
    Overview,
    NewReleases,
    Charts,
    MoodsGenres,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LibraryTab {
    Playlists,
    Likes,
    Albums,
    Artists,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepeatMode {
    Off,
    All,
    One,
}

impl RepeatMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::All => "all",
            Self::One => "one",
        }
    }

    fn from_str_lossy(s: &str) -> Self {
        match s {
            "all" => Self::All,
            "one" => Self::One,
            _ => Self::Off,
        }
    }
}

enum LyricsState {
    Idle,
    Loading,
    Ready {
        candidates: Vec<LyricsCandidate>,
        selected: usize,
    },
    NotFound,
    Error(String),
}

enum BgMsg {
    AuthRestored {
        tokens: Option<TokenBundle>,
        browser: Option<BrowserSession>,
        event: AuthUiEvent,
    },
    AuthFinished {
        tokens: Option<TokenBundle>,
        browser: Option<BrowserSession>,
        event: AuthUiEvent,
    },
    HomeLoaded(Result<(Vec<Shelf>, Vec<MoodChip>), String>),
    HomeMoodLoaded(Result<Vec<Shelf>, String>),
    ExploreLoaded {
        tab: ExploreTab,
        result: Result<Vec<Shelf>, String>,
    },
    MoodCategoriesLoaded(Result<Vec<MoodGenreCategory>, String>),
    LibraryLoaded {
        playlists: Result<Vec<CatalogItem>, String>,
        albums: Result<Vec<CatalogItem>, String>,
        artists: Result<Vec<CatalogItem>, String>,
        likes: Result<PagedTracks, String>,
        history: Result<PagedTracks, String>,
    },
    LibraryLikesMore(Result<PagedTracks, String>),
    LibraryHistoryMore(Result<PagedTracks, String>),
    SearchFinished {
        req_id: u64,
        result: Result<PagedShelves, String>,
    },
    SearchMoreFinished {
        req_id: u64,
        result: Result<PagedShelves, String>,
    },
    SearchSuggestionsLoaded(Vec<String>),
    PlaylistLoaded {
        req_id: u64,
        result: Result<PlaylistPage, String>,
    },
    PlaylistMoreLoaded {
        req_id: u64,
        result: Result<PagedTracks, String>,
    },
    AlbumLoaded {
        req_id: u64,
        result: Result<AlbumPage, String>,
    },
    AlbumMoreLoaded {
        req_id: u64,
        result: Result<PagedTracks, String>,
    },
    PlaylistCreated(Result<String, String>),
    AddedToPlaylist(Result<String, String>),
    ArtistLoaded {
        req_id: u64,
        result: Result<ArtistPage, String>,
    },
    RelatedLoaded {
        video_id: String,
        shelves: Vec<Shelf>,
    },
    LyricsCandidatesLoaded {
        req_id: u64,
        video_id: String,
        result: Result<Vec<LyricsCandidate>, String>,
    },
    CaptionTrackLoaded {
        video_id: String,
        lines: Vec<lyrics::LrcLine>,
    },
    SponsorSegmentsLoaded {
        video_id: String,
        segments: Vec<SponsorSegment>,
    },
    DownloadFinished(Result<PathBuf, String>),
    CastDevicesFound(Result<Vec<CastDevice>, String>),
    CastConnected(CastDevice, Arc<tokio::sync::Mutex<CastSession>>),
    CastError(String),
    RemoteServerStarted(Result<Arc<RemoteServerHandle>, String>),
    TunaServerStarted(Result<tokio::sync::oneshot::Sender<()>, String>),
    RatedSong(Result<LikeStatus, String>),
    WatchLoaded {
        append_to_end: bool,
        result: Result<Vec<Track>, String>,
    },
    TrackPrepared {
        req_id: u64,
        track: Track,
        result: Result<PathBuf, String>,
    },
    CoverLoaded {
        id: String,
        bytes: Vec<u8>,
        set_ambient: bool,
    },
    Toast(String),
}

pub struct PearRustApp {
    rt: Arc<tokio::runtime::Runtime>,
    ytm: YtMusicClient,
    tx: Sender<BgMsg>,
    rx: Receiver<BgMsg>,

    oauth_config: Result<OAuthConfig, AuthError>,
    auth_state: AuthUiState,
    tokens: Option<TokenBundle>,
    browser_session: Option<BrowserSession>,
    auth_cancel: Arc<AtomicBool>,

    route: Route,
    history_back: Vec<Route>,
    history_forward: Vec<Route>,
    show_sidebar: bool,
    user_hid_sidebar: bool,
    show_queue: bool,
    drawer_tab: DrawerTab,
    explore_tab: ExploreTab,
    library_tab: LibraryTab,
    search_filter: SearchFilter,
    focus_search: bool,

    query: String,
    searching: bool,
    search_suggestions: Vec<String>,
    last_query_edit: Instant,
    last_suggested_query: String,
    search_continuation: Option<String>,

    loading_page: bool,
    home_shelves: Arc<Vec<Shelf>>,
    home_mood_chips: Vec<MoodChip>,
    active_mood: Option<String>,
    explore_shelves: Arc<Vec<Shelf>>,
    explore_new_releases: Arc<Vec<Shelf>>,
    explore_charts: Arc<Vec<Shelf>>,
    explore_mood_cats: Vec<MoodGenreCategory>,
    explore_cat_shelves: Arc<Vec<Shelf>>,
    active_mood_cat: Option<String>,
    search_shelves: Arc<Vec<Shelf>>,
    library_playlists: Arc<Vec<CatalogItem>>,
    library_albums: Arc<Vec<CatalogItem>>,
    library_artists: Arc<Vec<CatalogItem>>,
    library_likes: Arc<Vec<Track>>,
    library_likes_cont: Option<String>,
    library_history: Arc<Vec<Track>>,
    library_history_cont: Option<String>,
    current_playlist: Option<PlaylistPage>,
    current_album: Option<AlbumPage>,
    current_artist: Option<ArtistPage>,
    related_shelves: Arc<Vec<Shelf>>,

    lyrics_state: LyricsState,
    last_active_lyric_line: Option<usize>,
    selected_caption_idx: usize,
    active_caption_lines: Vec<lyrics::LrcLine>,
    current_like: LikeStatus,

    track_req_id: u64,
    playlist_req_id: u64,
    album_req_id: u64,
    artist_req_id: u64,
    search_req_id: u64,
    lyrics_req_id: u64,

    show_create_playlist: bool,
    new_playlist_title: String,
    new_playlist_desc: String,
    playlist_picker_track: Option<Track>,

    textures: HashMap<String, TextureHandle>,
    texture_lru: VecDeque<String>,
    loading_covers: HashSet<String>,
    video_texture: Option<TextureHandle>,
    ambient: Option<AmbientColor>,
    ambient_lerp: Option<AmbientColor>,

    config: AppConfig,
    palette: Palette,
    expanded_player: bool,
    mini_player: bool,
    saved_window_size: Option<Vec2>,
    is_fullscreen: bool,
    last_mouse_move: Instant,

    remote_handle: Option<Arc<RemoteServerHandle>>,
    tuna_shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    remote_cmd_tx: tokio::sync::mpsc::UnboundedSender<RemoteCommand>,
    remote_cmd_rx: tokio::sync::mpsc::UnboundedReceiver<RemoteCommand>,
    remote_status: String,
    last_remote_push: Instant,
    last_remote_sig: String,

    cast_devices: Vec<CastDevice>,
    active_cast_device: Option<CastDevice>,
    cast_session: Option<Arc<tokio::sync::Mutex<CastSession>>>,
    cast_heartbeat_stop: Option<tokio::sync::oneshot::Sender<()>>,
    cast_scanning: bool,
    show_cast_popup: bool,

    engine: Option<AudioEngine>,
    engine_error: Option<String>,
    gst_diagnostics: Vec<String>,
    output_devices: Vec<(String, String)>,
    playback_error: String,
    media_handle: MediaHandle,
    queue: Vec<Track>,
    unshuffled_queue: Vec<Track>,
    queue_index: Option<usize>,
    current_track: Option<Track>,
    is_playing: bool,
    preparing_track: bool,
    position: Duration,
    duration: Duration,
    scrub_preview_frac: Option<f32>,
    volume: f64,
    muted: bool,
    repeat: RepeatMode,
    shuffle: bool,

    visualizer: VisualizerState,
    sponsor_segments: Vec<SponsorSegment>,
    sponsor_skipped: HashSet<String>,
    discord_rpc: DiscordRpcHandle,
    scrobble_secrets: ScrobbleSecrets,
    scrobbled_current: bool,
    track_started_epoch: u64,
    silence_since: Option<Instant>,
    last_silence_skip: Instant,
    sleep_timer_until: Option<Instant>,
    sleep_end_of_track: bool,
    show_sleep_popup: bool,
    pending_resume_position: Option<(Duration, Instant)>,
    seek_lock_until: Option<Instant>,
    last_session_save: Instant,
    pending_rate_reapply: bool,

    toasts: Vec<(String, Instant)>,
    devtools: egui_devtools::DevTools,

    ram_mb: Option<f64>,
    last_mem_poll: Instant,
    last_media_poll: Instant,
}

impl PearRustApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let config = config::load_config();
        let palette = theme::palette_for(config.theme_preset, config.custom_accent_rgb);
        theme::apply_theme_with_palette(&cc.egui_ctx, palette);

        if config.always_on_top {
            cc.egui_ctx
                .send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        }

        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime"),
        );
        let ytm = YtMusicClient::with_options(&config.language, &config.proxy)
            .or_else(|_| YtMusicClient::new(&config.language))
            .expect("reqwest client");
        let (tx, rx) = mpsc::channel();
        let gst_diagnostics = player::diagnose_gstreamer();
        let output_devices = player::list_output_devices();

        let (engine, engine_error) = match AudioEngine::new() {
            Ok(mut e) => {
                if !config.audio_output_device.trim().is_empty() {
                    e.set_output_device(Some(&config.audio_output_device));
                }
                e.apply_equalizer(config.equalizer.enabled, &config.equalizer.bands);
                e.set_compressor(config.audio_compressor);
                e.set_playback_rate(config.playback_rate);
                e.set_volume_curved(config.volume as f64, config.exponential_volume);
                (Some(e), None)
            }
            Err(e) => (None, Some(e.to_string())),
        };

        let (remote_cmd_tx, remote_cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let discord_rpc =
            DiscordRpcHandle::spawn(config.discord.enabled, config.discord.client_id.clone());
        let scrobble_secrets = scrobbler::load_secrets();

        let (restored_queue, restored_idx, restored_pos, restored_repeat, restored_shuffle) =
            if config.resume_on_startup {
                if let Some(sess) = session::load_session() {
                    let pos = (sess.position_secs > 1.0)
                        .then(|| Duration::from_secs_f64(sess.position_secs));
                    (
                        sess.queue,
                        sess.queue_index,
                        pos,
                        RepeatMode::from_str_lossy(&sess.repeat),
                        sess.shuffle || config.shuffle,
                    )
                } else {
                    (Vec::new(), None, None, RepeatMode::Off, config.shuffle)
                }
            } else {
                (Vec::new(), None, None, RepeatMode::Off, config.shuffle)
            };
        let restored_track = restored_idx.and_then(|i| restored_queue.get(i).cloned());

        let initial_route = match config.starting_page {
            StartingPage::Home => Route::Home,
            StartingPage::Explore => Route::Explore,
            StartingPage::Library => Route::Library,
            StartingPage::History => Route::History,
        };

        let mut app = Self {
            rt,
            ytm,
            tx,
            rx,
            oauth_config: OAuthConfig::from_env_or_client_id(&config.oauth_client_id),
            auth_state: AuthUiState::SignedOut,
            tokens: None,
            browser_session: None,
            auth_cancel: Arc::new(AtomicBool::new(false)),
            route: initial_route.clone(),
            history_back: Vec::new(),
            history_forward: Vec::new(),
            show_sidebar: true,
            user_hid_sidebar: false,
            show_queue: false,
            drawer_tab: DrawerTab::Queue,
            explore_tab: ExploreTab::Overview,
            library_tab: LibraryTab::Playlists,
            search_filter: SearchFilter::All,
            focus_search: false,
            query: String::new(),
            searching: false,
            search_suggestions: Vec::new(),
            last_query_edit: Instant::now(),
            last_suggested_query: String::new(),
            search_continuation: None,
            loading_page: false,
            home_shelves: Arc::new(Vec::new()),
            home_mood_chips: Vec::new(),
            active_mood: None,
            explore_shelves: Arc::new(Vec::new()),
            explore_new_releases: Arc::new(Vec::new()),
            explore_charts: Arc::new(Vec::new()),
            explore_mood_cats: Vec::new(),
            explore_cat_shelves: Arc::new(Vec::new()),
            active_mood_cat: None,
            search_shelves: Arc::new(Vec::new()),
            library_playlists: Arc::new(Vec::new()),
            library_albums: Arc::new(Vec::new()),
            library_artists: Arc::new(Vec::new()),
            library_likes: Arc::new(Vec::new()),
            library_likes_cont: None,
            library_history: Arc::new(Vec::new()),
            library_history_cont: None,
            current_playlist: None,
            current_album: None,
            current_artist: None,
            related_shelves: Arc::new(Vec::new()),
            lyrics_state: LyricsState::Idle,
            last_active_lyric_line: None,
            selected_caption_idx: 0,
            active_caption_lines: Vec::new(),
            current_like: LikeStatus::Indifferent,
            track_req_id: 0,
            playlist_req_id: 0,
            album_req_id: 0,
            artist_req_id: 0,
            search_req_id: 0,
            lyrics_req_id: 0,
            show_create_playlist: false,
            new_playlist_title: String::new(),
            new_playlist_desc: String::new(),
            playlist_picker_track: None,
            textures: HashMap::new(),
            texture_lru: VecDeque::new(),
            loading_covers: HashSet::new(),
            video_texture: None,
            ambient: None,
            ambient_lerp: None,
            volume: config.volume as f64,
            config: config.clone(),
            palette,
            expanded_player: false,
            mini_player: false,
            saved_window_size: None,
            is_fullscreen: false,
            last_mouse_move: Instant::now(),
            remote_handle: None,
            tuna_shutdown: None,
            remote_cmd_tx,
            remote_cmd_rx,
            remote_status: String::new(),
            last_remote_push: Instant::now(),
            last_remote_sig: String::new(),
            cast_devices: Vec::new(),
            active_cast_device: None,
            cast_session: None,
            cast_heartbeat_stop: None,
            cast_scanning: false,
            show_cast_popup: false,
            engine,
            engine_error,
            gst_diagnostics,
            output_devices,
            playback_error: String::new(),
            media_handle: MediaHandle::spawn(),
            unshuffled_queue: restored_queue.clone(),
            queue: restored_queue,
            queue_index: restored_idx,
            current_track: restored_track.clone(),
            is_playing: false,
            preparing_track: false,
            position: restored_pos.unwrap_or(Duration::ZERO),
            duration: restored_track
                .as_ref()
                .map(|t| t.length)
                .unwrap_or(Duration::ZERO),
            scrub_preview_frac: None,
            muted: false,
            repeat: restored_repeat,
            shuffle: restored_shuffle,
            visualizer: VisualizerState::default(),
            sponsor_segments: Vec::new(),
            sponsor_skipped: HashSet::new(),
            discord_rpc,
            scrobble_secrets,
            scrobbled_current: false,
            track_started_epoch: 0,
            silence_since: None,
            last_silence_skip: Instant::now(),
            sleep_timer_until: None,
            sleep_end_of_track: false,
            show_sleep_popup: false,
            pending_resume_position: restored_pos.map(|p| (p, Instant::now())),
            seek_lock_until: None,
            last_session_save: Instant::now(),
            pending_rate_reapply: false,
            toasts: Vec::new(),
            devtools: egui_devtools::DevTools::default(),
            ram_mb: platform::process_ram_mb(),
            last_mem_poll: Instant::now(),
            last_media_poll: Instant::now(),
        };

        if let Some(t) = restored_track {
            if !t.thumbnail.is_empty() {
                app.request_cover(&t.id, &t.thumbnail, true, cc.egui_ctx.clone());
            }
        }
        if app.config.remote_api_enabled {
            app.start_remote_server(cc.egui_ctx.clone());
        }
        app.restore_session(cc.egui_ctx.clone());
        match initial_route {
            Route::Explore => app.load_explore_tab(ExploreTab::Overview, cc.egui_ctx.clone()),
            _ => app.load_home(cc.egui_ctx.clone()),
        }
        app
    }

    fn push_toast(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        platform::log_debug(&format!("TOAST: {m}"));
        self.toasts.push((m, Instant::now()));
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn apply_effective_volume(&self, factor: f64) {
        let linear = if self.muted {
            0.0
        } else {
            (self.volume * factor.clamp(0.0, 1.0)).clamp(0.0, 1.0)
        };
        if let Some(eng) = &self.engine {
            eng.set_volume_curved(linear, self.config.exponential_volume);
        }
    }

    fn sync_cast_volume(&self) {
        if let Some(sess) = self.cast_session.clone() {
            let level = self.volume as f32;
            let muted = self.muted;
            self.rt.spawn(async move {
                let mut g = sess.lock().await;
                let _ = g.set_volume(level, muted).await;
            });
        }
    }

    fn sync_cast_paused(&self, paused: bool) {
        if let Some(sess) = self.cast_session.clone() {
            self.rt.spawn(async move {
                let mut g = sess.lock().await;
                let _ = g.set_paused(paused).await;
            });
        }
    }

    fn sync_seek(&mut self, target: Duration) {
        self.position = target;
        self.seek_lock_until = Some(Instant::now() + Duration::from_millis(550));
        if self.cast_session.is_some() {
            let sess = self.cast_session.clone().unwrap();
            let secs = target.as_secs_f64();
            self.rt.spawn(async move {
                let mut g = sess.lock().await;
                let _ = g.seek(secs).await;
            });
        } else if let Some(eng) = &self.engine {
            let _ = eng.seek(target);
        }
    }

    fn push_discord_activity(&self) {
        let act = self.current_track.as_ref().and_then(|t| {
            if !self.is_playing && self.config.discord.hide_on_pause {
                return None;
            }
            Some(DiscordActivity {
                title: t.title.clone(),
                artist: t.artist.clone(),
                album: t.album.clone(),
                video_id: t.id.clone(),
                cover_url: t.thumbnail.clone(),
                is_playing: self.is_playing,
                position_secs: self.position.as_secs(),
                duration_secs: self.duration.as_secs(),
            })
        });
        self.discord_rpc.update(act);
    }

    fn save_playback_session(&self) {
        let sess = PlaybackSession {
            queue: self.queue.clone(),
            queue_index: self.queue_index,
            position_secs: self.position.as_secs_f64(),
            repeat: self.repeat.as_str().to_string(),
            shuffle: self.shuffle,
        };
        let _ = session::save_session(&sess);
    }

    fn active_creds(&self) -> Option<AuthCreds> {
        if let Some(t) = &self.tokens {
            return Some(AuthCreds::Bearer(t.access_token.clone()));
        }
        self.browser_session.as_ref().map(|b| AuthCreds::Browser {
            cookie: b.cookie_header.clone(),
            sapisid: b.sapisid.clone(),
        })
    }

    fn record_recent_search(&mut self, q: &str) {
        let trimmed = q.trim();
        if trimmed.is_empty() {
            return;
        }
        self.config
            .recent_searches
            .retain(|s| !s.eq_ignore_ascii_case(trimmed));
        self.config.recent_searches.insert(0, trimmed.to_string());
        self.config.recent_searches.truncate(10);
        let _ = config::save_config(&self.config);
    }

    fn toggle_shuffle(&mut self) {
        if self.shuffle {
            self.shuffle = false;
            if !self.unshuffled_queue.is_empty() {
                let cur_id = self.current_track.as_ref().map(|t| t.id.clone());
                self.queue = self.unshuffled_queue.clone();
                self.queue_index = cur_id
                    .and_then(|id| self.queue.iter().position(|t| t.id == id))
                    .or(Some(0));
            }
            self.push_toast("Aleatorio desactivado");
        } else {
            self.shuffle = true;
            if !self.queue.is_empty() {
                self.unshuffled_queue = self.queue.clone();
                let current = self
                    .queue_index
                    .and_then(|i| (i < self.queue.len()).then(|| self.queue.remove(i)));
                let mut rng = rand::thread_rng();
                for i in (1..self.queue.len()).rev() {
                    let j = rng.gen_range(0..=i);
                    self.queue.swap(i, j);
                }
                if let Some(c) = current {
                    self.queue.insert(0, c);
                    self.queue_index = Some(0);
                }
            }
            self.push_toast("Aleatorio activado");
        }
        self.config.shuffle = self.shuffle;
    }

    fn toggle_mini_player(&mut self, ctx: &egui::Context) {
        self.mini_player = !self.mini_player;
        if self.mini_player {
            self.saved_window_size = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size()));
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(320.0, 130.0)));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(380.0, 150.0)));
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        } else {
            let size = self.saved_window_size.unwrap_or(vec2(1240.0, 780.0));
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(820.0, 560.0)));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            let lvl = if self.config.always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            };
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(lvl));
        }
    }

    fn set_video_mode(&mut self, enable: bool, ctx: egui::Context) {
        if self.config.video_mode == enable {
            return;
        }
        self.config.video_mode = enable;
        let _ = config::save_config(&self.config);
        if let Some(eng) = &self.engine {
            eng.set_video_enabled(enable);
        }
        if self.current_track.is_some() {
            let resume_pos = self.position;
            if resume_pos > Duration::from_millis(300) {
                self.pending_resume_position = Some((resume_pos, Instant::now()));
                self.seek_lock_until = Some(Instant::now() + Duration::from_millis(1200));
            } else {
                self.pending_resume_position = None;
            }
            self.play_current_index_inner(ctx, true);
        }
    }

    fn restore_session(&mut self, ctx: egui::Context) {
        let cfg = self.oauth_config.clone();
        self.auth_state = self.auth_state.clone().transition(AuthUiEvent::StartRestore);
        let tx = self.tx.clone();
        let ytm = self.ytm.clone();
        let rt = Arc::clone(&self.rt);
        std::thread::spawn(move || {
            if let Ok(cfg) = cfg {
                if let Ok(Some(tokens)) = ensure_valid_tokens(&cfg) {
                    if let Ok(profile) = fetch_userinfo(&tokens.access_token) {
                        let _ = tx.send(BgMsg::AuthRestored {
                            tokens: Some(tokens),
                            browser: None,
                            event: AuthUiEvent::Succeeded(profile),
                        });
                        ctx.request_repaint();
                        return;
                    }
                }
            }

            let msg = match load_browser_session() {
                Ok(Some(mut sess)) => {
                    let creds = AuthCreds::Browser {
                        cookie: sess.cookie_header.clone(),
                        sapisid: sess.sapisid.clone(),
                    };
                    let name = rt
                        .block_on(ytm.account_name(&creds))
                        .ok()
                        .flatten()
                        .or_else(|| sess.account_name.clone())
                        .unwrap_or_else(|| "Cuenta YouTube Music".into());
                    sess.account_name = Some(name.clone());
                    let profile = GoogleProfile {
                        sub: "ytm-browser".into(),
                        email: None,
                        email_verified: Some(true),
                        name: Some(name.clone()),
                        given_name: Some(name),
                        picture: None,
                    };
                    BgMsg::AuthRestored {
                        tokens: None,
                        browser: Some(sess),
                        event: AuthUiEvent::Succeeded(profile),
                    }
                }
                _ => BgMsg::AuthRestored {
                    tokens: None,
                    browser: None,
                    event: AuthUiEvent::SignedOut,
                },
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn start_login(&mut self, ctx: egui::Context) {
        self.oauth_config = OAuthConfig::from_env_or_client_id(&self.config.oauth_client_id);
        self.auth_cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&self.auth_cancel);
        self.auth_state = self.auth_state.clone().transition(AuthUiEvent::StartLogin);
        let tx = self.tx.clone();
        let cfg = self.oauth_config.clone();
        let ytm = self.ytm.clone();
        let rt = Arc::clone(&self.rt);

        std::thread::spawn(move || {
            if let Ok(cfg) = cfg {
                let msg = match authenticate_interactive(&cfg, || flag.load(Ordering::Relaxed)) {
                    Ok((tokens, profile)) => {
                        if let Err(e) = save_tokens(&tokens) {
                            BgMsg::AuthFinished {
                                tokens: None,
                                browser: None,
                                event: AuthUiEvent::Failed(e.to_string()),
                            }
                        } else {
                            BgMsg::AuthFinished {
                                tokens: Some(tokens),
                                browser: None,
                                event: AuthUiEvent::Succeeded(profile),
                            }
                        }
                    }
                    Err(AuthError::Cancelled) => BgMsg::AuthFinished {
                        tokens: None,
                        browser: None,
                        event: AuthUiEvent::Cancelled,
                    },
                    Err(e) => BgMsg::AuthFinished {
                        tokens: None,
                        browser: None,
                        event: AuthUiEvent::Failed(e.to_string()),
                    },
                };
                let _ = tx.send(msg);
                ctx.request_repaint();
                return;
            }

            let mut found = scan_ytm_browser_session();
            if found.is_none() {
                if let Err(e) = open_ytmusic_in_browser() {
                    let _ = tx.send(BgMsg::AuthFinished {
                        tokens: None,
                        browser: None,
                        event: AuthUiEvent::Failed(e.to_string()),
                    });
                    ctx.request_repaint();
                    return;
                }
                let deadline = Instant::now() + Duration::from_secs(180);
                while Instant::now() < deadline {
                    if flag.load(Ordering::Relaxed) {
                        let _ = tx.send(BgMsg::AuthFinished {
                            tokens: None,
                            browser: None,
                            event: AuthUiEvent::Cancelled,
                        });
                        ctx.request_repaint();
                        return;
                    }
                    if let Some(sess) = scan_ytm_browser_session() {
                        found = Some(sess);
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            }

            let Some(mut sess) = found else {
                let _ = tx.send(BgMsg::AuthFinished {
                    tokens: None,
                    browser: None,
                    event: AuthUiEvent::Failed(
                        "No se detectó sesión activa en el navegador. Inicia sesión en music.youtube.com e intenta de nuevo.".into(),
                    ),
                });
                ctx.request_repaint();
                return;
            };

            let creds = AuthCreds::Browser {
                cookie: sess.cookie_header.clone(),
                sapisid: sess.sapisid.clone(),
            };
            let name = rt
                .block_on(ytm.account_name(&creds))
                .ok()
                .flatten()
                .unwrap_or_else(|| "Cuenta YouTube Music".into());
            sess.account_name = Some(name.clone());
            let _ = save_browser_session(&sess);

            let profile = GoogleProfile {
                sub: "ytm-browser".into(),
                email: None,
                email_verified: Some(true),
                name: Some(name.clone()),
                given_name: Some(name),
                picture: None,
            };
            let _ = tx.send(BgMsg::AuthFinished {
                tokens: None,
                browser: Some(sess),
                event: AuthUiEvent::Succeeded(profile),
            });
            ctx.request_repaint();
        });
    }

    fn sign_out(&mut self, ctx: egui::Context) {
        self.tokens = None;
        self.browser_session = None;
        self.library_playlists = Arc::new(Vec::new());
        self.library_albums = Arc::new(Vec::new());
        self.library_artists = Arc::new(Vec::new());
        self.library_likes = Arc::new(Vec::new());
        self.library_history = Arc::new(Vec::new());
        self.auth_state = self.auth_state.clone().transition(AuthUiEvent::StartRestore);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Ok(Some(tokens)) = auth::load_tokens() {
                let target = tokens
                    .refresh_token
                    .as_deref()
                    .unwrap_or(&tokens.access_token);
                let _ = revoke_token(target);
            }
            let _ = delete_tokens();
            let _ = delete_browser_session();
            let _ = tx.send(BgMsg::AuthRestored {
                tokens: None,
                browser: None,
                event: AuthUiEvent::SignedOut,
            });
            ctx.request_repaint();
        });
    }

    fn navigate(&mut self, next: Route, ctx: &egui::Context) {
        if self.route == next {
            return;
        }
        let prev = std::mem::replace(&mut self.route, next.clone());
        self.history_back.push(prev);
        self.history_forward.clear();
        self.on_route_entered(next, ctx);
    }

    fn on_route_entered(&mut self, route: Route, ctx: &egui::Context) {
        match route {
            Route::Home if self.home_shelves.is_empty() => self.load_home(ctx.clone()),
            Route::Explore => self.load_explore_tab(self.explore_tab, ctx.clone()),
            Route::Library | Route::History => self.load_library(ctx.clone()),
            Route::Playlist(id) => self.load_playlist(id, ctx.clone()),
            Route::Album(id) => self.load_album(id, ctx.clone()),
            Route::Artist(id) => self.load_artist(id, ctx.clone()),
            _ => {}
        }
    }

    fn go_back(&mut self, ctx: &egui::Context) {
        if let Some(prev) = self.history_back.pop() {
            let cur = std::mem::replace(&mut self.route, prev.clone());
            self.history_forward.push(cur);
            self.on_route_entered(prev, ctx);
        }
    }

    fn go_forward(&mut self, ctx: &egui::Context) {
        if let Some(next) = self.history_forward.pop() {
            let cur = std::mem::replace(&mut self.route, next.clone());
            self.history_back.push(cur);
            self.on_route_entered(next, ctx);
        }
    }

    fn load_home(&mut self, ctx: egui::Context) {
        self.loading_page = true;
        self.active_mood = None;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = ytm
                .home_with_mood_chips(creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::HomeLoaded(res));
            ctx.request_repaint();
        });
    }

    fn load_home_mood(&mut self, chip: &MoodChip, ctx: egui::Context) {
        let Some(params) = chip.params.clone() else {
            self.query = chip.label.clone();
            self.run_search(ctx);
            return;
        };
        self.loading_page = true;
        self.active_mood = Some(chip.label.clone());
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = ytm
                .home_by_mood(&params, creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::HomeMoodLoaded(res));
            ctx.request_repaint();
        });
    }

    fn load_explore_tab(&mut self, tab: ExploreTab, ctx: egui::Context) {
        self.explore_tab = tab;
        match tab {
            ExploreTab::Overview if !self.explore_shelves.is_empty() => return,
            ExploreTab::NewReleases if !self.explore_new_releases.is_empty() => return,
            ExploreTab::Charts if !self.explore_charts.is_empty() => return,
            ExploreTab::MoodsGenres if !self.explore_mood_cats.is_empty() => return,
            _ => {}
        }
        self.loading_page = true;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            match tab {
                ExploreTab::Overview => {
                    let result = ytm.explore(creds.as_ref()).await.map_err(|e| e.to_string());
                    let _ = tx.send(BgMsg::ExploreLoaded { tab, result });
                }
                ExploreTab::NewReleases => {
                    let result = ytm
                        .explore_new_releases(creds.as_ref())
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgMsg::ExploreLoaded { tab, result });
                }
                ExploreTab::Charts => {
                    let result = ytm
                        .explore_charts(creds.as_ref())
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgMsg::ExploreLoaded { tab, result });
                }
                ExploreTab::MoodsGenres => {
                    let res = ytm
                        .explore_moods_and_genres(creds.as_ref())
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgMsg::MoodCategoriesLoaded(res));
                }
            }
            ctx.request_repaint();
        });
    }

    fn load_library(&mut self, ctx: egui::Context) {
        let Some(creds) = self.active_creds() else {
            return;
        };
        self.loading_page = true;
        let ytm = self.ytm.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let (playlists, albums, artists, likes, history) = tokio::join!(
                ytm.library_playlists(&creds),
                ytm.library_albums(&creds),
                ytm.library_artists(&creds),
                ytm.liked_songs_paged(&creds),
                ytm.history_paged(&creds),
            );
            let _ = tx.send(BgMsg::LibraryLoaded {
                playlists: playlists.map_err(|e| e.to_string()),
                albums: albums.map_err(|e| e.to_string()),
                artists: artists.map_err(|e| e.to_string()),
                likes: likes.map_err(|e| e.to_string()),
                history: history.map_err(|e| e.to_string()),
            });
            ctx.request_repaint();
        });
    }

    fn run_search(&mut self, ctx: egui::Context) {
        let q = self.query.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.record_recent_search(&q);
        self.search_req_id = self.search_req_id.wrapping_add(1);
        let req_id = self.search_req_id;
        self.searching = true;
        self.search_suggestions.clear();
        self.search_continuation = None;
        self.route = Route::Search;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let filter = self.search_filter;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = ytm
                .search_paged(&q, filter, creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::SearchFinished { req_id, result });
            ctx.request_repaint();
        });
    }

    fn load_playlist(&mut self, id: String, ctx: egui::Context) {
        self.playlist_req_id = self.playlist_req_id.wrapping_add(1);
        let req_id = self.playlist_req_id;
        self.loading_page = true;
        self.current_playlist = None;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = ytm
                .playlist(&id, creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::PlaylistLoaded { req_id, result });
            ctx.request_repaint();
        });
    }

    fn load_album(&mut self, id: String, ctx: egui::Context) {
        self.album_req_id = self.album_req_id.wrapping_add(1);
        let req_id = self.album_req_id;
        self.loading_page = true;
        self.current_album = None;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = ytm
                .album(&id, creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::AlbumLoaded { req_id, result });
            ctx.request_repaint();
        });
    }

    fn load_artist(&mut self, id: String, ctx: egui::Context) {
        self.artist_req_id = self.artist_req_id.wrapping_add(1);
        let req_id = self.artist_req_id;
        self.loading_page = true;
        self.current_artist = None;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = ytm
                .artist(&id, creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::ArtistLoaded { req_id, result });
            ctx.request_repaint();
        });
    }

    fn start_radio(&mut self, video_id: String, append_to_end: bool, ctx: egui::Context) {
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = ytm
                .watch_playlist(&video_id, creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::WatchLoaded {
                append_to_end,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn download_track(&mut self, track: Track, ctx: egui::Context) {
        let dest = downloader::resolve_download_dir(&self.config.download_dir);
        let creds = self.active_creds();
        let itags = self.config.audio_quality.preferred_itags();
        let max_cache = self.config.cache_max_mb.max(32) * 1024 * 1024;
        let proxy = self.config.proxy.clone();
        let tx = self.tx.clone();
        self.push_toast(format!("Descargando «{}»…", track.title));
        self.rt.spawn(async move {
            let res = match stream::resolve_and_cache_full(
                &track.id,
                creds.as_ref(),
                itags,
                max_cache,
                false,
                &proxy,
            )
            .await
            {
                Ok(cached) => downloader::export_cached_track(
                    &cached,
                    &dest,
                    &track.artist,
                    &track.title,
                ),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(BgMsg::DownloadFinished(res));
            ctx.request_repaint();
        });
    }

    fn rate_current_song(&mut self, next_st: LikeStatus, ctx: egui::Context) {
        let Some(creds) = self.active_creds() else {
            self.push_toast("Inicia sesión para valorar canciones");
            return;
        };
        let Some(t) = self.current_track.clone() else {
            return;
        };
        let ytm = self.ytm.clone();
        let tx = self.tx.clone();
        let vid = t.id.clone();
        let skip_on_dislike = self.config.skip_disliked && next_st == LikeStatus::Dislike;
        let ctx_r = ctx.clone();
        self.rt.spawn(async move {
            let res = ytm
                .rate_song(&vid, next_st, &creds)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::RatedSong(res));
            ctx_r.request_repaint();
        });
        if skip_on_dislike {
            self.push_toast("No me gusta — saltando pista");
            self.next_track(ctx);
        }
    }

    fn open_catalog_item(&mut self, item: &CatalogItem, ctx: &egui::Context) {
        match item.kind {
            ItemKind::Song => {
                let track = Track {
                    id: item.id.clone(),
                    title: item.title.clone(),
                    artist: item.subtitle.clone(),
                    album: String::new(),
                    duration_label: String::new(),
                    length: Duration::ZERO,
                    thumbnail: item.thumbnail.clone(),
                    artist_id: None,
                    album_id: None,
                };
                self.play_tracks(vec![track.clone()], 0, ctx.clone());
                self.start_radio(track.id, false, ctx.clone());
            }
            ItemKind::Playlist => {
                self.navigate(Route::Playlist(item.id.clone()), ctx);
            }
            ItemKind::Album => {
                self.navigate(Route::Album(item.id.clone()), ctx);
            }
            ItemKind::Artist => {
                self.navigate(Route::Artist(item.id.clone()), ctx);
            }
        }
    }

    fn play_tracks(&mut self, tracks: Vec<Track>, index: usize, ctx: egui::Context) {
        if tracks.is_empty() || index >= tracks.len() {
            return;
        }
        self.unshuffled_queue = tracks.clone();
        if self.shuffle {
            let mut q = tracks;
            let current = q.remove(index);
            let mut rng = rand::thread_rng();
            for i in (1..q.len()).rev() {
                let j = rng.gen_range(0..=i);
                q.swap(i, j);
            }
            q.insert(0, current);
            self.queue = q;
            self.queue_index = Some(0);
        } else {
            self.queue = tracks;
            self.queue_index = Some(index);
        }
        self.play_current_index(ctx);
    }

    fn play_current_index(&mut self, ctx: egui::Context) {
        self.play_current_index_inner(ctx, false);
    }

    fn play_current_index_inner(&mut self, ctx: egui::Context, preserve_same_track: bool) {
        let Some(idx) = self.queue_index else {
            return;
        };
        let Some(track) = self.queue.get(idx).cloned() else {
            return;
        };
        let same_track = preserve_same_track
            && self
                .current_track
                .as_ref()
                .map(|t| t.id.as_str())
                == Some(track.id.as_str());
        self.track_req_id = self.track_req_id.wrapping_add(1);
        let req_id = self.track_req_id;
        self.current_track = Some(track.clone());
        self.preparing_track = true;
        self.playback_error.clear();
        self.is_playing = false;
        self.duration = track.length;
        self.video_texture = None;
        if !same_track {
            self.position = Duration::ZERO;
            self.lyrics_state = LyricsState::Idle;
            self.last_active_lyric_line = None;
            self.selected_caption_idx = 0;
            self.active_caption_lines.clear();
            self.related_shelves = Arc::new(Vec::new());
            self.current_like = LikeStatus::Indifferent;
            self.sponsor_segments.clear();
            self.sponsor_skipped.clear();
            self.scrobbled_current = false;
            self.silence_since = None;
            self.seek_lock_until = None;
            self.track_started_epoch = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
        }

        if self.engine.is_none() {
            self.preparing_track = false;
            self.playback_error = self
                .engine_error
                .clone()
                .unwrap_or_else(|| "Motor de audio GStreamer no disponible.".into());
            return;
        }

        if !track.thumbnail.is_empty() {
            self.request_cover(&track.id, &track.thumbnail, true, ctx.clone());
        }

        if self.config.sponsorblock.enabled {
            let vid = track.id.clone();
            let cats = self.config.sponsorblock.categories.clone();
            let tx_sb = self.tx.clone();
            let ctx_sb = ctx.clone();
            self.rt.spawn(async move {
                if let Ok(segments) = sponsorblock::fetch_segments(&vid, &cats).await {
                    let _ = tx_sb.send(BgMsg::SponsorSegmentsLoaded {
                        video_id: vid,
                        segments,
                    });
                    ctx_sb.request_repaint();
                }
            });
        }

        let tx = self.tx.clone();
        let creds = self.active_creds();
        let next_id = self.queue.get(idx + 1).map(|t| t.id.clone());
        let itags = self.config.audio_quality.preferred_itags();
        let max_cache = self.config.cache_max_mb.max(32) * 1024 * 1024;
        let video_mode = self.config.video_mode;
        let proxy = self.config.proxy.clone();
        self.rt.spawn(async move {
            let result = stream::resolve_and_cache_full(
                &track.id,
                creds.as_ref(),
                itags,
                max_cache,
                video_mode,
                &proxy,
            )
            .await
            .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::TrackPrepared {
                req_id,
                track,
                result,
            });
            ctx.request_repaint();
            if let Some(nid) = next_id {
                let _ = stream::resolve_and_cache_full(
                    &nid,
                    creds.as_ref(),
                    itags,
                    max_cache,
                    false,
                    &proxy,
                )
                .await;
            }
        });
    }

    fn fetch_all_lyrics(&mut self, track: &Track, force_refresh: bool, ctx: &egui::Context) {
        self.lyrics_req_id = self.lyrics_req_id.wrapping_add(1);
        let req_id = self.lyrics_req_id;
        self.lyrics_state = LyricsState::Loading;
        self.last_active_lyric_line = None;

        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        let vid = track.id.clone();
        let title = track.title.clone();
        let artist = track.artist.clone();
        let dur = (!track.length.is_zero()).then_some(track.length.as_secs());
        let ctx_l = ctx.clone();

        self.rt.spawn(async move {
            let ytm_cand = match ytm.lyrics(&vid, creds.as_ref()).await {
                Ok(Some(page)) => {
                    let synced = page
                        .timed
                        .into_iter()
                        .map(|(t, l)| lyrics::LrcLine::simple(t, l))
                        .collect();
                    Some(LyricsCandidate {
                        provider: if page.source.is_empty() {
                            "YouTube Music".into()
                        } else {
                            format!("YouTube Music ({})", page.source)
                        },
                        title: title.clone(),
                        artist: artist.clone(),
                        synced,
                        plain: Some(page.text),
                    })
                }
                _ => None,
            };

            let cap_tracks: Vec<(String, String, String)> = stream::cached_caption_tracks(&vid)
                .into_iter()
                .map(|c| (c.base_url, c.language_code, c.name))
                .collect();

            let candidates = lyrics::fetch_all_candidates(
                &vid,
                &title,
                &artist,
                dur,
                ytm_cand,
                &cap_tracks,
                force_refresh,
            )
            .await;

            let _ = tx.send(BgMsg::LyricsCandidatesLoaded {
                req_id,
                video_id: vid,
                result: Ok(candidates),
            });
            ctx_l.request_repaint();
        });
    }

    fn fetch_related(&self, track: &Track, ctx: &egui::Context) {
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let vid = track.id.clone();
        let tx = self.tx.clone();
        let ctx_r = ctx.clone();
        self.rt.spawn(async move {
            if let Ok(shelves) = ytm.related_shelves(&vid, creds.as_ref()).await {
                let _ = tx.send(BgMsg::RelatedLoaded {
                    video_id: vid,
                    shelves,
                });
                ctx_r.request_repaint();
            }
        });
    }

    fn active_synced_lyrics(&self) -> Option<SyncedLyrics> {
        match &self.lyrics_state {
            LyricsState::Ready {
                candidates,
                selected,
            } => candidates.get(*selected).map(LyricsCandidate::to_synced),
            _ => None,
        }
    }

    fn next_track(&mut self, ctx: egui::Context) {
        if self.queue.is_empty() {
            return;
        }
        let next = match self.repeat {
            RepeatMode::One => self.queue_index,
            RepeatMode::All => Some(
                self.queue_index
                    .map(|i| (i + 1) % self.queue.len())
                    .unwrap_or(0),
            ),
            RepeatMode::Off => self
                .queue_index
                .and_then(|i| (i + 1 < self.queue.len()).then_some(i + 1)),
        };
        if let Some(idx) = next {
            self.queue_index = Some(idx);
            self.play_current_index(ctx);
        } else if self.config.autoplay_radio {
            if let Some(cur) = self.current_track.clone() {
                self.push_toast("Auto-radio: cargando pistas similares…");
                self.start_radio(cur.id, true, ctx);
            }
        } else if let Some(eng) = &self.engine {
            eng.stop();
            self.is_playing = false;
            self.push_discord_activity();
        }
    }

    fn prev_track(&mut self, ctx: egui::Context) {
        if self.position.as_secs() > 3 {
            self.sync_seek(Duration::ZERO);
            return;
        }
        if let Some(idx) = self.queue_index {
            if idx > 0 {
                self.queue_index = Some(idx - 1);
                self.play_current_index(ctx);
            }
        }
    }

    fn start_remote_server(&mut self, ctx: egui::Context) {
        if self.remote_handle.is_some() {
            return;
        }
        let port = self.config.remote_api_port;
        let allow_lan = self.config.remote_allow_lan || self.active_cast_device.is_some();
        let token = (!self.config.remote_api_token.trim().is_empty())
            .then(|| self.config.remote_api_token.clone());
        let cmd_tx = self.remote_cmd_tx.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = remote::start_remote_server(port, allow_lan, token, cmd_tx).await;
            let _ = tx.send(BgMsg::RemoteServerStarted(res));
            ctx.request_repaint();
        });
    }

    fn stop_remote_server(&mut self) {
        self.stop_tuna_server();
        if let Some(handle) = self.remote_handle.take() {
            self.rt.spawn(async move {
                handle.stop().await;
            });
            self.remote_status = "Detenido".into();
        }
    }

    fn start_tuna_server(&mut self, ctx: egui::Context) {
        if self.tuna_shutdown.is_some() {
            return;
        }
        let Some(ref handle) = self.remote_handle else {
            self.push_toast("Activa primero el Control Remoto para iniciar OBS Tuna");
            return;
        };
        let rx = handle.subscribe();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = remote::start_tuna_server(rx).await;
            let _ = tx.send(BgMsg::TunaServerStarted(res));
            ctx.request_repaint();
        });
    }

    fn stop_tuna_server(&mut self) {
        if let Some(tx) = self.tuna_shutdown.take() {
            let _ = tx.send(());
        }
    }

    fn scan_cast_devices(&mut self, ctx: egui::Context) {
        if self.cast_scanning {
            return;
        }
        self.cast_scanning = true;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = cast::discover_devices(Duration::from_secs(3)).await;
            let _ = tx.send(BgMsg::CastDevicesFound(res));
            ctx.request_repaint();
        });
    }

    fn connect_cast_device(&mut self, dev: CastDevice, ctx: egui::Context) {
        if self.remote_handle.as_ref().is_some_and(|h| !h.bound_lan) {
            self.stop_remote_server();
        }
        if self.remote_handle.is_none() {
            let prev = self.config.remote_allow_lan;
            self.config.remote_allow_lan = true;
            self.start_remote_server(ctx.clone());
            self.config.remote_allow_lan = prev;
        }
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            match CastSession::connect(&dev).await {
                Ok(sess) => {
                    let _ = tx.send(BgMsg::CastConnected(
                        dev,
                        Arc::new(tokio::sync::Mutex::new(sess)),
                    ));
                }
                Err(e) => {
                    let _ = tx.send(BgMsg::CastError(e));
                }
            }
            ctx.request_repaint();
        });
    }

    fn disconnect_cast(&mut self) {
        if let Some(stop) = self.cast_heartbeat_stop.take() {
            let _ = stop.send(());
        }
        if let Some(sess) = self.cast_session.take() {
            self.rt.spawn(async move {
                let mut guard = sess.lock().await;
                let _ = guard.stop().await;
            });
        }
        self.active_cast_device = None;
        self.push_toast("Chromecast desconectado");
    }

    fn cast_track(&mut self, track: &Track, ctx: egui::Context) {
        let Some(sess) = self.cast_session.clone() else {
            return;
        };
        let Some(port) = self.remote_handle.as_ref().map(|h| h.port) else {
            return;
        };
        let Some(ip) = remote::local_lan_ip() else {
            self.playback_error = "No se pudo determinar la IP LAN local para Chromecast.".into();
            return;
        };
        let media_url = format!("http://{ip}:{port}/api/v1/cast/media/{}", track.id);
        let title = track.title.clone();
        let artist = track.artist.clone();
        let thumb = (!track.thumbnail.is_empty()).then(|| track.thumbnail.clone());
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let mut guard = sess.lock().await;
            if let Err(e) = guard
                .load_media(&media_url, "audio/mp4", &title, &artist, thumb.as_deref())
                .await
            {
                let _ = tx.send(BgMsg::CastError(e));
                ctx.request_repaint();
            }
        });
    }

    fn notify_playing_now(&self, track: &Track) {
        if self.config.scrobbler.listenbrainz_enabled
            && !self.scrobble_secrets.listenbrainz_token.trim().is_empty()
        {
            let token = self.scrobble_secrets.listenbrainz_token.clone();
            let (artist, title, album, dur) = (
                track.artist.clone(),
                track.title.clone(),
                track.album.clone(),
                track.length.as_secs(),
            );
            self.rt.spawn(async move {
                let _ = scrobbler::listenbrainz_playing_now(&token, &artist, &title, &album, dur)
                    .await;
            });
        }
        if self.config.scrobbler.lastfm_enabled
            && !self.config.scrobbler.lastfm_api_key.trim().is_empty()
            && !self.scrobble_secrets.lastfm_session_key.trim().is_empty()
        {
            let api_key = self.config.scrobbler.lastfm_api_key.clone();
            let secret = self.scrobble_secrets.lastfm_api_secret.clone();
            let sk = self.scrobble_secrets.lastfm_session_key.clone();
            let (artist, title, album, dur) = (
                track.artist.clone(),
                track.title.clone(),
                track.album.clone(),
                track.length.as_secs(),
            );
            self.rt.spawn(async move {
                let _ = scrobbler::lastfm_update_now_playing(
                    &api_key, &secret, &sk, &artist, &title, &album, dur,
                )
                .await;
            });
        }
    }

    fn submit_scrobble(&mut self, track: &Track, ctx: egui::Context) {
        let ts = if self.track_started_epoch > 0 {
            self.track_started_epoch
        } else {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        };
        if self.config.scrobbler.listenbrainz_enabled
            && !self.scrobble_secrets.listenbrainz_token.trim().is_empty()
        {
            let token = self.scrobble_secrets.listenbrainz_token.clone();
            let (artist, title, album, dur) = (
                track.artist.clone(),
                track.title.clone(),
                track.album.clone(),
                self.duration.as_secs(),
            );
            let tx = self.tx.clone();
            let c = ctx.clone();
            self.rt.spawn(async move {
                if let Err(e) =
                    scrobbler::listenbrainz_scrobble(&token, &artist, &title, &album, dur, ts).await
                {
                    let _ = tx.send(BgMsg::Toast(format!("ListenBrainz: {e}")));
                    c.request_repaint();
                }
            });
        }
        if self.config.scrobbler.lastfm_enabled
            && !self.config.scrobbler.lastfm_api_key.trim().is_empty()
            && !self.scrobble_secrets.lastfm_session_key.trim().is_empty()
        {
            let api_key = self.config.scrobbler.lastfm_api_key.clone();
            let secret = self.scrobble_secrets.lastfm_api_secret.clone();
            let sk = self.scrobble_secrets.lastfm_session_key.clone();
            let (artist, title, album) = (
                track.artist.clone(),
                track.title.clone(),
                track.album.clone(),
            );
            let tx = self.tx.clone();
            self.rt.spawn(async move {
                if let Err(e) =
                    scrobbler::lastfm_scrobble(&api_key, &secret, &sk, &artist, &title, &album, ts)
                        .await
                {
                    let _ = tx.send(BgMsg::Toast(format!("Last.fm: {e}")));
                    ctx.request_repaint();
                }
            });
        }
    }

    fn toggle_play_pause(&mut self, ctx: &egui::Context) {
        if self.cast_session.is_some() {
            self.is_playing = !self.is_playing;
            self.sync_cast_paused(!self.is_playing);
            self.push_discord_activity();
            return;
        }
        let Some(eng) = &self.engine else {
            return;
        };
        if eng.is_playing() {
            eng.pause();
            self.is_playing = false;
            self.push_discord_activity();
        } else if eng.is_paused() {
            eng.resume();
            self.is_playing = true;
            self.push_discord_activity();
        } else if self.current_track.is_some() && !self.preparing_track {
            self.play_current_index(ctx.clone());
        }
    }

    fn request_cover(&mut self, id: &str, url: &str, set_ambient: bool, ctx: egui::Context) {
        if url.is_empty() || self.textures.contains_key(id) || self.loading_covers.contains(id) {
            return;
        }
        self.loading_covers.insert(id.to_string());
        let ytm = self.ytm.clone();
        let tx = self.tx.clone();
        let id = id.to_string();
        let url = url.to_string();
        self.rt.spawn(async move {
            let cache_path = stream::cache_dir().join("covers").join(format!(
                "{}.img",
                id.replace(['/', '\\', ':', ' '], "_")
            ));
            let bytes = if let Ok(disk) = tokio::fs::read(&cache_path).await {
                if disk.len() > 100 {
                    Some(disk)
                } else {
                    None
                }
            } else {
                None
            };
            let bytes = match bytes {
                Some(b) => Some(b),
                None => {
                    let fetched = ytm.thumbnail_bytes(&url).await;
                    if let Some(ref b) = fetched {
                        if let Some(parent) = cache_path.parent() {
                            let _ = tokio::fs::create_dir_all(parent).await;
                        }
                        let _ = tokio::fs::write(&cache_path, b).await;
                    }
                    fetched
                }
            };
            if let Some(bytes) = bytes {
                let _ = tx.send(BgMsg::CoverLoaded {
                    id,
                    bytes,
                    set_ambient,
                });
                ctx.request_repaint();
            }
        });
    }

    fn insert_texture_lru(&mut self, id: String, tex: TextureHandle) {
        self.texture_lru.retain(|k| k != &id);
        self.texture_lru.push_back(id.clone());
        self.textures.insert(id, tex);
        while self.textures.len() > MAX_GPU_TEXTURES {
            if let Some(oldest) = self.texture_lru.pop_front() {
                self.textures.remove(&oldest);
            } else {
                break;
            }
        }
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                BgMsg::AuthRestored {
                    tokens,
                    browser,
                    event,
                }
                | BgMsg::AuthFinished {
                    tokens,
                    browser,
                    event,
                } => {
                    let authed = matches!(event, AuthUiEvent::Succeeded(_));
                    self.tokens = tokens;
                    self.browser_session = browser;
                    self.auth_state = self.auth_state.clone().transition(event);
                    if authed {
                        self.load_home(ctx.clone());
                        self.load_library(ctx.clone());
                    }
                }
                BgMsg::HomeLoaded(res) => {
                    self.loading_page = false;
                    if let Ok((shelves, chips)) = res {
                        self.home_shelves = Arc::new(shelves);
                        self.home_mood_chips = chips;
                    }
                }
                BgMsg::HomeMoodLoaded(res) => {
                    self.loading_page = false;
                    if let Ok(shelves) = res {
                        self.home_shelves = Arc::new(shelves);
                    }
                }
                BgMsg::ExploreLoaded { tab, result } => {
                    self.loading_page = false;
                    if let Ok(shelves) = result {
                        let arc = Arc::new(shelves);
                        match tab {
                            ExploreTab::Overview => self.explore_shelves = arc,
                            ExploreTab::NewReleases => self.explore_new_releases = arc,
                            ExploreTab::Charts => self.explore_charts = arc,
                            ExploreTab::MoodsGenres => self.explore_cat_shelves = arc,
                        }
                    }
                }
                BgMsg::MoodCategoriesLoaded(res) => {
                    self.loading_page = false;
                    if let Ok(cats) = res {
                        self.explore_mood_cats = cats;
                    }
                }
                BgMsg::LibraryLoaded {
                    playlists,
                    albums,
                    artists,
                    likes,
                    history,
                } => {
                    self.loading_page = false;
                    if let Ok(p) = playlists {
                        self.library_playlists = Arc::new(p);
                    }
                    if let Ok(a) = albums {
                        self.library_albums = Arc::new(a);
                    }
                    if let Ok(ar) = artists {
                        self.library_artists = Arc::new(ar);
                    }
                    if let Ok(l) = likes {
                        self.library_likes = Arc::new(l.tracks);
                        self.library_likes_cont = l.continuation;
                    }
                    if let Ok(h) = history {
                        self.library_history = Arc::new(h.tracks);
                        self.library_history_cont = h.continuation;
                    }
                }
                BgMsg::LibraryLikesMore(Ok(page)) => {
                    let mut list = (*self.library_likes).clone();
                    list.extend(page.tracks);
                    self.library_likes = Arc::new(list);
                    self.library_likes_cont = page.continuation;
                }
                BgMsg::LibraryLikesMore(Err(_)) => {}
                BgMsg::LibraryHistoryMore(Ok(page)) => {
                    let mut list = (*self.library_history).clone();
                    list.extend(page.tracks);
                    self.library_history = Arc::new(list);
                    self.library_history_cont = page.continuation;
                }
                BgMsg::LibraryHistoryMore(Err(_)) => {}
                BgMsg::SearchFinished { req_id, result } => {
                    if req_id != self.search_req_id {
                        continue;
                    }
                    self.searching = false;
                    if let Ok(paged) = result {
                        self.search_shelves = Arc::new(paged.shelves);
                        self.search_continuation = paged.continuation;
                    }
                }
                BgMsg::SearchMoreFinished { req_id, result } => {
                    if req_id != self.search_req_id {
                        continue;
                    }
                    if let Ok(paged) = result {
                        let mut shelves = (*self.search_shelves).clone();
                        shelves.extend(paged.shelves);
                        self.search_shelves = Arc::new(shelves);
                        self.search_continuation = paged.continuation;
                    }
                }
                BgMsg::SearchSuggestionsLoaded(list) => {
                    self.search_suggestions = list;
                }
                BgMsg::PlaylistLoaded { req_id, result } => {
                    if req_id != self.playlist_req_id {
                        continue;
                    }
                    self.loading_page = false;
                    if let Ok(mut pl) = result {
                        if let Some(meta) = self.library_playlists.iter().find(|p| p.id == pl.id) {
                            if pl.title == "Playlist" || pl.title.is_empty() {
                                pl.title = meta.title.clone();
                            }
                            if pl.thumbnail.is_empty() {
                                pl.thumbnail = meta.thumbnail.clone();
                            }
                        }
                        self.current_playlist = Some(pl);
                    }
                }
                BgMsg::PlaylistMoreLoaded { req_id, result } => {
                    if req_id != self.playlist_req_id {
                        continue;
                    }
                    if let (Some(pl), Ok(page)) = (&mut self.current_playlist, result) {
                        pl.tracks.extend(page.tracks);
                        pl.continuation = page.continuation;
                    }
                }
                BgMsg::AlbumLoaded { req_id, result } => {
                    if req_id != self.album_req_id {
                        continue;
                    }
                    self.loading_page = false;
                    if let Ok(al) = result {
                        self.current_album = Some(al);
                    }
                }
                BgMsg::AlbumMoreLoaded { req_id, result } => {
                    if req_id != self.album_req_id {
                        continue;
                    }
                    if let (Some(al), Ok(page)) = (&mut self.current_album, result) {
                        al.tracks.extend(page.tracks);
                        al.continuation = page.continuation;
                    }
                }
                BgMsg::PlaylistCreated(res) => match res {
                    Ok(id) => {
                        self.push_toast("Playlist creada");
                        self.load_library(ctx.clone());
                        self.navigate(Route::Playlist(id), ctx);
                    }
                    Err(e) => self.push_toast(format!("Error creando playlist: {e}")),
                },
                BgMsg::AddedToPlaylist(res) => match res {
                    Ok(name) => self.push_toast(format!("Añadida a «{name}»")),
                    Err(e) => self.push_toast(format!("Error añadiendo pista: {e}")),
                },
                BgMsg::ArtistLoaded { req_id, result } => {
                    if req_id != self.artist_req_id {
                        continue;
                    }
                    self.loading_page = false;
                    if let Ok(ar) = result {
                        self.current_artist = Some(ar);
                    }
                }
                BgMsg::RelatedLoaded { video_id, shelves } => {
                    if self.current_track.as_ref().is_some_and(|t| t.id == video_id) {
                        self.related_shelves = Arc::new(shelves);
                    }
                }
                BgMsg::LyricsCandidatesLoaded {
                    req_id,
                    video_id,
                    result,
                } => {
                    if req_id != self.lyrics_req_id
                        || self.current_track.as_ref().is_some_and(|t| t.id != video_id)
                    {
                        continue;
                    }
                    match result {
                        Ok(cands) if cands.is_empty() => {
                            self.lyrics_state = LyricsState::NotFound;
                        }
                        Ok(cands) => {
                            self.lyrics_state = LyricsState::Ready {
                                candidates: cands,
                                selected: 0,
                            };
                            self.last_active_lyric_line = None;
                        }
                        Err(e) => self.lyrics_state = LyricsState::Error(e),
                    }
                }
                BgMsg::CaptionTrackLoaded { video_id, lines } => {
                    if self.current_track.as_ref().is_some_and(|t| t.id == video_id) {
                        self.active_caption_lines = lines;
                    }
                }
                BgMsg::SponsorSegmentsLoaded { video_id, segments } => {
                    if self.current_track.as_ref().is_some_and(|t| t.id == video_id) {
                        self.sponsor_segments = segments;
                    }
                }
                BgMsg::DownloadFinished(res) => match res {
                    Ok(path) => {
                        let name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("archivo");
                        self.push_toast(format!("Descargada: {name}"));
                    }
                    Err(e) => self.push_toast(format!("Descarga fallida: {e}")),
                },
                BgMsg::CastDevicesFound(Ok(devs)) => {
                    self.cast_scanning = false;
                    self.cast_devices = devs;
                }
                BgMsg::CastDevicesFound(Err(e)) => {
                    self.cast_scanning = false;
                    self.playback_error = format!("Chromecast mDNS: {e}");
                }
                BgMsg::CastConnected(dev, sess) => {
                    let dev_name = dev.name.clone();
                    self.active_cast_device = Some(dev);
                    let hb_tx = cast::spawn_cast_heartbeat(Arc::clone(&sess));
                    self.cast_heartbeat_stop = Some(hb_tx);
                    self.cast_session = Some(sess);
                    if let Some(eng) = &self.engine {
                        eng.pause();
                    }
                    self.push_toast(format!("Conectado a Chromecast: {dev_name}"));
                    self.sync_cast_volume();
                    if let Some(t) = self.current_track.clone() {
                        self.cast_track(&t, ctx.clone());
                    }
                }
                BgMsg::CastError(e) => {
                    self.playback_error = format!("Chromecast: {e}");
                }
                BgMsg::RemoteServerStarted(Ok(handle)) => {
                    let mode = if handle.bound_lan { "LAN" } else { "local" };
                    self.remote_status = format!("Activo en puerto {} ({mode})", handle.port);
                    self.remote_handle = Some(handle);
                    if self.config.tuna_obs_enabled {
                        self.start_tuna_server(ctx.clone());
                    }
                }
                BgMsg::RemoteServerStarted(Err(e)) => {
                    self.remote_status = e;
                }
                BgMsg::TunaServerStarted(Ok(stop_tx)) => {
                    self.tuna_shutdown = Some(stop_tx);
                    self.push_toast("Servidor OBS Tuna activo en 127.0.0.1:1608");
                }
                BgMsg::TunaServerStarted(Err(e)) => {
                    self.push_toast(e);
                }
                BgMsg::RatedSong(Ok(st)) => {
                    self.current_like = st;
                }
                BgMsg::RatedSong(Err(e)) => {
                    self.push_toast(format!("Valoración falló: {e}"));
                }
                BgMsg::WatchLoaded {
                    append_to_end,
                    result: Ok(tracks),
                } => {
                    if append_to_end {
                        let existing: HashSet<String> =
                            self.queue.iter().map(|t| t.id.clone()).collect();
                        let fresh: Vec<Track> = tracks
                            .into_iter()
                            .filter(|t| !existing.contains(&t.id))
                            .collect();
                        if !fresh.is_empty() {
                            let next_idx = self.queue.len();
                            self.queue.extend(fresh);
                            self.queue_index = Some(next_idx);
                            self.play_current_index(ctx.clone());
                        }
                    } else if let Some(cur) = &self.current_track {
                        let cid = cur.id.clone();
                        let mut rest: Vec<Track> =
                            tracks.into_iter().filter(|t| t.id != cid).collect();
                        if !rest.is_empty() {
                            if let Some(head) = self.queue.first().cloned() {
                                let mut full = vec![head];
                                full.append(&mut rest);
                                self.queue = full;
                                self.queue_index = Some(0);
                            }
                        }
                    }
                }
                BgMsg::WatchLoaded { result: Err(_), .. } => {}
                BgMsg::TrackPrepared {
                    req_id,
                    track,
                    result,
                } => {
                    // Descarta respuestas obsoletas si el usuario cambió de pista rápidamente
                    if req_id != self.track_req_id {
                        continue;
                    }
                    self.preparing_track = false;
                    match result {
                        Ok(path) => {
                            if self.cast_session.is_some() {
                                self.is_playing = true;
                                self.cast_track(&track, ctx.clone());
                                if let Some((pos, _)) = self.pending_resume_position.take() {
                                    self.sync_seek(pos);
                                }
                                self.push_discord_activity();
                                if matches!(self.lyrics_state, LyricsState::Idle) {
                                    self.fetch_all_lyrics(&track, false, ctx);
                                }
                                if self.related_shelves.is_empty() {
                                    self.fetch_related(&track, ctx);
                                }
                                continue;
                            }
                            if let Some(eng) = &self.engine {
                                eng.set_video_enabled(self.config.video_mode);
                                match eng.play_file(&path) {
                                    Ok(()) => {
                                        self.playback_error.clear();
                                        self.is_playing = true;
                                        self.pending_rate_reapply =
                                            (self.config.playback_rate - 1.0).abs() > 0.01;
                                        self.apply_effective_volume(1.0);
                                        if let Some((pos, _)) = self.pending_resume_position {
                                            self.pending_resume_position =
                                                Some((pos, Instant::now()));
                                            self.seek_lock_until = Some(
                                                Instant::now() + Duration::from_millis(900),
                                            );
                                        }
                                        self.media_handle.send(MediaFeed::Track {
                                            id: track.id.clone(),
                                            title: track.title.clone(),
                                            artist: track.artist.clone(),
                                            album: track.album.clone(),
                                            art: track.thumbnail.clone(),
                                            length_micros: track.length.as_micros() as i64,
                                        });
                                        self.push_discord_activity();
                                        self.notify_playing_now(&track);
                                        if self.config.desktop_notifications {
                                            platform::send_desktop_notification(
                                                &track.title,
                                                &track.artist,
                                            );
                                        }
                                        self.save_playback_session();
                                        if (self.expanded_player
                                            || (self.show_queue
                                                && self.drawer_tab == DrawerTab::Lyrics))
                                            && matches!(self.lyrics_state, LyricsState::Idle)
                                        {
                                            self.fetch_all_lyrics(&track, false, ctx);
                                        }
                                        if self.expanded_player && self.related_shelves.is_empty() {
                                            self.fetch_related(&track, ctx);
                                        }
                                    }
                                    Err(e) => self.playback_error = e.to_string(),
                                }
                            }
                        }
                        Err(e) => self.playback_error = e,
                    }
                }
                BgMsg::CoverLoaded {
                    id,
                    bytes,
                    set_ambient,
                } => {
                    self.loading_covers.remove(&id);
                    if set_ambient {
                        self.ambient = theme::extract_ambient_color(&bytes);
                    }
                    if let Ok(img) = image::load_from_memory(&bytes) {
                        let rgba = img.to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let color_img = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                        let tex = ctx.load_texture(
                            format!("cover_{id}"),
                            color_img,
                            TextureOptions::LINEAR,
                        );
                        self.insert_texture_lru(id, tex);
                    }
                }
                BgMsg::Toast(msg) => self.push_toast(msg),
            }
        }

        // Autocomplete de búsqueda con debounce
        let q_trim = self.query.trim().to_string();
        if q_trim.len() >= 2
            && q_trim != self.last_suggested_query
            && self.last_query_edit.elapsed() >= Duration::from_millis(260)
            && ctx.wants_keyboard_input()
        {
            self.last_suggested_query = q_trim.clone();
            let ytm = self.ytm.clone();
            let creds = self.active_creds();
            let tx = self.tx.clone();
            let c = ctx.clone();
            self.rt.spawn(async move {
                if let Ok(list) = ytm.search_suggestions(&q_trim, creds.as_ref()).await {
                    let _ = tx.send(BgMsg::SearchSuggestionsLoaded(list));
                    c.request_repaint();
                }
            });
        }

        for cmd in self.media_handle.poll() {
            match cmd {
                MediaCommand::Toggle => self.toggle_play_pause(ctx),
                MediaCommand::Play => {
                    if self.cast_session.is_some() {
                        self.is_playing = true;
                        self.sync_cast_paused(false);
                    } else if let Some(eng) = &self.engine {
                        eng.resume();
                        self.is_playing = true;
                    }
                    self.push_discord_activity();
                }
                MediaCommand::Pause => {
                    if self.cast_session.is_some() {
                        self.is_playing = false;
                        self.sync_cast_paused(true);
                    } else if let Some(eng) = &self.engine {
                        eng.pause();
                        self.is_playing = false;
                    }
                    self.push_discord_activity();
                }
                MediaCommand::Next => self.next_track(ctx.clone()),
                MediaCommand::Previous => self.prev_track(ctx.clone()),
                MediaCommand::Stop => {
                    if let Some(eng) = &self.engine {
                        eng.stop();
                    }
                    self.is_playing = false;
                    self.push_discord_activity();
                }
                MediaCommand::SeekToMicros(m) => {
                    self.sync_seek(Duration::from_micros(m.max(0) as u64));
                }
                MediaCommand::SeekByMicros(d) => {
                    let target = if d >= 0 {
                        self.position.saturating_add(Duration::from_micros(d as u64))
                    } else {
                        self.position
                            .saturating_sub(Duration::from_micros((-d) as u64))
                    };
                    self.sync_seek(target);
                }
                MediaCommand::Volume(v) => {
                    self.volume = v.clamp(0.0, 1.0);
                    self.apply_effective_volume(1.0);
                    self.sync_cast_volume();
                }
            }
        }

        let mut eos = false;
        let mut rms_sample = None;
        let mut spectrum_sample = None;
        let mut device_err = None;
        if let Some(eng) = &self.engine {
            if self.cast_session.is_none() {
                let now = Instant::now();
                if let Some((resume_pos, started_at)) = self.pending_resume_position {
                    if !self.preparing_track && eng.is_playing() && eng.duration().is_some() {
                        if eng.seek(resume_pos) {
                            self.pending_resume_position = None;
                            self.position = resume_pos;
                            self.seek_lock_until = Some(now + Duration::from_millis(600));
                        }
                    } else if started_at.elapsed() > Duration::from_secs(8) {
                        self.pending_resume_position = None;
                    }
                }
                if should_accept_engine_position(
                    self.pending_resume_position.is_some(),
                    self.seek_lock_until,
                    now,
                ) {
                    if let Some(pos) = eng.position() {
                        self.position = pos;
                    }
                }
                if let Some(dur) = eng.duration() {
                    self.duration = dur;
                }
                if !self.preparing_track && (eng.is_playing() || eng.is_paused()) {
                    self.is_playing = eng.is_playing();
                }
                if self.pending_rate_reapply && eng.is_playing() && self.position.as_millis() > 150
                {
                    eng.reapply_playback_rate();
                    self.pending_rate_reapply = false;
                }
                if self.config.video_mode
                    && (self.expanded_player || self.is_fullscreen)
                    && self.is_playing
                {
                    if let Some(frame) = eng.pull_video_frame() {
                        let img = ColorImage::from_rgba_unmultiplied(
                            [frame.width, frame.height],
                            &frame.rgba,
                        );
                        if let Some(tex) = &mut self.video_texture {
                            tex.set(img, TextureOptions::LINEAR);
                        } else {
                            self.video_texture = Some(ctx.load_texture(
                                "eigen_video_frame",
                                img,
                                TextureOptions::LINEAR,
                            ));
                        }
                    }
                }
            }
            if let Ok(events) = eng.poll_bus() {
                eos = events.eos;
                rms_sample = events.rms_db;
                spectrum_sample = events.spectrum;
                device_err = events.device_error;
            }
        }

        if let Some(err) = device_err {
            if let Some(eng) = &self.engine {
                eng.pause();
            }
            self.is_playing = false;
            self.push_toast(format!("Salida de audio interrumpida: {err}"));
        }

        if let Some(bins) = spectrum_sample {
            self.visualizer.push_spectrum(&bins);
        } else if !self.is_playing {
            self.visualizer.decay();
        }

        // Crossfade / fade suave
        if self.cast_session.is_none() && self.config.crossfade_secs > 0.1 && self.is_playing {
            let dur = self.duration.as_secs_f32();
            let pos = self.position.as_secs_f32();
            let fade = self.config.crossfade_secs;
            let rem = dur - pos;
            let factor = if dur > fade * 2.0 && rem >= 0.0 && rem < fade {
                (rem / fade).clamp(0.0, 1.0) as f64
            } else if pos < fade.min(2.0) {
                (pos / fade.min(2.0)).clamp(0.0, 1.0) as f64
            } else {
                1.0
            };
            self.apply_effective_volume(factor);
        }

        // Saltar silencios
        if self.cast_session.is_none() && self.config.skip_silences && self.is_playing {
            if let Some(rms) = rms_sample {
                let rem = self.duration.saturating_sub(self.position);
                if self.position > Duration::from_secs(1)
                    && rem > Duration::from_secs(2)
                    && rms < self.config.silence_threshold_db
                {
                    let start = *self.silence_since.get_or_insert_with(Instant::now);
                    if start.elapsed() >= Duration::from_millis(600)
                        && self.last_silence_skip.elapsed() >= Duration::from_millis(1200)
                    {
                        self.sync_seek(self.position + Duration::from_secs(2));
                        self.last_silence_skip = Instant::now();
                        self.silence_since = None;
                    }
                } else {
                    self.silence_since = None;
                }
            }
        }

        // SponsorBlock auto-skip
        if self.config.sponsorblock.enabled && self.is_playing && !self.sponsor_segments.is_empty() {
            let pos_secs = self.position.as_secs_f64();
            if let Some(seg) =
                sponsorblock::active_segment(&self.sponsor_segments, pos_secs, &self.sponsor_skipped)
                    .cloned()
            {
                self.sponsor_skipped.insert(seg.uuid.clone());
                self.sync_seek(Duration::from_secs_f64(seg.end_secs));
                self.push_toast(format!(
                    "SponsorBlock saltó: {}",
                    sponsorblock::category_label(&seg.category)
                ));
            }
        }

        // Scrobbler automático
        if self.is_playing && !self.scrobbled_current {
            let pos = self.position.as_secs_f64();
            let dur = self.duration.as_secs_f64();
            if scrobbler::should_scrobble(pos, dur, self.config.scrobbler.scrobble_percent) {
                self.scrobbled_current = true;
                if let Some(t) = self.current_track.clone() {
                    self.submit_scrobble(&t, ctx.clone());
                }
            }
        }

        // Temporizador de apagado
        if let Some(deadline) = self.sleep_timer_until {
            if Instant::now() >= deadline {
                self.sleep_timer_until = None;
                if let Some(eng) = &self.engine {
                    eng.pause();
                }
                self.is_playing = false;
                self.push_discord_activity();
                self.push_toast("Temporizador de apagado: reproducción pausada");
            }
        }

        if eos {
            if self.sleep_end_of_track {
                self.sleep_end_of_track = false;
                if let Some(eng) = &self.engine {
                    eng.pause();
                }
                self.is_playing = false;
                self.push_discord_activity();
                self.push_toast("Temporizador: pausa al finalizar pista");
            } else {
                self.next_track(ctx.clone());
            }
        }

        if self.last_mem_poll.elapsed() >= Duration::from_secs(3) {
            self.last_mem_poll = Instant::now();
            self.ram_mb = platform::process_ram_mb();
        }
        if self.last_session_save.elapsed() >= Duration::from_secs(15) && self.is_playing {
            self.last_session_save = Instant::now();
            self.save_playback_session();
        }
        if self.last_media_poll.elapsed() >= Duration::from_millis(500) {
            self.last_media_poll = Instant::now();
            self.media_handle.send(MediaFeed::Status(self.is_playing));
            self.media_handle
                .send(MediaFeed::PositionMicros(self.position.as_micros() as i64));
        }

        // Comandos remotos API v1 / WebSocket
        let mut remote_cmds = Vec::new();
        while let Ok(cmd) = self.remote_cmd_rx.try_recv() {
            remote_cmds.push(cmd);
        }
        for cmd in remote_cmds {
            match cmd {
                RemoteCommand::TogglePlay => self.toggle_play_pause(ctx),
                RemoteCommand::Play => {
                    if self.cast_session.is_some() {
                        self.is_playing = true;
                        self.sync_cast_paused(false);
                    } else if let Some(eng) = &self.engine {
                        eng.resume();
                        self.is_playing = true;
                    }
                    self.push_discord_activity();
                }
                RemoteCommand::Pause => {
                    if self.cast_session.is_some() {
                        self.is_playing = false;
                        self.sync_cast_paused(true);
                    } else if let Some(eng) = &self.engine {
                        eng.pause();
                        self.is_playing = false;
                    }
                    self.push_discord_activity();
                }
                RemoteCommand::Next => self.next_track(ctx.clone()),
                RemoteCommand::Previous => self.prev_track(ctx.clone()),
                RemoteCommand::Seek(secs) => {
                    self.sync_seek(Duration::from_secs_f64(secs.max(0.0)));
                }
                RemoteCommand::GoBack(secs) => {
                    self.sync_seek(self.position.saturating_sub(Duration::from_secs_f64(secs)));
                }
                RemoteCommand::GoForward(secs) => {
                    self.sync_seek(self.position.saturating_add(Duration::from_secs_f64(secs)));
                }
                RemoteCommand::SetVolume(v) => {
                    self.volume = v.clamp(0.0, 1.0) as f64;
                    self.muted = v <= 0.0;
                    self.apply_effective_volume(1.0);
                    self.sync_cast_volume();
                }
                RemoteCommand::ToggleMute => {
                    self.muted = !self.muted;
                    self.apply_effective_volume(1.0);
                    self.sync_cast_volume();
                }
                RemoteCommand::Like => self.rate_current_song(LikeStatus::Like, ctx.clone()),
                RemoteCommand::Dislike => self.rate_current_song(LikeStatus::Dislike, ctx.clone()),
                RemoteCommand::ToggleShuffle => self.toggle_shuffle(),
                RemoteCommand::CycleRepeat => {
                    self.repeat = match self.repeat {
                        RepeatMode::Off => RepeatMode::All,
                        RepeatMode::All => RepeatMode::One,
                        RepeatMode::One => RepeatMode::Off,
                    };
                }
                RemoteCommand::PlayIndex(idx) => {
                    if idx < self.queue.len() {
                        self.queue_index = Some(idx);
                        self.play_current_index(ctx.clone());
                    }
                }
                RemoteCommand::SetRate(rate) => {
                    self.config.playback_rate = rate.clamp(0.5, 2.0);
                    if let Some(eng) = &self.engine {
                        eng.set_playback_rate(self.config.playback_rate);
                    }
                    let _ = config::save_config(&self.config);
                }
            }
        }

        // Throttleado de RemoteServerHandle::update_state (en cambios reales o >= 1 s)
        if let Some(ref handle) = self.remote_handle {
            let cur_id = self
                .current_track
                .as_ref()
                .map(|t| t.id.as_str())
                .unwrap_or("");
            let sig = format!(
                "{cur_id}|{}|{}|{}|{:?}|{}|{}",
                self.is_playing,
                self.muted,
                (self.volume * 100.0).round() as u8,
                self.current_like,
                self.repeat.as_str(),
                self.queue.len()
            );
            if sig != self.last_remote_sig || self.last_remote_push.elapsed() >= Duration::from_secs(1)
            {
                self.last_remote_sig = sig;
                self.last_remote_push = Instant::now();
                let cur = self.current_track.as_ref();
                let synced = self.active_synced_lyrics();
                handle.update_state(RemotePlaybackState {
                    title: cur.map(|t| t.title.clone()).unwrap_or_default(),
                    artist: cur.map(|t| t.artist.clone()).unwrap_or_default(),
                    album: cur.map(|t| t.album.clone()).unwrap_or_default(),
                    video_id: cur.map(|t| t.id.clone()).unwrap_or_default(),
                    image_src: cur.map(|t| t.thumbnail.clone()),
                    elapsed_seconds: self.position.as_secs_f64(),
                    song_duration: self.duration.as_secs_f64(),
                    is_paused: !self.is_playing,
                    is_muted: self.muted,
                    volume: (self.volume * 100.0).round() as u8,
                    like_status: match self.current_like {
                        LikeStatus::Like => "LIKE",
                        LikeStatus::Dislike => "DISLIKE",
                        LikeStatus::Indifferent => "INDIFFERENT",
                    }
                    .into(),
                    repeat_mode: self.repeat.as_str().into(),
                    shuffle: self.shuffle,
                    playback_rate: self.config.playback_rate,
                    lyrics_synced: synced
                        .as_ref()
                        .map(|s| {
                            s.lines
                                .iter()
                                .map(|l| RemoteLrcLine {
                                    time_secs: l.time_secs,
                                    text: l.text.clone(),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    lyrics_plain: synced.and_then(|s| s.plain),
                    queue: self
                        .queue
                        .iter()
                        .map(|t| RemoteQueueItem {
                            video_id: t.id.clone(),
                            title: t.title.clone(),
                            artist: t.artist.clone(),
                        })
                        .collect(),
                });
            }
        }

        // Limpiar toasts caducados
        self.toasts
            .retain(|(_, ts)| ts.elapsed() < Duration::from_secs(4));

        // Transición suave de AmbientColor estilo album-color-theme
        if self.config.album_color_theme {
            if let Some(target) = self.ambient {
                let cur = self.ambient_lerp.get_or_insert(target);
                let diff = (target.r - cur.r).abs()
                    + (target.g - cur.g).abs()
                    + (target.b - cur.b).abs();
                if diff > 0.005 {
                    let a = 0.14_f32;
                    cur.r += (target.r - cur.r) * a;
                    cur.g += (target.g - cur.g) * a;
                    cur.b += (target.b - cur.b) * a;
                    ctx.request_repaint();
                } else {
                    *cur = target;
                }
            }
        } else {
            self.ambient_lerp = None;
        }

        if self.is_playing
            || self.preparing_track
            || !self.toasts.is_empty()
            || matches!(
                self.auth_state,
                AuthUiState::AwaitingBrowser | AuthUiState::LoadingSession
            )
        {
            let ms = if self.is_playing && (self.config.video_mode && self.expanded_player) {
                33
            } else if self.is_playing && self.config.visualizer_enabled {
                60
            } else {
                200
            };
            ctx.request_repaint_after(Duration::from_millis(ms));
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let mut toggle_mini = false;
        let mut close_overlays = false;
        let mut nav_back = false;
        let mut nav_fwd = false;
        ctx.input(|i| {
            if i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(Key::M) {
                toggle_mini = true;
            }
            if i.key_pressed(Key::Escape) {
                close_overlays = true;
            }
            if i.modifiers.alt && i.key_pressed(Key::ArrowLeft) {
                nav_back = true;
            }
            if i.modifiers.alt && i.key_pressed(Key::ArrowRight) {
                nav_fwd = true;
            }
        });
        if toggle_mini {
            self.toggle_mini_player(ctx);
            return;
        }
        if nav_back {
            self.go_back(ctx);
            return;
        }
        if nav_fwd {
            self.go_forward(ctx);
            return;
        }
        if close_overlays {
            if self.is_fullscreen {
                self.is_fullscreen = false;
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
            }
            self.expanded_player = false;
            self.show_cast_popup = false;
            self.show_sleep_popup = false;
            self.show_create_playlist = false;
            self.playlist_picker_track = None;
            self.search_suggestions.clear();
        }
        if ctx.wants_keyboard_input() {
            return;
        }
        let actions = ctx.input(|i| {
            (
                i.key_pressed(Key::Space) || i.key_pressed(Key::K),
                i.key_pressed(Key::N),
                i.key_pressed(Key::P),
                i.key_pressed(Key::M),
                i.key_pressed(Key::S),
                i.key_pressed(Key::R),
                i.key_pressed(Key::F),
                i.key_pressed(Key::Q),
                i.key_pressed(Key::J) || i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::L) || i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                (i.modifiers.ctrl && i.key_pressed(Key::K)) || i.key_pressed(Key::Slash),
            )
        });
        if actions.0 {
            self.toggle_play_pause(ctx);
        }
        if actions.1 {
            self.next_track(ctx.clone());
        }
        if actions.2 {
            self.prev_track(ctx.clone());
        }
        if actions.3 {
            self.muted = !self.muted;
            self.apply_effective_volume(1.0);
            self.sync_cast_volume();
        }
        if actions.4 {
            self.toggle_shuffle();
        }
        if actions.5 {
            self.repeat = match self.repeat {
                RepeatMode::Off => RepeatMode::All,
                RepeatMode::All => RepeatMode::One,
                RepeatMode::One => RepeatMode::Off,
            };
        }
        if actions.6 {
            self.expanded_player = !self.expanded_player;
            if self.expanded_player {
                if let Some(t) = self.current_track.clone() {
                    if matches!(self.lyrics_state, LyricsState::Idle) {
                        self.fetch_all_lyrics(&t, false, ctx);
                    }
                    if self.related_shelves.is_empty() {
                        self.fetch_related(&t, ctx);
                    }
                }
            }
        }
        if actions.7 {
            self.show_queue = !self.show_queue;
        }
        if actions.8 {
            self.sync_seek(self.position.saturating_sub(Duration::from_secs(10)));
        }
        if actions.9 {
            self.sync_seek(self.position.saturating_add(Duration::from_secs(10)));
        }
        if actions.10 {
            self.volume = (self.volume + 0.05).clamp(0.0, 1.0);
            self.muted = false;
            self.apply_effective_volume(1.0);
            self.sync_cast_volume();
        }
        if actions.11 {
            self.volume = (self.volume - 0.05).clamp(0.0, 1.0);
            self.apply_effective_volume(1.0);
            self.sync_cast_volume();
        }
        if actions.12 {
            self.focus_search = true;
        }
    }
}

impl eframe::App for PearRustApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.devtools.begin_frame(ctx);
        self.devtools.handle_shortcuts(ctx);
        self.poll_background(ctx);
        self.handle_shortcuts(ctx);

        let moved = ctx.input(|i| i.pointer.delta().length_sq() > 0.5 || i.pointer.any_pressed());
        if moved {
            self.last_mouse_move = Instant::now();
        }
        egui_devtools::track_rect(
            ctx,
            "root",
            "app_root",
            None,
            ctx.screen_rect(),
            [0.0; 4],
            [0.0; 4],
            &format!("route={:?}", self.route),
        );

        // Guardar métricas de ventana para persistencia en on_exit
        if !self.mini_player {
            ctx.input(|i| {
                let vp = i.viewport();
                self.config.window_maximized = vp.maximized.unwrap_or(self.config.window_maximized);
                if !self.config.window_maximized {
                    if let Some(rect) = vp.inner_rect {
                        self.config.window_size = [rect.width(), rect.height()];
                    }
                    if let Some(rect) = vp.outer_rect {
                        self.config.window_pos = Some([rect.left(), rect.top()]);
                    }
                }
            });
            let win_w = ctx.screen_rect().width();
            if win_w < 900.0 {
                self.show_sidebar = false;
            } else if !self.user_hid_sidebar {
                self.show_sidebar = true;
            }
        }

        if self.mini_player {
            let total = self.duration.as_secs_f32().max(1.0);
            let frac = (self.position.as_secs_f32() / total).clamp(0.0, 1.0);
            let cur_id = self.current_track.as_ref().map(|t| t.id.clone());
            let title = self
                .current_track
                .as_ref()
                .map(|t| t.title.clone())
                .unwrap_or_default();
            let artist = self
                .current_track
                .as_ref()
                .map(|t| t.artist.clone())
                .unwrap_or_default();
            let tex = cur_id.as_deref().and_then(|id| self.textures.get(id));
            let act = mini_player::render_mini_player(
                ctx,
                self.palette,
                cur_id.as_deref(),
                &title,
                &artist,
                tex,
                self.is_playing,
                self.current_like,
                frac,
            );
            if act.toggle_play {
                self.toggle_play_pause(ctx);
            }
            if act.next {
                self.next_track(ctx.clone());
            }
            if act.prev {
                self.prev_track(ctx.clone());
            }
            if act.toggle_like {
                let next_st = if self.current_like == LikeStatus::Like {
                    LikeStatus::Indifferent
                } else {
                    LikeStatus::Like
                };
                self.rate_current_song(next_st, ctx.clone());
            }
            if let Some(f) = act.seek_frac {
                self.sync_seek(Duration::from_secs_f32(f * total));
            }
            if act.exit_mini {
                self.toggle_mini_player(ctx);
            }
            self.devtools.show(ctx);
            return;
        }

        if self.is_fullscreen && self.config.video_mode && self.expanded_player {
            self.render_video_fullscreen(ctx);
            self.render_toasts(ctx);
            self.devtools.show(ctx);
            return;
        }

        self.render_top_bar(ctx);
        self.render_player_bar(ctx);
        if self.show_sidebar {
            self.render_sidebar(ctx);
        }
        if self.show_queue && !self.expanded_player {
            self.render_queue_drawer(ctx);
        }
        self.render_central(ctx);
        self.render_modals(ctx);
        self.render_toasts(ctx);
        self.devtools.show(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.config.volume = self.volume as f32;
        self.config.shuffle = self.shuffle;
        let _ = config::save_config(&self.config);
        self.save_playback_session();
        if let Some(eng) = &self.engine {
            eng.stop();
        }
        self.stop_remote_server();
        self.disconnect_cast();
    }
}

impl PearRustApp {
    fn render_top_bar(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        let bg = self
            .ambient_lerp
            .filter(|_| self.config.album_color_theme)
            .map(|a| a.surface_tint_over(pal.bg))
            .unwrap_or(pal.bg);
        let mut search_bar_rect = None;
        let mut search_focused = false;
        let search_id = egui::Id::new("top_bar_search_input");
        let is_search_focused_prev = ctx.memory(|m| m.has_focus(search_id));
        egui::TopBottomPanel::top("top_bar")
            .exact_height(56.0)
            .frame(
                Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), 238))
                    .stroke(Stroke::NONE)
                    .inner_margin(Margin::symmetric(16.0, 0.0)),
            )
            .show(ctx, |ui| {
                egui_devtools::track_rect(
                    ctx,
                    "top_bar",
                    "top_bar",
                    Some("root"),
                    ui.max_rect(),
                    [16.0, 16.0, 8.0, 8.0],
                    [0.0; 4],
                    "role=navigation",
                );
                ui.horizontal_centered(|ui| {
                    if icons::icon_button(ui, Icon::Menu, 17.0, pal.text_secondary, true)
                        .on_hover_text("Mostrar/ocultar menú")
                        .clicked()
                    {
                        self.show_sidebar = !self.show_sidebar;
                        self.user_hid_sidebar = !self.show_sidebar;
                    }
                    icons::ytm_brand_badge(ui);
                    ui.label(RichText::new("Eigen").size(17.5).strong());
                    ui.add_space(6.0);
                    ui.add_enabled_ui(!self.history_back.is_empty(), |ui| {
                        if icons::icon_button(ui, Icon::Back, 15.0, pal.text_secondary, true)
                            .on_hover_text("Atrás (Alt+←)")
                            .clicked()
                        {
                            self.go_back(ctx);
                        }
                    });
                    ui.add_enabled_ui(!self.history_forward.is_empty(), |ui| {
                        if icons::icon_button(ui, Icon::Forward, 15.0, pal.text_secondary, true)
                            .on_hover_text("Adelante (Alt+→)")
                            .clicked()
                        {
                            self.go_forward(ctx);
                        }
                    });
                    ui.add_space(10.0);

                    let search_w = (ui.available_width() * 0.42).clamp(200.0, 420.0);
                    let stroke_col = if is_search_focused_prev {
                        Color32::from_white_alpha(86)
                    } else {
                        pal.hairline
                    };
                    let bar_frame = Frame::none()
                        .fill(pal.pill)
                        .stroke(Stroke::new(1.0_f32, stroke_col))
                        .rounding(Rounding::same(17.0))
                        .inner_margin(Margin::symmetric(12.0, 5.0))
                        .show(ui, |ui| {
                            ui.horizontal_centered(|ui| {
                                let (ic_rect, _) =
                                    ui.allocate_exact_size(vec2(16.0, 22.0), Sense::hover());
                                icons::draw_icon(
                                    ui.painter(),
                                    Rect::from_center_size(ic_rect.center(), vec2(14.0, 14.0)),
                                    Icon::Search,
                                    pal.text_muted,
                                );
                                ui.add_space(6.0);
                                let resp = ui.add_sized(
                                    [search_w - 46.0, 22.0],
                                    egui::TextEdit::singleline(&mut self.query)
                                        .id(search_id)
                                        .frame(false)
                                        .hint_text("Buscar canciones, álbumes, artistas..."),
                                );
                                search_focused = resp.has_focus();
                                if resp.changed() {
                                    self.last_query_edit = Instant::now();
                                    if self.query.trim().is_empty() {
                                        self.search_suggestions.clear();
                                    }
                                }
                                if self.focus_search {
                                    resp.request_focus();
                                    self.focus_search = false;
                                }
                                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                    self.run_search(ctx.clone());
                                }
                            });
                        });
                    search_bar_rect = Some(bar_frame.response.rect);

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (label, fill, fg) = match &self.auth_state {
                            AuthUiState::Authenticated(p) => (
                                p.given_name
                                    .as_deref()
                                    .or(p.name.as_deref())
                                    .unwrap_or("Cuenta")
                                    .to_string(),
                                pal.pill,
                                pal.text_primary,
                            ),
                            AuthUiState::AwaitingBrowser => {
                                ("Conectando…".into(), pal.google_blue, Color32::WHITE)
                            }
                            _ => ("Acceder".into(), Color32::WHITE, Color32::BLACK),
                        };
                        if ui
                            .add(
                                Button::new(RichText::new(label).size(12.5).color(fg).strong())
                                    .fill(fill)
                                    .min_size(vec2(0.0, 30.0))
                                    .rounding(Rounding::same(15.0)),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.navigate(Route::Account, ctx);
                        }

                        if let Some(mb) = self.ram_mb {
                            Frame::none()
                                .fill(pal.surface)
                                .rounding(Rounding::same(13.0))
                                .inner_margin(Margin::symmetric(10.0, 5.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!("{mb:.1} MB"))
                                            .size(11.0)
                                            .color(pal.text_muted),
                                    );
                                });
                        }
                    });
                });
            });

        // Desplegable de sugerencias en vivo o búsquedas recientes
        if search_focused {
            let items: Vec<String> = if !self.search_suggestions.is_empty() {
                self.search_suggestions.iter().take(6).cloned().collect()
            } else if self.query.trim().is_empty() {
                self.config.recent_searches.iter().take(6).cloned().collect()
            } else {
                Vec::new()
            };
            if !items.is_empty() {
                if let Some(rect) = search_bar_rect {
                    egui::Area::new(egui::Id::new("search_suggestions_popup"))
                        .fixed_pos(pos2(rect.left(), rect.bottom() + 4.0))
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            Frame::none()
                                .fill(pal.surface)
                                .stroke(Stroke::new(1.0_f32, pal.hairline))
                                .rounding(Rounding::same(12.0))
                                .inner_margin(Margin::same(6.0))
                                .show(ui, |ui| {
                                    ui.set_width(rect.width());
                                    if self.query.trim().is_empty() {
                                        ui.label(
                                            RichText::new("Búsquedas recientes")
                                                .size(11.0)
                                                .color(pal.text_muted),
                                        );
                                    }
                                    for sug in items {
                                        if ui
                                            .add_sized(
                                                [ui.available_width(), 28.0],
                                                Button::new(RichText::new(&sug).size(13.0))
                                                    .fill(Color32::TRANSPARENT),
                                            )
                                            .clicked()
                                        {
                                            self.query = sug;
                                            self.run_search(ctx.clone());
                                        }
                                    }
                                });
                        });
                }
            }
        }
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        egui::SidePanel::left("sidebar")
            .resizable(false)
            .default_width(220.0)
            .frame(
                Frame::none()
                    .fill(pal.sidebar)
                    .stroke(Stroke::new(1.0_f32, pal.hairline))
                    .inner_margin(Margin::same(12.0)),
            )
            .show(ctx, |ui| {
                egui_devtools::track_rect(
                    ctx,
                    "sidebar",
                    "sidebar",
                    Some("root"),
                    ui.max_rect(),
                    [12.0; 4],
                    [0.0; 4],
                    "role=sidebar",
                );
                let nav_items = [
                    (Icon::Home, "Inicio", Route::Home),
                    (Icon::Explore, "Explorar", Route::Explore),
                    (Icon::Library, "Biblioteca", Route::Library),
                    (Icon::History, "Historial", Route::History),
                    (Icon::Equalizer, "Ecualizador", Route::Equalizer),
                    (Icon::Plugins, "Plugins", Route::Plugins),
                    (Icon::Settings, "Ajustes", Route::Settings),
                    (Icon::User, "Cuenta", Route::Account),
                ];
                for (icon, label, target) in nav_items {
                    let active = self.route == target;
                    let fill = if active {
                        pal.pill
                    } else {
                        Color32::TRANSPARENT
                    };
                    let text_col = if active {
                        pal.text_primary
                    } else {
                        pal.text_secondary
                    };
                    let resp = Frame::none()
                        .fill(fill)
                        .rounding(Rounding::same(8.0))
                        .inner_margin(Margin::symmetric(10.0, 7.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                icons::draw_icon(
                                    ui.painter(),
                                    Rect::from_center_size(
                                        ui.cursor().min + vec2(9.0, 9.0),
                                        vec2(16.0, 16.0),
                                    ),
                                    icon,
                                    text_col,
                                );
                                ui.add_space(24.0);
                                ui.label(RichText::new(label).size(13.5).color(text_col));
                            });
                        })
                        .response
                        .interact(Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.clicked() {
                        self.expanded_player = false;
                        self.navigate(target, ctx);
                    }
                }

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("TUS PLAYLISTS").size(11.0).color(pal.text_muted));
                    if self.active_creds().is_some() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icons::icon_button(ui, Icon::Plus, 13.0, pal.text_muted, true)
                                .on_hover_text("Nueva playlist")
                                .clicked()
                            {
                                self.show_create_playlist = true;
                                self.new_playlist_title.clear();
                                self.new_playlist_desc.clear();
                            }
                        });
                    }
                });
                let lists = Arc::clone(&self.library_playlists);
                ScrollArea::vertical().show(ui, |ui| {
                    if lists.is_empty() {
                        ui.label(
                            RichText::new("Inicia sesión para cargar tus playlists.")
                                .size(12.0)
                                .color(pal.text_muted),
                        );
                    } else {
                        for pl in lists.iter() {
                            let resp = Frame::none()
                                .fill(if self.route == Route::Playlist(pl.id.clone()) {
                                    pal.pill
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .rounding(Rounding::same(6.0))
                                .inner_margin(Margin::symmetric(8.0, 6.0))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&pl.title)
                                                .size(12.5)
                                                .color(pal.text_secondary),
                                        )
                                        .truncate(),
                                    );
                                })
                                .response
                                .interact(Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.clicked() {
                                self.expanded_player = false;
                                self.navigate(Route::Playlist(pl.id.clone()), ctx);
                            }
                        }
                    }
                });
            });
    }

    fn render_queue_drawer(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        egui::SidePanel::right("queue_drawer")
            .resizable(true)
            .default_width(340.0)
            .min_width(280.0)
            .max_width(440.0)
            .frame(
                Frame::none()
                    .fill(pal.sidebar)
                    .stroke(Stroke::new(1.0_f32, pal.hairline))
                    .inner_margin(Margin::same(14.0)),
            )
            .show(ctx, |ui| {
                egui_devtools::track_rect(
                    ctx,
                    "queue_drawer",
                    "queue_drawer",
                    Some("root"),
                    ui.max_rect(),
                    [14.0; 4],
                    [0.0; 4],
                    &format!("tab={:?}", self.drawer_tab),
                );
                self.render_drawer_contents(ui, ctx, false);
            });
    }

    fn render_drawer_contents(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, expanded: bool) {
        let pal = self.palette;
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.drawer_tab == DrawerTab::Queue, "A continuación")
                .clicked()
            {
                self.drawer_tab = DrawerTab::Queue;
            }
            if ui
                .selectable_label(self.drawer_tab == DrawerTab::Lyrics, "Letra")
                .clicked()
            {
                self.drawer_tab = DrawerTab::Lyrics;
                if matches!(self.lyrics_state, LyricsState::Idle) {
                    if let Some(t) = self.current_track.clone() {
                        self.fetch_all_lyrics(&t, false, ctx);
                    }
                }
            }
            if expanded
                && ui
                    .selectable_label(self.drawer_tab == DrawerTab::Related, "Relacionados")
                    .clicked()
            {
                self.drawer_tab = DrawerTab::Related;
                if self.related_shelves.is_empty() {
                    if let Some(t) = self.current_track.clone() {
                        self.fetch_related(&t, ctx);
                    }
                }
            }
            if self.drawer_tab == DrawerTab::Queue && !self.queue.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::icon_button(ui, Icon::Trash, 13.0, pal.text_muted, true)
                        .on_hover_text("Limpiar cola")
                        .clicked()
                    {
                        self.queue.clear();
                        self.unshuffled_queue.clear();
                        self.queue_index = None;
                    }
                });
            }
        });
        ui.separator();

        ScrollArea::vertical()
            .id_salt(if expanded { "exp_drawer_scroll" } else { "side_drawer_scroll" })
            .show(ui, |ui| match self.drawer_tab {
                DrawerTab::Queue => {
                    if self.queue.is_empty() {
                        ui.label(
                            RichText::new("La cola está vacía.").color(pal.text_muted),
                        );
                        return;
                    }
                    let q_len = self.queue.len();
                    let mut action: Option<(usize, &'static str)> = None;
                    let mut missing_covers: Vec<(String, String)> = Vec::new();
                    for (idx, t) in self.queue.iter().enumerate() {
                        let is_cur = self.queue_index == Some(idx);
                        if !t.thumbnail.is_empty()
                            && !self.textures.contains_key(&t.id)
                            && !self.loading_covers.contains(&t.id)
                        {
                            missing_covers.push((t.id.clone(), t.thumbnail.clone()));
                        }
                        let fill = if is_cur {
                            Color32::from_white_alpha(20)
                        } else {
                            Color32::TRANSPARENT
                        };
                        let row_id = ui.make_persistent_id(format!("qrow_{idx}_{}", t.id));
                        let prev_hovered = ui
                            .ctx()
                            .data(|d| d.get_temp::<bool>(row_id).unwrap_or(false));
                        let frame_resp = Frame::none()
                            .fill(fill)
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::symmetric(8.0, 6.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let cov_resp = self.draw_cover(ui, &t.id, 40.0, false);
                                    if is_cur {
                                        ui.painter().rect_filled(
                                            cov_resp.rect,
                                            Rounding::same(8.0),
                                            Color32::from_black_alpha(120),
                                        );
                                        ui.painter().text(
                                            cov_resp.rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "♪",
                                            egui::FontId::proportional(16.0),
                                            Color32::WHITE,
                                        );
                                    }
                                    let right_reserve = if prev_hovered { 84.0 } else { 44.0 };
                                    let text_w = (ui.available_width() - right_reserve).max(50.0);
                                    let info_resp = ui
                                        .allocate_ui_with_layout(
                                            vec2(text_w, 40.0),
                                            Layout::top_down(Align::LEFT),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&t.title)
                                                            .size(13.0)
                                                            .color(if is_cur {
                                                                pal.ytm_red
                                                            } else {
                                                                pal.text_primary
                                                            }),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&t.artist)
                                                            .size(11.5)
                                                            .color(Color32::from_white_alpha(128)),
                                                    )
                                                    .truncate(),
                                                );
                                            },
                                        )
                                        .response;
                                    if cov_resp.interact(Sense::click()).clicked()
                                        || info_resp.interact(Sense::click()).clicked()
                                    {
                                        action = Some((idx, "play"));
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if prev_hovered {
                                            if ui
                                                .small_button("×")
                                                .on_hover_text("Quitar de la cola")
                                                .clicked()
                                            {
                                                action = Some((idx, "del"));
                                            }
                                            if ui
                                                .add_enabled(
                                                    idx + 1 < q_len,
                                                    Button::new("↓").small(),
                                                )
                                                .on_hover_text("Bajar")
                                                .clicked()
                                            {
                                                action = Some((idx, "down"));
                                            }
                                            if ui
                                                .add_enabled(idx > 0, Button::new("↑").small())
                                                .on_hover_text("Subir")
                                                .clicked()
                                            {
                                                action = Some((idx, "up"));
                                            }
                                        } else {
                                            ui.label(
                                                RichText::new(&t.duration_label)
                                                    .size(11.5)
                                                    .color(Color32::from_white_alpha(128)),
                                            );
                                        }
                                    });
                                });
                            });
                        let is_hov = ui.rect_contains_pointer(frame_resp.response.rect);
                        ui.ctx().data_mut(|d| d.insert_temp(row_id, is_hov));
                    }
                    for (id, url) in missing_covers {
                        self.request_cover(&id, &url, false, ctx.clone());
                    }
                    if let Some((idx, op)) = action {
                        match op {
                            "play" => {
                                self.queue_index = Some(idx);
                                self.play_current_index(ctx.clone());
                            }
                            "up" if idx > 0 => {
                                self.queue.swap(idx, idx - 1);
                                self.queue_index = self.queue_index.map(|ci| {
                                    if ci == idx {
                                        idx - 1
                                    } else if ci == idx - 1 {
                                        idx
                                    } else {
                                        ci
                                    }
                                });
                            }
                            "down" if idx + 1 < self.queue.len() => {
                                self.queue.swap(idx, idx + 1);
                                self.queue_index = self.queue_index.map(|ci| {
                                    if ci == idx {
                                        idx + 1
                                    } else if ci == idx + 1 {
                                        idx
                                    } else {
                                        ci
                                    }
                                });
                            }
                            "del" => {
                                self.queue.remove(idx);
                                self.queue_index = self.queue_index.and_then(|ci| {
                                    if self.queue.is_empty() {
                                        None
                                    } else if idx < ci {
                                        Some(ci - 1)
                                    } else if idx == ci {
                                        Some(ci.min(self.queue.len() - 1))
                                    } else {
                                        Some(ci)
                                    }
                                });
                            }
                            _ => {}
                        }
                    }
                }
                DrawerTab::Lyrics => {
                    self.render_lyrics_body(ui, ctx, expanded);
                }
                DrawerTab::Related => {
                    let shelves = Arc::clone(&self.related_shelves);
                    if shelves.is_empty() {
                        ui.label(
                            RichText::new("Sin contenido relacionado disponible.")
                                .color(pal.text_muted),
                        );
                    } else {
                        Frame::none()
                            .inner_margin(Margin::symmetric(4.0, 2.0))
                            .show(ui, |ui| {
                                self.render_shelves(ui, &shelves, ctx);
                            });
                    }
                }
            });
    }

    fn render_player_bar(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        egui::TopBottomPanel::bottom("player_bar")
            .frame(Frame::none().fill(pal.player_bar).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                egui_devtools::track_rect(
                    ctx,
                    "player_bar",
                    "player_bar",
                    Some("root"),
                    ui.max_rect(),
                    [16.0, 16.0, 6.0, 6.0],
                    [0.0; 4],
                    "role=player",
                );
                let total_secs = self.duration.as_secs_f32().max(1.0);
                let live_frac = (self.position.as_secs_f32().min(total_secs) / total_secs).clamp(0.0, 1.0);
                let frac = self.scrub_preview_frac.unwrap_or(live_frac);
                let (bar_rect, bar_resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 12.0), Sense::click_and_drag());
                egui_devtools::track_rect(
                    ctx,
                    "scrubber",
                    "scrubber",
                    Some("player_bar"),
                    bar_rect,
                    [0.0; 4],
                    [0.0; 4],
                    &format!("progress={:.2}", frac),
                );
                let hovered = bar_resp.hovered() || bar_resp.dragged();
                let track_h = if hovered { 4.5 } else { 2.5 };
                let track_rect = Rect::from_min_max(
                    bar_rect.left_top(),
                    pos2(bar_rect.right(), bar_rect.top() + track_h),
                );
                let p = ui.painter();
                p.rect_filled(track_rect, 0.0, Color32::from_white_alpha(38));

                // Indicador de buffer / preparación de pista
                if self.preparing_track {
                    let pulse = ((ctx.input(|i| i.time) * 1.4).sin() * 0.5 + 0.5) as f32;
                    let bw = track_rect.width() * 0.25;
                    let bx = track_rect.left() + (track_rect.width() - bw) * pulse;
                    p.rect_filled(
                        Rect::from_min_size(pos2(bx, track_rect.top()), vec2(bw, track_h)),
                        0.0,
                        Color32::from_white_alpha(95),
                    );
                } else if self.current_track.is_some() {
                    p.rect_filled(track_rect, 0.0, Color32::from_white_alpha(58));
                }

                if self.config.sponsorblock.enabled && total_secs > 1.0 {
                    for seg in &self.sponsor_segments {
                        let s0 = (seg.start_secs as f32 / total_secs).clamp(0.0, 1.0);
                        let s1 = (seg.end_secs as f32 / total_secs).clamp(s0, 1.0);
                        let [r, g, b] = sponsorblock::category_color(&seg.category);
                        p.rect_filled(
                            Rect::from_min_max(
                                pos2(track_rect.left() + track_rect.width() * s0, track_rect.top()),
                                pos2(
                                    track_rect.left() + track_rect.width() * s1,
                                    track_rect.bottom(),
                                ),
                            ),
                            0.0,
                            Color32::from_rgba_unmultiplied(r, g, b, 200),
                        );
                    }
                }

                // Línea fantasma hasta el puntero en hover + tooltip de tiempo exacto
                if hovered {
                    if let Some(pt) = bar_resp.hover_pos() {
                        let hf = ((pt.x - bar_rect.left()) / bar_rect.width()).clamp(0.0, 1.0);
                        let ghost_w = track_rect.width() * hf;
                        if ghost_w > track_rect.width() * frac {
                            p.rect_filled(
                                Rect::from_min_size(
                                    pos2(track_rect.left() + track_rect.width() * frac, track_rect.top()),
                                    vec2(ghost_w - track_rect.width() * frac, track_h),
                                ),
                                0.0,
                                Color32::from_white_alpha(95),
                            );
                        }
                        let ht = fmt_dur(Duration::from_secs_f32(hf * total_secs));
                        egui::show_tooltip_at_pointer(
                            ctx,
                            ui.layer_id(),
                            egui::Id::new("scrubber_time_tip"),
                            |ui| {
                                ui.label(RichText::new(ht).size(11.5).strong());
                            },
                        );
                    }
                }

                let filled_w = track_rect.width() * frac;
                p.rect_filled(
                    Rect::from_min_size(track_rect.min, vec2(filled_w, track_h)),
                    0.0,
                    pal.ytm_red,
                );
                if hovered {
                    p.circle_filled(
                        pos2(track_rect.left() + filled_w, track_rect.center().y),
                        6.0,
                        pal.ytm_red,
                    );
                }

                // Seek suave: previsualizar al arrastrar y aplicar al soltar o hacer clic
                if bar_resp.dragged() {
                    if let Some(pointer) = bar_resp.interact_pointer_pos() {
                        let new_frac =
                            ((pointer.x - bar_rect.left()) / bar_rect.width()).clamp(0.0, 1.0);
                        self.scrub_preview_frac = Some(new_frac);
                    }
                } else if bar_resp.drag_stopped() {
                    if let Some(target_frac) = self.scrub_preview_frac.take() {
                        self.sync_seek(Duration::from_secs_f32(target_frac * total_secs));
                    }
                } else if bar_resp.clicked() {
                    if let Some(pointer) = bar_resp.interact_pointer_pos() {
                        let new_frac =
                            ((pointer.x - bar_rect.left()) / bar_rect.width()).clamp(0.0, 1.0);
                        self.scrub_preview_frac = None;
                        self.sync_seek(Duration::from_secs_f32(new_frac * total_secs));
                    }
                }

                Frame::none()
                    .inner_margin(Margin {
                        left: 16.0,
                        right: 16.0,
                        top: 2.0,
                        bottom: 8.0,
                    })
                    .show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), 50.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                            if icons::icon_button(ui, Icon::Prev, 16.0, pal.text_secondary, true)
                                .on_hover_text("Anterior (P)")
                                .clicked()
                            {
                                self.prev_track(ctx.clone());
                            }
                            let play_icon = if self.is_playing {
                                Icon::Pause
                            } else {
                                Icon::Play
                            };
                            let (play_rect, play_resp) =
                                ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
                            ui.painter()
                                .circle_filled(play_rect.center(), 16.5, Color32::WHITE);
                            icons::draw_icon(
                                ui.painter(),
                                Rect::from_center_size(play_rect.center(), vec2(14.0, 14.0)),
                                play_icon,
                                Color32::BLACK,
                            );
                            if play_resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.toggle_play_pause(ctx);
                            }
                            if icons::icon_button(ui, Icon::Next, 16.0, pal.text_secondary, true)
                                .on_hover_text("Siguiente (N)")
                                .clicked()
                            {
                                self.next_track(ctx.clone());
                            }
                            let speed_tag = if (self.config.playback_rate - 1.0).abs() > 0.01 {
                                format!(" · {:.2}x", self.config.playback_rate)
                            } else {
                                String::new()
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{} / {}{}",
                                    fmt_dur(self.position),
                                    fmt_dur(self.duration),
                                    speed_tag
                                ))
                                .size(11.5)
                                .color(pal.text_muted),
                            );
                            ui.add_space(12.0);
                            if let Some(t) = self.current_track.clone() {
                                let max_info_w = (ui.available_width() * 0.36).clamp(120.0, 280.0);
                                let info_resp = ui
                                    .horizontal(|ui| {
                                        self.draw_cover(ui, &t.id, 40.0, false);
                                        ui.allocate_ui_with_layout(
                                            vec2(max_info_w, 40.0),
                                            Layout::top_down(Align::LEFT),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.y = 1.0;
                                                ui.add_space(3.0);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&t.title)
                                                            .size(13.0)
                                                            .strong(),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&t.artist)
                                                            .size(11.5)
                                                            .color(Color32::from_white_alpha(132)),
                                                    )
                                                    .truncate(),
                                                );
                                            },
                                        );
                                    })
                                    .response
                                    .interact(Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if info_resp.clicked() {
                                    self.expanded_player = !self.expanded_player;
                                    if self.expanded_player {
                                        if matches!(self.lyrics_state, LyricsState::Idle) {
                                            self.fetch_all_lyrics(&t, false, ctx);
                                        }
                                        if self.related_shelves.is_empty() {
                                            self.fetch_related(&t, ctx);
                                        }
                                    }
                                }
                                if self.active_creds().is_some() {
                                    let liked = self.current_like == LikeStatus::Like;
                                    if ui
                                        .add(
                                            Button::new(
                                                RichText::new(if liked { "♥" } else { "♡" }).color(
                                                    if liked {
                                                        pal.ytm_red
                                                    } else {
                                                        pal.text_secondary
                                                    },
                                                ),
                                            )
                                            .fill(Color32::TRANSPARENT),
                                        )
                                        .on_hover_text("Me gusta")
                                        .clicked()
                                    {
                                        let next_st = if liked {
                                            LikeStatus::Indifferent
                                        } else {
                                            LikeStatus::Like
                                        };
                                        self.rate_current_song(next_st, ctx.clone());
                                    }
                                    let disliked = self.current_like == LikeStatus::Dislike;
                                    let dcol = if disliked {
                                        pal.warning
                                    } else {
                                        pal.text_muted
                                    };
                                    if icons::icon_button(ui, Icon::ThumbDown, 14.0, dcol, true)
                                        .on_hover_text("No me gusta")
                                        .clicked()
                                    {
                                        let next_st = if disliked {
                                            LikeStatus::Indifferent
                                        } else {
                                            LikeStatus::Dislike
                                        };
                                        self.rate_current_song(next_st, ctx.clone());
                                    }
                                }
                                if icons::icon_button(
                                    ui,
                                    Icon::Download,
                                    15.0,
                                    pal.text_secondary,
                                    true,
                                )
                                .on_hover_text("Descargar audio")
                                .clicked()
                                {
                                    self.download_track(t.clone(), ctx.clone());
                                }
                                let more_btn = icons::icon_button(
                                    ui,
                                    Icon::MoreVert,
                                    15.0,
                                    pal.text_secondary,
                                    true,
                                )
                                .on_hover_text("Más opciones");
                                let more_id = ui.make_persistent_id("player_bar_track_menu");
                                if more_btn.clicked() {
                                    ui.memory_mut(|m| m.toggle_popup(more_id));
                                }
                                egui::popup::popup_above_or_below_widget(
                                    ui,
                                    more_id,
                                    &more_btn,
                                    egui::AboveOrBelow::Above,
                                    egui::PopupCloseBehavior::CloseOnClick,
                                    |ui| {
                                        ui.set_min_width(190.0);
                                        if ui.button("Iniciar radio").clicked() {
                                            self.start_radio(t.id.clone(), false, ctx.clone());
                                            self.push_toast("Cargando radio similar…");
                                        }
                                        if self.active_creds().is_some()
                                            && ui.button("Añadir a playlist…").clicked()
                                        {
                                            self.playlist_picker_track = Some(t.clone());
                                        }
                                        if let Some(ref aid) = t.artist_id {
                                            if ui.button("Ir al artista").clicked() {
                                                self.expanded_player = false;
                                                self.navigate(Route::Artist(aid.clone()), ctx);
                                            }
                                        }
                                        if let Some(ref bid) = t.album_id {
                                            if ui.button("Ir al álbum").clicked() {
                                                self.expanded_player = false;
                                                self.navigate(Route::Album(bid.clone()), ctx);
                                            }
                                        }
                                        if ui.button("Descargar audio").clicked() {
                                            self.download_track(t.clone(), ctx.clone());
                                        }
                                        if ui.button("Copiar enlace").clicked() {
                                            ctx.copy_text(format!(
                                                "https://music.youtube.com/watch?v={}",
                                                t.id
                                            ));
                                            self.push_toast("Enlace copiado");
                                        }
                                    },
                                );
                            } else {
                                ui.label(
                                    RichText::new("Elige una canción para empezar")
                                        .size(13.0)
                                        .color(pal.text_muted),
                                );
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let exp_label = if self.expanded_player { "▼" } else { "▲" };
                                if ui
                                    .add(
                                        Button::new(RichText::new(exp_label).size(13.0))
                                            .fill(Color32::TRANSPARENT),
                                    )
                                    .on_hover_text("Expandir / minimizar reproductor (F)")
                                    .clicked()
                                {
                                    self.expanded_player = !self.expanded_player;
                                    if self.expanded_player {
                                        if let Some(t) = self.current_track.clone() {
                                            if matches!(self.lyrics_state, LyricsState::Idle) {
                                                self.fetch_all_lyrics(&t, false, ctx);
                                            }
                                            if self.related_shelves.is_empty() {
                                                self.fetch_related(&t, ctx);
                                            }
                                        }
                                    }
                                }
                                let qcol = if self.show_queue {
                                    pal.ytm_red
                                } else {
                                    pal.text_secondary
                                };
                                if icons::icon_button(ui, Icon::Queue, 16.0, qcol, true)
                                    .on_hover_text("Cola y letra (Q)")
                                    .clicked()
                                {
                                    self.show_queue = !self.show_queue;
                                }
                                if icons::icon_button(
                                    ui,
                                    Icon::MiniPlayer,
                                    15.0,
                                    pal.text_secondary,
                                    true,
                                )
                                .on_hover_text("Mini-reproductor (Ctrl+Shift+M)")
                                .clicked()
                                {
                                    self.toggle_mini_player(ctx);
                                }
                                let tcol = if self.sleep_timer_until.is_some()
                                    || self.sleep_end_of_track
                                {
                                    pal.ytm_red
                                } else {
                                    pal.text_secondary
                                };
                                if icons::icon_button(ui, Icon::Timer, 15.0, tcol, true)
                                    .on_hover_text("Temporizador de apagado")
                                    .clicked()
                                {
                                    self.show_sleep_popup = !self.show_sleep_popup;
                                }
                                let cast_col = if self.active_cast_device.is_some() {
                                    pal.ytm_red
                                } else {
                                    pal.text_secondary
                                };
                                if icons::icon_button(ui, Icon::Cast, 16.0, cast_col, true)
                                    .on_hover_text("Enviar a Chromecast")
                                    .clicked()
                                {
                                    self.show_cast_popup = !self.show_cast_popup;
                                    if self.show_cast_popup && self.cast_devices.is_empty() {
                                        self.scan_cast_devices(ctx.clone());
                                    }
                                }
                                let mut vol = if self.muted { 0.0 } else { self.volume as f32 };
                                let (vrect, vresp) = ui.allocate_exact_size(
                                    vec2(76.0, 18.0),
                                    Sense::click_and_drag(),
                                );
                                let vp = ui.painter();
                                let vbar =
                                    Rect::from_center_size(vrect.center(), vec2(vrect.width(), 3.5));
                                vp.rect_filled(vbar, 2.0, Color32::from_white_alpha(60));
                                let vfill = vbar.width() * vol.clamp(0.0, 1.0);
                                vp.rect_filled(
                                    Rect::from_min_size(vbar.min, vec2(vfill, 3.5)),
                                    2.0,
                                    Color32::WHITE,
                                );
                                vp.circle_filled(
                                    pos2(vbar.left() + vfill, vbar.center().y),
                                    if vresp.hovered() || vresp.dragged() {
                                        6.0
                                    } else {
                                        4.5
                                    },
                                    Color32::WHITE,
                                );
                                if vresp.clicked() || vresp.dragged() {
                                    if let Some(pt) = vresp.interact_pointer_pos() {
                                        vol = ((pt.x - vbar.left()) / vbar.width()).clamp(0.0, 1.0);
                                        self.volume = vol as f64;
                                        self.muted = vol == 0.0;
                                        self.apply_effective_volume(1.0);
                                        self.sync_cast_volume();
                                    }
                                }
                                let vicon = if self.muted {
                                    Icon::VolumeOff
                                } else {
                                    Icon::VolumeOn
                                };
                                if icons::icon_button(ui, vicon, 16.0, pal.text_secondary, true)
                                    .on_hover_text("Silenciar (M)")
                                    .clicked()
                                {
                                    self.muted = !self.muted;
                                    self.apply_effective_volume(1.0);
                                    self.sync_cast_volume();
                                }
                                let rcol = if self.repeat == RepeatMode::Off {
                                    pal.text_muted
                                } else {
                                    pal.ytm_red
                                };
                                if icons::icon_button(ui, Icon::Repeat, 15.0, rcol, true)
                                    .on_hover_text(match self.repeat {
                                        RepeatMode::Off => "Repetir: No (R)",
                                        RepeatMode::All => "Repetir: Todo (R)",
                                        RepeatMode::One => "Repetir: Una (R)",
                                    })
                                    .clicked()
                                {
                                    self.repeat = match self.repeat {
                                        RepeatMode::Off => RepeatMode::All,
                                        RepeatMode::All => RepeatMode::One,
                                        RepeatMode::One => RepeatMode::Off,
                                    };
                                }
                                let scol = if self.shuffle {
                                    pal.ytm_red
                                } else {
                                    pal.text_muted
                                };
                                if icons::icon_button(ui, Icon::Shuffle, 15.0, scol, true)
                                    .on_hover_text("Aleatorio (S)")
                                    .clicked()
                                {
                                    self.toggle_shuffle();
                                }
                            });
                        });
                    });
            });
    }

    fn render_central(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        egui::CentralPanel::default()
            .frame(
                Frame::central_panel(&ctx.style())
                    .fill(pal.bg)
                    .inner_margin(Margin::symmetric(24.0, 16.0)),
            )
            .show(ctx, |ui| {
                egui_devtools::track_rect(
                    ctx,
                    "central_panel",
                    "central_panel",
                    Some("root"),
                    ui.max_rect(),
                    [24.0, 24.0, 16.0, 16.0],
                    [0.0; 4],
                    &format!("expanded={}", self.expanded_player),
                );
                if let Some(a) = self.ambient_lerp.filter(|_| self.config.album_color_theme) {
                    let rect = ui.max_rect();
                    let top_col = a.surface_tint_over(pal.bg);
                    let mid_y = rect.top() + rect.height() * 0.48;
                    let mut mesh = egui::Mesh::default();
                    let i0 = mesh.vertices.len() as u32;
                    mesh.colored_vertex(rect.left_top(), top_col);
                    mesh.colored_vertex(rect.right_top(), top_col);
                    mesh.colored_vertex(pos2(rect.right(), mid_y), pal.bg);
                    mesh.colored_vertex(pos2(rect.left(), mid_y), pal.bg);
                    mesh.add_triangle(i0, i0 + 1, i0 + 2);
                    mesh.add_triangle(i0, i0 + 2, i0 + 3);
                    ui.painter().add(egui::Shape::mesh(mesh));
                }

                if !self.gst_diagnostics.is_empty() {
                    let msg = format!(
                        "Diagnóstico GStreamer — faltan plugins: {}",
                        self.gst_diagnostics.join(", ")
                    );
                    Frame::none()
                        .fill(pal.surface)
                        .stroke(Stroke::new(1.0_f32, pal.warning))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(14.0, 8.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(msg).color(pal.warning).size(12.5));
                        });
                    ui.add_space(8.0);
                }

                if !self.playback_error.is_empty() {
                    let err_msg = self.playback_error.clone();
                    Frame::none()
                        .fill(pal.surface)
                        .stroke(Stroke::new(1.0_f32, pal.danger))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(14.0, 10.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(err_msg).color(pal.danger).size(13.0));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button("Cerrar").clicked() {
                                        self.playback_error.clear();
                                    }
                                });
                            });
                        });
                    ui.add_space(10.0);
                }

                if self.expanded_player {
                    self.render_expanded_player(ui, ctx);
                    return;
                }

                ScrollArea::vertical().show(ui, |ui| match self.route.clone() {
                    Route::Account => self.render_account_view(ui, ctx),
                    Route::Settings => self.render_settings_view(ui, ctx),
                    Route::Equalizer => {
                        let dsp = self
                            .engine
                            .as_ref()
                            .map(|e| e.has_dsp())
                            .unwrap_or((false, false, false));
                        let act = equalizer_view::render_equalizer_view(
                            ui,
                            &mut self.config,
                            self.palette,
                            &self.visualizer,
                            dsp,
                        );
                        if act.eq_changed {
                            if let Some(eng) = &self.engine {
                                eng.apply_equalizer(
                                    self.config.equalizer.enabled,
                                    &self.config.equalizer.bands,
                                );
                            }
                        }
                        if act.compressor_changed {
                            if let Some(eng) = &self.engine {
                                eng.set_compressor(self.config.audio_compressor);
                            }
                        }
                        if act.rate_changed {
                            if let Some(eng) = &self.engine {
                                eng.set_playback_rate(self.config.playback_rate);
                            }
                        }
                        if act.volume_changed {
                            self.apply_effective_volume(1.0);
                        }
                        if act.config_changed {
                            let _ = config::save_config(&self.config);
                        }
                    }
                    Route::Plugins => {
                        let port = self.remote_handle.as_ref().map(|h| h.port);
                        let act = plugins_view::render_plugins_view(
                            ui,
                            &mut self.config,
                            &mut self.scrobble_secrets,
                            &self.remote_status,
                            port,
                            self.palette,
                        );
                        if act.discord_changed {
                            self.discord_rpc.configure(
                                self.config.discord.enabled,
                                self.config.discord.client_id.clone(),
                            );
                            self.push_discord_activity();
                        }
                        if act.save_scrobbler_secrets {
                            match scrobbler::save_secrets(&self.scrobble_secrets) {
                                Ok(()) => self.push_toast(
                                    "Credenciales de scrobbler guardadas en el llavero",
                                ),
                                Err(e) => self.push_toast(format!("Error en llavero: {e}")),
                            }
                        }
                        if act.toggle_remote_server {
                            if self.config.remote_api_enabled {
                                self.start_remote_server(ctx.clone());
                            } else {
                                self.stop_remote_server();
                            }
                        }
                        if act.restart_remote_server && self.config.remote_api_enabled {
                            self.stop_remote_server();
                            self.start_remote_server(ctx.clone());
                        }
                        if act.toggle_tuna_server {
                            if self.config.tuna_obs_enabled {
                                self.start_tuna_server(ctx.clone());
                            } else {
                                self.stop_tuna_server();
                            }
                        }
                        if act.always_on_top_changed && !self.mini_player {
                            let lvl = if self.config.always_on_top {
                                egui::WindowLevel::AlwaysOnTop
                            } else {
                                egui::WindowLevel::Normal
                            };
                            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(lvl));
                        }
                        if act.open_download_dir {
                            let dir = downloader::resolve_download_dir(&self.config.download_dir);
                            let _ = std::fs::create_dir_all(&dir);
                            let _ = open::that(dir);
                        }
                        if act.config_changed {
                            let _ = config::save_config(&self.config);
                        }
                    }
                    Route::History => self.render_history_view(ui, ctx),
                    Route::Home => {
                        if !self.home_mood_chips.is_empty() {
                            let chips = self.home_mood_chips.clone();
                            ScrollArea::horizontal().id_salt("home_moods").show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if self.active_mood.is_some()
                                        && ui
                                            .add(
                                                Button::new(RichText::new("Todo").size(13.0))
                                                    .fill(pal.pill)
                                                    .rounding(Rounding::same(8.0)),
                                            )
                                            .clicked()
                                    {
                                        self.load_home(ctx.clone());
                                    }
                                    for chip in chips {
                                        let is_act =
                                            self.active_mood.as_deref() == Some(&chip.label);
                                        if ui
                                            .add(
                                                Button::new(
                                                    RichText::new(&chip.label).size(13.0).color(
                                                        if is_act {
                                                            Color32::BLACK
                                                        } else {
                                                            pal.text_primary
                                                        },
                                                    ),
                                                )
                                                .fill(if is_act {
                                                    Color32::WHITE
                                                } else {
                                                    pal.pill
                                                })
                                                .rounding(Rounding::same(8.0)),
                                            )
                                            .clicked()
                                        {
                                            self.load_home_mood(&chip, ctx.clone());
                                        }
                                    }
                                });
                            });
                            ui.add_space(14.0);
                        }
                        let shelves = Arc::clone(&self.home_shelves);
                        self.render_shelves(ui, &shelves, ctx);
                    }
                    Route::Explore => self.render_explore_view(ui, ctx),
                    Route::Search => self.render_search_view(ui, ctx),
                    Route::Library => self.render_library_view(ui, ctx),
                    Route::Playlist(_) => self.render_playlist_view(ui, ctx),
                    Route::Album(_) => self.render_album_view(ui, ctx),
                    Route::Artist(_) => self.render_artist_view(ui, ctx),
                });
            });
    }

    fn render_explore_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            for (label, tab) in [
                ("Explorar", ExploreTab::Overview),
                ("Novedades", ExploreTab::NewReleases),
                ("Listas de éxitos", ExploreTab::Charts),
                ("Ánimos y géneros", ExploreTab::MoodsGenres),
            ] {
                if ui.selectable_label(self.explore_tab == tab, label).clicked() {
                    self.load_explore_tab(tab, ctx.clone());
                }
            }
        });
        ui.add_space(12.0);
        match self.explore_tab {
            ExploreTab::Overview => {
                let s = Arc::clone(&self.explore_shelves);
                self.render_shelves(ui, &s, ctx);
            }
            ExploreTab::NewReleases => {
                let s = Arc::clone(&self.explore_new_releases);
                self.render_shelves(ui, &s, ctx);
            }
            ExploreTab::Charts => {
                let s = Arc::clone(&self.explore_charts);
                self.render_shelves(ui, &s, ctx);
            }
            ExploreTab::MoodsGenres => {
                if !self.explore_mood_cats.is_empty() {
                    let cats = self.explore_mood_cats.clone();
                    ui.horizontal_wrapped(|ui| {
                        for cat in cats {
                            let active = self.active_mood_cat.as_deref() == Some(&cat.label);
                            if ui
                                .add(
                                    Button::new(RichText::new(&cat.label).size(12.5))
                                        .fill(if active {
                                            self.palette.ytm_red
                                        } else {
                                            self.palette.pill
                                        })
                                        .rounding(Rounding::same(8.0)),
                                )
                                .clicked()
                            {
                                self.active_mood_cat = Some(cat.label);
                                self.loading_page = true;
                                let ytm = self.ytm.clone();
                                let creds = self.active_creds();
                                let tx = self.tx.clone();
                                let c = ctx.clone();
                                let p = cat.params;
                                self.rt.spawn(async move {
                                    let result = ytm
                                        .explore_mood_category(&p, creds.as_ref())
                                        .await
                                        .map_err(|e| e.to_string());
                                    let _ = tx.send(BgMsg::ExploreLoaded {
                                        tab: ExploreTab::MoodsGenres,
                                        result,
                                    });
                                    c.request_repaint();
                                });
                            }
                        }
                    });
                    ui.add_space(12.0);
                } else if self.loading_page {
                    ui.spinner();
                }
                let s = Arc::clone(&self.explore_cat_shelves);
                if !s.is_empty() {
                    self.render_shelves(ui, &s, ctx);
                }
            }
        }
    }

    fn render_lyrics_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, expanded: bool) {
        let pal = self.palette;
        match &self.lyrics_state {
            LyricsState::Idle => {
                if let Some(t) = self.current_track.clone() {
                    if ui.button("Cargar letra").clicked() {
                        self.fetch_all_lyrics(&t, false, ctx);
                    }
                } else {
                    ui.label(
                        RichText::new("Reproduce una canción para ver su letra.")
                            .color(pal.text_muted),
                    );
                }
                return;
            }
            LyricsState::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Buscando letra en múltiples proveedores…").color(pal.text_muted));
                });
                return;
            }
            LyricsState::NotFound => {
                ui.label(RichText::new("Letra no encontrada para esta pista.").color(pal.text_muted));
                if let Some(t) = self.current_track.clone() {
                    if ui.button("Reintentar").clicked() {
                        self.fetch_all_lyrics(&t, true, ctx);
                    }
                }
                return;
            }
            LyricsState::Error(err) => {
                ui.label(RichText::new(format!("Error cargando letra: {err}")).color(pal.danger));
                if let Some(t) = self.current_track.clone() {
                    if ui.button("Reintentar").clicked() {
                        self.fetch_all_lyrics(&t, true, ctx);
                    }
                }
                return;
            }
            LyricsState::Ready { .. } => {}
        }

        // LyricsPicker compacto
        let mut retry_track = None;
        if let LyricsState::Ready {
            candidates,
            selected,
        } = &mut self.lyrics_state
        {
            ui.horizontal(|ui| {
                let current_label = candidates
                    .get(*selected)
                    .map(LyricsCandidate::label)
                    .unwrap_or_default();
                egui::ComboBox::from_id_salt(if expanded {
                    "lyrics_picker_exp"
                } else {
                    "lyrics_picker_side"
                })
                .selected_text(current_label)
                .show_ui(ui, |ui| {
                    for (i, cand) in candidates.iter().enumerate() {
                        if ui.selectable_value(selected, i, cand.label()).changed() {
                            self.last_active_lyric_line = None;
                        }
                    }
                });
                if ui.small_button("↻").on_hover_text("Recargar letras").clicked() {
                    retry_track = self.current_track.clone();
                }
            });
            ui.add_space(10.0);
        }
        if let Some(t) = retry_track {
            self.fetch_all_lyrics(&t, true, ctx);
            return;
        }

        let Some(synced) = self.active_synced_lyrics() else {
            return;
        };

        if !synced.lines.is_empty() {
            let pos_secs = self.position.as_secs_f64();
            let active = lyrics::active_line_index(&synced.lines, pos_secs);
            let active_changed = active != self.last_active_lyric_line;
            if active_changed {
                self.last_active_lyric_line = active;
            }
            let active_size = if expanded { 21.0 } else { 16.0 };
            let inactive_size = if expanded { 17.0 } else { 14.0 };
            let mut seek_to: Option<(usize, Duration)> = None;

            for (i, line) in synced.lines.iter().enumerate() {
                let is_act = active == Some(i);
                let label_txt = if line.text.is_empty() {
                    "♪"
                } else {
                    &line.text
                };
                let mut rt = RichText::new(label_txt).size(if is_act {
                    active_size
                } else {
                    inactive_size
                });
                rt = if is_act {
                    rt.strong().color(pal.text_primary)
                } else {
                    rt.color(Color32::from_white_alpha(88))
                };
                let resp = ui
                    .add(egui::Label::new(rt).wrap().sense(Sense::click()))
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if is_act && active_changed {
                    resp.scroll_to_me(Some(Align::Center));
                }
                if resp.clicked() {
                    seek_to = Some((i, Duration::from_secs_f64(line.time_secs.max(0.0))));
                }
                if let Some(ref rom) = line.romanized {
                    ui.label(
                        RichText::new(rom)
                            .size(if is_act { 13.0 } else { 11.5 })
                            .color(Color32::from_white_alpha(if is_act { 165 } else { 65 })),
                    );
                }
                ui.add_space(10.0);
            }
            if let Some((clicked_idx, target)) = seek_to {
                self.last_active_lyric_line = Some(clicked_idx);
                self.sync_seek(target);
            }
            ui.label(
                RichText::new(format!("Fuente: {}", synced.source))
                    .size(11.0)
                    .color(pal.text_muted),
            );
            return;
        }

        if let Some(plain) = synced.plain {
            ui.add(
                egui::Label::new(
                    RichText::new(plain)
                        .size(if expanded { 16.0 } else { 13.5 })
                        .color(pal.text_secondary),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            ui.label(
                RichText::new(format!("Fuente: {}", synced.source))
                    .size(11.0)
                    .color(pal.text_muted),
            );
        }
    }

    fn render_history_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Historial de reproducción").size(22.0).strong());
            if self.active_creds().is_some() && ui.button("Actualizar").clicked() {
                self.load_library(ctx.clone());
            }
        });
        ui.add_space(10.0);
        if self.active_creds().is_none() {
            ui.label(
                RichText::new("Inicia sesión en «Cuenta» para ver tu historial de YouTube Music.")
                    .color(self.palette.text_muted),
            );
            return;
        }
        let hist = Arc::clone(&self.library_history);
        if hist.is_empty() {
            if self.loading_page {
                ui.spinner();
            } else {
                ui.label(
                    RichText::new("No hay elementos recientes en el historial.")
                        .color(self.palette.text_muted),
                );
            }
        } else {
            self.render_track_list(ui, &hist, ctx);
            if let Some(tok) = self.library_history_cont.clone() {
                if ui.button("Cargar más").clicked() {
                    if let Some(creds) = self.active_creds() {
                        let ytm = self.ytm.clone();
                        let tx = self.tx.clone();
                        let c = ctx.clone();
                        self.library_history_cont = None;
                        self.rt.spawn(async move {
                            let res = ytm
                                .browse_tracks_continuation(&tok, Some(&creds))
                                .await
                                .map_err(|e| e.to_string());
                            let _ = tx.send(BgMsg::LibraryHistoryMore(res));
                            c.request_repaint();
                        });
                    }
                }
            }
        }
    }

    fn render_settings_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette;
        ui.vertical_centered(|ui| {
            ui.set_max_width(680.0);
            ui.label(RichText::new("Ajustes").size(24.0).strong());
            ui.add_space(12.0);
            let mut changed = false;
            let mut theme_changed = false;

            Frame::none()
                .fill(pal.surface)
                .stroke(Stroke::new(1.0_f32, pal.hairline))
                .rounding(Rounding::same(12.0))
                .inner_margin(18.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("General e idioma").size(16.0).strong());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label("Idioma (hl InnerTube):");
                        egui::ComboBox::from_id_salt("cfg_lang")
                            .selected_text(&self.config.language)
                            .show_ui(ui, |ui| {
                                for lang in ["es", "en", "pt", "fr", "ja", "ko"] {
                                    if ui
                                        .selectable_value(
                                            &mut self.config.language,
                                            lang.to_string(),
                                            lang,
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                        ui.label("Página inicial:");
                        egui::ComboBox::from_id_salt("cfg_start_page")
                            .selected_text(self.config.starting_page.label())
                            .show_ui(ui, |ui| {
                                for sp in StartingPage::ALL {
                                    if ui
                                        .selectable_value(
                                            &mut self.config.starting_page,
                                            sp,
                                            sp.label(),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Proxy HTTP/SOCKS:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.config.proxy)
                                    .hint_text("Opcional, ej. http://127.0.0.1:8080")
                                    .desired_width(260.0),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("OAuth Client ID:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.config.oauth_client_id)
                                    .hint_text("Opcional (Google Cloud)")
                                    .desired_width(260.0),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    changed |= ui
                        .checkbox(&mut self.config.auto_updates, "Avisar sobre actualizaciones")
                        .changed();
                });

            ui.add_space(12.0);
            Frame::none()
                .fill(pal.surface)
                .stroke(Stroke::new(1.0_f32, pal.hairline))
                .rounding(Rounding::same(12.0))
                .inner_margin(18.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("Audio, salida y caché").size(16.0).strong());
                    ui.add_space(8.0);
                    egui::ComboBox::from_label("Calidad de audio")
                        .selected_text(self.config.audio_quality.label())
                        .show_ui(ui, |ui| {
                            for q in [
                                AudioQuality::Auto,
                                AudioQuality::High,
                                AudioQuality::Medium,
                                AudioQuality::Low,
                            ] {
                                if ui
                                    .selectable_value(&mut self.config.audio_quality, q, q.label())
                                    .changed()
                                {
                                    changed = true;
                                }
                            }
                        });
                    ui.horizontal(|ui| {
                        ui.label("Dispositivo de salida:");
                        let current_dev = if self.config.audio_output_device.is_empty() {
                            "Predeterminado del sistema"
                        } else {
                            &self.config.audio_output_device
                        };
                        egui::ComboBox::from_id_salt("cfg_audio_dev")
                            .selected_text(current_dev)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_value(
                                        &mut self.config.audio_output_device,
                                        String::new(),
                                        "Predeterminado del sistema",
                                    )
                                    .changed()
                                {
                                    if let Some(eng) = &mut self.engine {
                                        eng.set_output_device(None);
                                    }
                                    changed = true;
                                }
                                for (id, name) in &self.output_devices {
                                    if ui
                                        .selectable_value(
                                            &mut self.config.audio_output_device,
                                            id.clone(),
                                            name,
                                        )
                                        .changed()
                                    {
                                        if let Some(eng) = &mut self.engine {
                                            eng.set_output_device(Some(id));
                                        }
                                        changed = true;
                                    }
                                }
                            });
                        if ui.small_button("↻").on_hover_text("Refrescar salidas").clicked() {
                            self.output_devices = player::list_output_devices();
                        }
                    });
                    if ui
                        .add(
                            egui::Slider::new(&mut self.config.cache_max_mb, 64..=2048)
                                .text("Tamaño máximo de caché (MB)"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    if ui.button("Limpiar caché de audio ahora").clicked() {
                        stream::prune_lru_cache(&stream::cache_dir(), 0, None);
                        self.push_toast("Caché de audio limpiada");
                    }
                });

            ui.add_space(12.0);
            Frame::none()
                .fill(pal.surface)
                .stroke(Stroke::new(1.0_f32, pal.hairline))
                .rounding(Rounding::same(12.0))
                .inner_margin(18.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("Tema, apariencia y letras").size(16.0).strong());
                    ui.add_space(8.0);
                    egui::ComboBox::from_label("Tema base")
                        .selected_text(self.config.theme_preset.label())
                        .show_ui(ui, |ui| {
                            for preset in ThemePreset::ALL {
                                if ui
                                    .selectable_value(
                                        &mut self.config.theme_preset,
                                        preset,
                                        preset.label(),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                    theme_changed = true;
                                }
                            }
                        });
                    ui.horizontal(|ui| {
                        ui.label("Color de acento personalizado:");
                        let mut rgb = self
                            .config
                            .custom_accent_rgb
                            .unwrap_or([pal.ytm_red.r(), pal.ytm_red.g(), pal.ytm_red.b()]);
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            self.config.custom_accent_rgb = Some(rgb);
                            changed = true;
                            theme_changed = true;
                        }
                        if self.config.custom_accent_rgb.is_some()
                            && ui.small_button("Restablecer").clicked()
                        {
                            self.config.custom_accent_rgb = None;
                            changed = true;
                            theme_changed = true;
                        }
                    });
                    changed |= ui
                        .checkbox(
                            &mut self.config.album_color_theme,
                            "Tema de color dinámico del álbum (album-color-theme)",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut self.config.ambient_mode,
                            "Modo ambiente difuminado en reproductor expandido",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut self.config.synced_lyrics,
                            "Letras sincronizadas multi-proveedor (LRC/eLRC)",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut self.config.hide_video,
                            "Ocultar vídeo siempre (solo carátula / hideVideo)",
                        )
                        .changed();
                    if self.config.hide_video && self.config.video_mode {
                        self.set_video_mode(false, ctx.clone());
                    }
                    ui.horizontal(|ui| {
                        ui.label("Posición del conmutador Canción/Vídeo:");
                        egui::ComboBox::from_id_salt("cfg_vid_align")
                            .selected_text(self.config.video_toggle_align.label())
                            .show_ui(ui, |ui| {
                                for al in VideoToggleAlign::ALL {
                                    if ui
                                        .selectable_value(
                                            &mut self.config.video_toggle_align,
                                            al,
                                            al.label(),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                    });
                });

            ui.add_space(12.0);
            Frame::none()
                .fill(pal.surface)
                .stroke(Stroke::new(1.0_f32, pal.hairline))
                .rounding(Rounding::same(12.0))
                .inner_margin(18.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("Control remoto y Chromecast").size(16.0).strong());
                    ui.add_space(8.0);
                    if ui
                        .checkbox(
                            &mut self.config.remote_api_enabled,
                            "Activar servidor HTTP/WebSocket (/api/v1/*)",
                        )
                        .changed()
                    {
                        changed = true;
                        if self.config.remote_api_enabled {
                            self.start_remote_server(ctx.clone());
                        } else {
                            self.stop_remote_server();
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.label("Puerto:");
                        if ui
                            .add(
                                egui::DragValue::new(&mut self.config.remote_api_port)
                                    .range(1024..=65535),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if !self.remote_status.is_empty() {
                            ui.label(
                                RichText::new(&self.remote_status)
                                    .size(12.0)
                                    .color(pal.text_muted),
                            );
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!self.cast_scanning, Button::new("Buscar Chromecast"))
                            .clicked()
                        {
                            self.scan_cast_devices(ctx.clone());
                        }
                        if let Some(dev) = &self.active_cast_device {
                            ui.label(
                                RichText::new(format!("Conectado a: {}", dev.name))
                                    .color(pal.ytm_red),
                            );
                            if ui.button("Desconectar").clicked() {
                                self.disconnect_cast();
                            }
                        }
                    });
                });

            if theme_changed {
                self.palette =
                    theme::palette_for(self.config.theme_preset, self.config.custom_accent_rgb);
                theme::apply_theme_with_palette(ctx, self.palette);
            }
            if changed {
                let _ = config::save_config(&self.config);
            }
        });
    }

    fn render_video_fullscreen(&mut self, ctx: &egui::Context) {
        let show_hud = self.last_mouse_move.elapsed() < Duration::from_millis(2800);
        egui::CentralPanel::default()
            .frame(Frame::none().fill(Color32::BLACK).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                egui_devtools::track_rect(
                    ctx,
                    "video_fullscreen",
                    "video_fullscreen",
                    Some("root"),
                    full,
                    [0.0; 4],
                    [0.0; 4],
                    "mode=fullscreen",
                );
                if let Some(vtex) = &self.video_texture {
                    let aspect = (vtex.aspect_ratio()).max(0.5);
                    let mut w = full.width();
                    let mut h = w / aspect;
                    if h > full.height() {
                        h = full.height();
                        w = h * aspect;
                    }
                    let vrect = Rect::from_center_size(full.center(), vec2(w, h));
                    let vresp = ui.interact(
                        full,
                        egui::Id::new("fs_video_canvas"),
                        Sense::click(),
                    );
                    ui.put(
                        vrect,
                        egui::Image::new(vtex).fit_to_exact_size(vec2(w, h)),
                    );
                    if let Some(text) = self.current_cc_line() {
                        let lift = if show_hud { 72.0 } else { 18.0 };
                        paint_cc_overlay_offset(ui.painter(), vrect, &text, lift);
                    }
                    if vresp.double_clicked() {
                        self.is_fullscreen = false;
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                    }
                } else {
                    let cov_resp = ui.interact(
                        full,
                        egui::Id::new("fs_loading_canvas"),
                        Sense::click(),
                    );
                    if let Some(cov_tex) = self
                        .current_track
                        .as_ref()
                        .and_then(|t| self.textures.get(&t.id))
                    {
                        let aspect = cov_tex.aspect_ratio().max(0.5);
                        let mut w = full.width() * 0.55;
                        let mut h = w / aspect;
                        if h > full.height() * 0.72 {
                            h = full.height() * 0.72;
                            w = h * aspect;
                        }
                        let crect = Rect::from_center_size(full.center(), vec2(w, h));
                        ui.put(
                            crect,
                            egui::Image::new(cov_tex)
                                .fit_to_exact_size(vec2(w, h))
                                .rounding(12.0),
                        );
                        ui.painter()
                            .rect_filled(full, 0.0, Color32::from_black_alpha(135));
                    }
                    let pill_rect =
                        Rect::from_center_size(full.center(), vec2(176.0, 38.0));
                    ui.painter().rect_filled(
                        pill_rect,
                        Rounding::same(19.0),
                        Color32::from_black_alpha(180),
                    );
                    ui.painter().text(
                        pill_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Cargando vídeo…",
                        egui::FontId::proportional(14.0),
                        Color32::WHITE,
                    );
                    if cov_resp.double_clicked() {
                        self.is_fullscreen = false;
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                    }
                }

                if show_hud {
                    let hud_rect = Rect::from_min_max(
                        pos2(full.left() + 24.0, full.bottom() - 68.0),
                        pos2(full.right() - 24.0, full.bottom() - 14.0),
                    );
                    egui::Area::new(egui::Id::new("fs_hud"))
                        .fixed_pos(hud_rect.min)
                        .order(egui::Order::Foreground)
                        .show(ctx, |ui| {
                            Frame::none()
                                .fill(Color32::from_black_alpha(190))
                                .rounding(Rounding::same(12.0))
                                .inner_margin(Margin::symmetric(16.0, 10.0))
                                .show(ui, |ui| {
                                    ui.set_width(hud_rect.width() - 32.0);
                                    ui.horizontal(|ui| {
                                        if icons::icon_button(ui, Icon::Prev, 16.0, Color32::WHITE, true).clicked() {
                                            self.prev_track(ctx.clone());
                                        }
                                        let pi = if self.is_playing { Icon::Pause } else { Icon::Play };
                                        if icons::icon_button(ui, pi, 18.0, Color32::WHITE, true).clicked() {
                                            self.toggle_play_pause(ctx);
                                        }
                                        if icons::icon_button(ui, Icon::Next, 16.0, Color32::WHITE, true).clicked() {
                                            self.next_track(ctx.clone());
                                        }
                                        ui.label(
                                            RichText::new(format!(
                                                "{} / {}",
                                                fmt_dur(self.position),
                                                fmt_dur(self.duration)
                                            ))
                                            .size(12.0)
                                            .color(Color32::WHITE),
                                        );
                                        self.render_caption_selector(ui, ctx, "fs_caps_sel");
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui.button("Salir FS (Esc)").clicked() {
                                                self.is_fullscreen = false;
                                                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                                            }
                                        });
                                    });
                                });
                        });
                    ctx.request_repaint_after(Duration::from_millis(250));
                }
            });
    }

    fn current_cc_line(&self) -> Option<String> {
        let pos = self.position.as_secs_f64();
        let lines = if !self.active_caption_lines.is_empty() {
            &self.active_caption_lines
        } else if let LyricsState::Ready {
            candidates,
            selected,
        } = &self.lyrics_state
        {
            &candidates.get(*selected)?.synced
        } else {
            return None;
        };
        let i = lyrics::active_line_index(lines, pos)?;
        let txt = lines.get(i)?.text.trim();
        (!txt.is_empty()).then(|| txt.to_string())
    }

    fn render_caption_selector(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, id_salt: &str) {
        let Some(track) = self.current_track.clone() else {
            return;
        };
        let caps = stream::cached_caption_tracks(&track.id);
        if caps.is_empty() {
            return;
        }
        let label = match self.selected_caption_idx {
            0 => "CC: Letras".to_string(),
            i => caps
                .get(i - 1)
                .map(|c| format!("CC: {}", c.name))
                .unwrap_or_else(|| "CC".into()),
        };
        let mut fetch_idx: Option<usize> = None;
        egui::ComboBox::from_id_salt(id_salt)
            .selected_text(label)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_value(&mut self.selected_caption_idx, 0, "Letras sincronizadas")
                    .changed()
                {
                    self.active_caption_lines.clear();
                }
                for (i, c) in caps.iter().enumerate() {
                    if ui
                        .selectable_value(&mut self.selected_caption_idx, i + 1, &c.name)
                        .changed()
                    {
                        fetch_idx = Some(i);
                    }
                }
            });
        if let Some(i) = fetch_idx {
            if let Some(cap) = caps.get(i) {
                let vid = track.id.clone();
                let tuple = vec![(cap.base_url.clone(), cap.language_code.clone(), cap.name.clone())];
                let title = track.title.clone();
                let artist = track.artist.clone();
                let tx = self.tx.clone();
                let c = ctx.clone();
                self.rt.spawn(async move {
                    let cands = lyrics::providers::fetch_caption_lyrics(&tuple, &title, &artist).await;
                    let lines = cands.into_iter().next().map(|x| x.synced).unwrap_or_default();
                    let _ = tx.send(BgMsg::CaptionTrackLoaded { video_id: vid, lines });
                    c.request_repaint();
                });
            }
        }
    }

    fn render_expanded_player(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette;
        egui_devtools::track_rect(
            ctx,
            "expanded_player",
            "expanded_player",
            Some("central_panel"),
            ui.max_rect(),
            [0.0; 4],
            [0.0; 4],
            &format!("video_mode={}", self.config.video_mode),
        );
        if self.config.ambient_mode {
            if let Some(a) = self.ambient_lerp.or(self.ambient) {
                let rect = ui.max_rect();
                let center = pos2(rect.left() + rect.width() * 0.28, rect.center().y);
                let radius = rect.height().min(rect.width()) * 0.58;
                paint_radial_glow(ui.painter(), center, radius, a);
            }
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Reproduciendo ahora").size(16.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Minimizar").clicked() {
                    self.expanded_player = false;
                }
                if self.config.video_mode
                    && !self.config.hide_video
                    && ui.button("Pantalla completa").clicked()
                {
                    self.is_fullscreen = true;
                    self.last_mouse_move = Instant::now();
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
                }
                if self.config.video_mode && !self.config.hide_video {
                    self.render_caption_selector(ui, ctx, "video_caps_sel");
                }
            });
        });
        ui.add_space(10.0);
        ui.columns(2, |cols| {
            cols[0].vertical_centered(|ui| {
                let col_w = ui.available_width();
                let col_h = ui.available_height();
                let is_vid = self.config.video_mode && !self.config.hide_video;
                let (media_w, media_h) = expanded_media_dimensions(col_w, col_h, is_vid);
                let toggle_h = if self.config.hide_video { 0.0 } else { 46.0 };
                let spec_h = if self.config.visualizer_enabled && !is_vid {
                    68.0
                } else {
                    0.0
                };
                let content_h = toggle_h + media_h + 14.0 + 58.0 + 40.0 + spec_h;
                let top_pad = ((col_h - content_h) * 0.42).max(4.0);
                ui.add_space(top_pad);

                // Conmutador deslizante estilo video-toggle/button-switcher.css
                if !self.config.hide_video {
                    let align = match self.config.video_toggle_align {
                        VideoToggleAlign::Left => Align::LEFT,
                        VideoToggleAlign::Middle => Align::Center,
                        VideoToggleAlign::Right => Align::RIGHT,
                    };
                    ui.with_layout(Layout::top_down(align), |ui| {
                        let anim = ctx.animate_value_with_time(
                            egui::Id::new("vid_toggle_anim"),
                            if is_vid { 1.0 } else { 0.0 },
                            0.18,
                        );
                        let (pill_rect, pill_resp) =
                            ui.allocate_exact_size(vec2(176.0, 32.0), Sense::click());
                        let p = ui.painter();
                        p.rect_filled(
                            pill_rect,
                            Rounding::same(16.0),
                            Color32::from_rgba_unmultiplied(33, 33, 33, 165),
                        );
                        p.rect_stroke(
                            pill_rect,
                            Rounding::same(16.0),
                            Stroke::new(1.0_f32, Color32::from_white_alpha(38)),
                        );
                        let thumb_w = pill_rect.width() * 0.5 - 3.0;
                        let thumb_x =
                            pill_rect.left() + 3.0 + anim * (pill_rect.width() * 0.5 - 3.0);
                        p.rect_filled(
                            Rect::from_min_size(
                                pos2(thumb_x, pill_rect.top() + 3.0),
                                vec2(thumb_w, pill_rect.height() - 6.0),
                            ),
                            Rounding::same(13.0),
                            Color32::from_white_alpha(48),
                        );
                        let left_c = pos2(pill_rect.left() + pill_rect.width() * 0.25, pill_rect.center().y);
                        let right_c = pos2(pill_rect.left() + pill_rect.width() * 0.75, pill_rect.center().y);
                        p.text(
                            left_c,
                            egui::Align2::CENTER_CENTER,
                            "Canción",
                            egui::FontId::proportional(12.5),
                            if !is_vid { Color32::WHITE } else { Color32::from_white_alpha(150) },
                        );
                        p.text(
                            right_c,
                            egui::Align2::CENTER_CENTER,
                            "Vídeo",
                            egui::FontId::proportional(12.5),
                            if is_vid { Color32::WHITE } else { Color32::from_white_alpha(150) },
                        );
                        let pill_resp = pill_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if pill_resp.clicked() {
                            let click_vid = pill_resp
                                .interact_pointer_pos()
                                .is_some_and(|pt| pt.x > pill_rect.center().x);
                            self.set_video_mode(click_vid, ctx.clone());
                        }
                    });
                    ui.add_space(14.0);
                }

                if let Some(t) = self.current_track.clone() {
                    if is_vid {
                        let (container, vid_resp) =
                            ui.allocate_exact_size(vec2(media_w, media_h), Sense::click());
                        let vid_resp = vid_resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Doble clic para pantalla completa");
                        if vid_resp.double_clicked() {
                            self.is_fullscreen = true;
                            self.last_mouse_move = Instant::now();
                            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
                        }
                        egui_devtools::track_rect(
                            ctx,
                            "video_container",
                            "video_container",
                            Some("expanded_player"),
                            container,
                            [0.0; 4],
                            [12.0, 12.0, 0.0, 12.0],
                            "aspect=16:9",
                        );
                        ui.painter()
                            .rect_filled(container, Rounding::same(12.0), Color32::from_rgb(10, 10, 12));
                        if let Some(vtex) = &self.video_texture {
                            let v_aspect = vtex.aspect_ratio().max(0.5);
                            let mut vw = container.width();
                            let mut vh = vw / v_aspect;
                            if vh > container.height() {
                                vh = container.height();
                                vw = vh * v_aspect;
                            }
                            let vrect = Rect::from_center_size(container.center(), vec2(vw, vh));
                            ui.put(
                                vrect,
                                egui::Image::new(vtex)
                                    .fit_to_exact_size(vec2(vw, vh))
                                    .rounding(12.0),
                            );
                            if let Some(text) = self.current_cc_line() {
                                paint_cc_overlay(ui.painter(), vrect, &text);
                            }
                        } else {
                            if let Some(cov_tex) = self.textures.get(&t.id) {
                                let c_aspect = cov_tex.aspect_ratio().max(0.5);
                                let mut cw = container.width();
                                let mut ch = cw / c_aspect;
                                if ch > container.height() {
                                    ch = container.height();
                                    cw = ch * c_aspect;
                                }
                                let crect = Rect::from_center_size(container.center(), vec2(cw, ch));
                                ui.put(
                                    crect,
                                    egui::Image::new(cov_tex)
                                        .fit_to_exact_size(vec2(cw, ch))
                                        .rounding(12.0),
                                );
                            }
                            ui.painter().rect_filled(
                                container,
                                Rounding::same(12.0),
                                Color32::from_black_alpha(135),
                            );
                            let pill_rect =
                                Rect::from_center_size(container.center(), vec2(158.0, 34.0));
                            ui.painter().rect_filled(
                                pill_rect,
                                Rounding::same(17.0),
                                Color32::from_black_alpha(180),
                            );
                            ui.painter().text(
                                pill_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "Cargando vídeo…",
                                egui::FontId::proportional(13.0),
                                Color32::WHITE,
                            );
                        }
                    } else {
                        let cov_size = media_w;
                        let resp = self.draw_cover(ui, &t.id, cov_size, false);
                        egui_devtools::track_rect(
                            ctx,
                            "album_cover_hero",
                            "album_cover_hero",
                            Some("expanded_player"),
                            resp.rect,
                            [0.0; 4],
                            [0.0; 4],
                            "aspect=1:1",
                        );
                    }
                    ui.add_space(14.0);
                    let meta_w = (ui.available_width() - 32.0).max(180.0);
                    ui.allocate_ui_with_layout(
                        vec2(meta_w, 0.0),
                        Layout::top_down(Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(&t.title).size(22.0).strong())
                                    .wrap(),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&t.artist)
                                        .size(15.0)
                                        .color(Color32::from_white_alpha(150)),
                                )
                                .wrap(),
                            );
                        },
                    );
                    ui.add_space(10.0);
                    // Acciones rápidas centradas debajo de título/artista
                    ui.horizontal(|ui| {
                        let has_creds = self.active_creds().is_some();
                        let approx_w = if has_creds { 258.0 } else { 116.0 };
                        let side_pad = ((ui.available_width() - approx_w) * 0.5).max(0.0);
                        ui.add_space(side_pad);
                        if has_creds {
                            let liked = self.current_like == LikeStatus::Like;
                            if ui
                                .add(
                                    Button::new(
                                        RichText::new(if liked { "♥" } else { "♡" })
                                            .size(15.0)
                                            .color(if liked {
                                                pal.ytm_red
                                            } else {
                                                pal.text_secondary
                                            }),
                                    )
                                    .fill(pal.pill)
                                    .rounding(Rounding::same(16.0)),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Me gusta")
                                .clicked()
                            {
                                let next_st = if liked {
                                    LikeStatus::Indifferent
                                } else {
                                    LikeStatus::Like
                                };
                                self.rate_current_song(next_st, ctx.clone());
                            }
                            let disliked = self.current_like == LikeStatus::Dislike;
                            let dcol = if disliked {
                                pal.warning
                            } else {
                                pal.text_secondary
                            };
                            if icons::icon_button(ui, Icon::ThumbDown, 14.0, dcol, true)
                                .on_hover_text("No me gusta")
                                .clicked()
                            {
                                let next_st = if disliked {
                                    LikeStatus::Indifferent
                                } else {
                                    LikeStatus::Dislike
                                };
                                self.rate_current_song(next_st, ctx.clone());
                            }
                        }
                        if icons::icon_button(ui, Icon::Download, 15.0, pal.text_secondary, true)
                            .on_hover_text("Descargar audio")
                            .clicked()
                        {
                            self.download_track(t.clone(), ctx.clone());
                        }
                        if ui
                            .add(
                                Button::new(RichText::new("Radio").size(12.0).color(pal.text_primary))
                                    .fill(pal.pill)
                                    .rounding(Rounding::same(14.0)),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Iniciar radio similar")
                            .clicked()
                        {
                            self.start_radio(t.id.clone(), false, ctx.clone());
                            self.push_toast("Cargando radio similar…");
                        }
                        if has_creds
                            && ui
                                .add(
                                    Button::new(
                                        RichText::new("Playlist").size(12.0).color(pal.text_primary),
                                    )
                                    .fill(pal.pill)
                                    .rounding(Rounding::same(14.0)),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Añadir a playlist…")
                                .clicked()
                        {
                            self.playlist_picker_track = Some(t.clone());
                        }
                    });
                    if self.config.visualizer_enabled && !is_vid {
                        ui.add_space(14.0);
                        self.visualizer
                            .render_spectrum(ui, vec2(media_w.min(380.0), 54.0), pal.ytm_red);
                    }
                } else {
                    ui.label(RichText::new("Sin pista activa").color(pal.text_muted));
                }
            });
            self.render_drawer_contents(&mut cols[1], ctx, true);
        });
    }

    fn render_modals(&mut self, ctx: &egui::Context) {
        if self.show_cast_popup {
            self.render_cast_popup(ctx);
        }
        if self.show_sleep_popup {
            let mut open = self.show_sleep_popup;
            egui::Window::new("Temporizador de apagado")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    if let Some(deadline) = self.sleep_timer_until {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        ui.label(
                            RichText::new(format!("Activo — resta {}", fmt_dur(rem)))
                                .color(self.palette.ytm_red),
                        );
                    } else if self.sleep_end_of_track {
                        ui.label(
                            RichText::new("Pausará al finalizar la pista actual")
                                .color(self.palette.ytm_red),
                        );
                    }
                    ui.horizontal_wrapped(|ui| {
                        for mins in [15u64, 30, 45, 60] {
                            if ui.button(format!("{mins} min")).clicked() {
                                self.sleep_timer_until =
                                    Some(Instant::now() + Duration::from_secs(mins * 60));
                                self.sleep_end_of_track = false;
                                self.push_toast(format!("Temporizador activado: {mins} min"));
                            }
                        }
                        if ui.button("Fin de pista").clicked() {
                            self.sleep_end_of_track = true;
                            self.sleep_timer_until = None;
                            self.push_toast("Pausará al finalizar la pista");
                        }
                        if ui.button("Desactivar").clicked() {
                            self.sleep_timer_until = None;
                            self.sleep_end_of_track = false;
                        }
                    });
                });
            self.show_sleep_popup = open;
        }
        if self.show_create_playlist {
            let mut open = self.show_create_playlist;
            let mut submit = false;
            egui::Window::new("Nueva playlist")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label("Título:");
                    ui.text_edit_singleline(&mut self.new_playlist_title);
                    ui.label("Descripción (opcional):");
                    ui.text_edit_singleline(&mut self.new_playlist_desc);
                    ui.add_space(6.0);
                    if ui
                        .add_enabled(
                            !self.new_playlist_title.trim().is_empty(),
                            Button::new("Crear playlist"),
                        )
                        .clicked()
                    {
                        submit = true;
                    }
                });
            self.show_create_playlist = open;
            if submit {
                if let Some(creds) = self.active_creds() {
                    let ytm = self.ytm.clone();
                    let title = self.new_playlist_title.trim().to_string();
                    let desc = self.new_playlist_desc.trim().to_string();
                    let tx = self.tx.clone();
                    let c = ctx.clone();
                    self.show_create_playlist = false;
                    self.rt.spawn(async move {
                        let res = ytm
                            .create_playlist(&title, &desc, "PRIVATE", &creds)
                            .await
                            .map_err(|e| e.to_string());
                        let _ = tx.send(BgMsg::PlaylistCreated(res));
                        c.request_repaint();
                    });
                }
            }
        }
        if let Some(track) = self.playlist_picker_track.clone() {
            let mut open = true;
            let mut chosen: Option<CatalogItem> = None;
            let pls = Arc::clone(&self.library_playlists);
            egui::Window::new("Añadir a playlist")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(RichText::new(&track.title).strong());
                    ui.separator();
                    if pls.is_empty() {
                        ui.label("No hay playlists cargadas.");
                    } else {
                        for pl in pls.iter() {
                            if ui.button(&pl.title).clicked() {
                                chosen = Some(pl.clone());
                            }
                        }
                    }
                });
            if !open {
                self.playlist_picker_track = None;
            }
            if let Some(pl) = chosen {
                self.playlist_picker_track = None;
                if let Some(creds) = self.active_creds() {
                    let ytm = self.ytm.clone();
                    let tx = self.tx.clone();
                    let c = ctx.clone();
                    let vid = track.id;
                    let pid = pl.id;
                    let pname = pl.title;
                    self.rt.spawn(async move {
                        let res = ytm
                            .add_to_playlist(&pid, &vid, &creds)
                            .await
                            .map(|()| pname)
                            .map_err(|e| e.to_string());
                        let _ = tx.send(BgMsg::AddedToPlaylist(res));
                        c.request_repaint();
                    });
                }
            }
        }
    }

    fn render_toasts(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let pal = self.palette;
        let mut dismiss_idx = None;
        let area_resp = egui::Area::new(egui::Id::new("eigen_toasts"))
            .anchor(egui::Align2::LEFT_BOTTOM, vec2(18.0, -76.0))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                ui.set_max_width(340.0);
                ui.vertical(|ui| {
                    for (i, (msg, _)) in self.toasts.iter().enumerate() {
                        Frame::none()
                            .fill(pal.surface_hover)
                            .stroke(Stroke::new(1.0_f32, pal.hairline))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::symmetric(14.0, 9.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(msg).size(12.5).color(pal.text_primary),
                                        )
                                        .wrap(),
                                    );
                                    if ui.small_button("×").clicked() {
                                        dismiss_idx = Some(i);
                                    }
                                });
                            });
                    }
                });
            });
        egui_devtools::track_rect(
            ctx,
            "snackbar",
            "snackbar",
            Some("root"),
            area_resp.response.rect,
            [14.0, 14.0, 9.0, 9.0],
            [18.0, 0.0, 0.0, 12.0],
            &format!("count={}", self.toasts.len()),
        );
        if let Some(i) = dismiss_idx {
            if i < self.toasts.len() {
                self.toasts.remove(i);
            }
        }
    }

    fn render_cast_popup(&mut self, ctx: &egui::Context) {
        let mut open = self.show_cast_popup;
        egui::Window::new("Dispositivos Chromecast")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                if ui
                    .add_enabled(!self.cast_scanning, Button::new("Volver a buscar"))
                    .clicked()
                {
                    self.scan_cast_devices(ctx.clone());
                }
                ui.add_space(8.0);
                if self.cast_scanning {
                    ui.label(
                        RichText::new("Buscando dispositivos en la red local…")
                            .color(self.palette.text_muted),
                    );
                } else if self.cast_devices.is_empty() {
                    ui.label(
                        RichText::new("No se encontraron dispositivos Chromecast.")
                            .color(self.palette.text_muted),
                    );
                } else {
                    let devs = self.cast_devices.clone();
                    for dev in devs {
                        let is_act =
                            self.active_cast_device.as_ref().map(|d| &d.id) == Some(&dev.id);
                        ui.horizontal(|ui| {
                            ui.label(format!("{} ({})", dev.name, dev.model));
                            if is_act {
                                if ui.button("Desconectar").clicked() {
                                    self.disconnect_cast();
                                }
                            } else if ui.button("Conectar").clicked() {
                                self.connect_cast_device(dev, ctx.clone());
                            }
                        });
                    }
                }
            });
        self.show_cast_popup = open;
    }

    fn render_account_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette;
        ui.vertical_centered(|ui| {
            ui.set_max_width(520.0);
            Frame::none()
                .fill(pal.surface)
                .stroke(Stroke::new(1.0_f32, pal.hairline))
                .rounding(Rounding::same(16.0))
                .inner_margin(24.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Cuenta de Google / YouTube Music")
                            .size(20.0)
                            .strong(),
                    );
                    ui.label(
                        RichText::new(
                            "Inicia sesión mediante OAuth 2.0 en tu navegador o con tu sesión activa de music.youtube.com. Todo se guarda en el llavero seguro del SO.",
                        )
                        .size(12.5)
                        .color(pal.text_muted),
                    );
                    ui.add_space(14.0);

                    match self.auth_state.clone() {
                        AuthUiState::SignedOut => {
                            if ui
                                .add_sized(
                                    [ui.available_width(), 40.0],
                                    Button::new(
                                        RichText::new("Continuar con Google")
                                            .color(Color32::WHITE)
                                            .strong(),
                                    )
                                    .fill(pal.google_blue)
                                    .rounding(Rounding::same(10.0)),
                                )
                                .clicked()
                            {
                                self.start_login(ctx.clone());
                            }
                        }
                        AuthUiState::LoadingSession => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Restaurando sesión desde el llavero...");
                            });
                        }
                        AuthUiState::AwaitingBrowser => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Esperando confirmación en tu navegador...");
                            });
                            ui.add_space(8.0);
                            if ui.button("Cancelar").clicked() {
                                self.auth_cancel.store(true, Ordering::Relaxed);
                                self.auth_state = self
                                    .auth_state
                                    .clone()
                                    .transition(AuthUiEvent::CancelRequested);
                            }
                        }
                        AuthUiState::Authenticated(p) => {
                            let name = p
                                .name
                                .as_deref()
                                .or(p.given_name.as_deref())
                                .unwrap_or("Usuario de Google");
                            let email = p.email.as_deref().unwrap_or("Sin correo");
                            ui.label(RichText::new(name).size(17.0).strong());
                            ui.label(
                                RichText::new(format!("{email} · verificado"))
                                    .size(12.5)
                                    .color(pal.text_muted),
                            );
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if ui.button("Sincronizar biblioteca").clicked() {
                                    self.load_library(ctx.clone());
                                }
                                if ui
                                    .add(
                                        Button::new(
                                            RichText::new("Cerrar sesión").color(Color32::WHITE),
                                        )
                                        .fill(pal.danger),
                                    )
                                    .clicked()
                                {
                                    self.sign_out(ctx.clone());
                                }
                            });
                        }
                        AuthUiState::Cancelled => {
                            ui.label(
                                RichText::new("Inicio de sesión cancelado.").color(pal.warning),
                            );
                            if ui.button("Intentar de nuevo").clicked() {
                                self.start_login(ctx.clone());
                            }
                        }
                        AuthUiState::Error(msg) => {
                            ui.label(RichText::new(msg).color(pal.danger));
                            if ui.button("Reintentar").clicked() {
                                self.start_login(ctx.clone());
                            }
                        }
                    }
                });
        });
    }

    fn render_search_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            for (label, f) in [
                ("Todo", SearchFilter::All),
                ("Canciones", SearchFilter::Songs),
                ("Álbumes", SearchFilter::Albums),
                ("Playlists", SearchFilter::Playlists),
            ] {
                if ui.selectable_label(self.search_filter == f, label).clicked() {
                    self.search_filter = f;
                    self.run_search(ctx.clone());
                }
            }
        });
        ui.add_space(12.0);
        let shelves = Arc::clone(&self.search_shelves);
        self.render_shelves(ui, &shelves, ctx);
        if let Some(tok) = self.search_continuation.clone() {
            if ui.button("Cargar más resultados").clicked() {
                let ytm = self.ytm.clone();
                let creds = self.active_creds();
                let tx = self.tx.clone();
                let c = ctx.clone();
                let req_id = self.search_req_id;
                self.search_continuation = None;
                self.rt.spawn(async move {
                    let result = ytm
                        .search_continuation(&tok, creds.as_ref())
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgMsg::SearchMoreFinished { req_id, result });
                    c.request_repaint();
                });
            }
        }
    }

    fn render_library_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.active_creds().is_none() {
            ui.label(
                RichText::new(
                    "Inicia sesión en «Cuenta» para cargar tus playlists, Me gusta, álbumes, artistas e historial.",
                )
                .color(self.palette.text_muted),
            );
            return;
        }
        ui.horizontal(|ui| {
            for (label, tab) in [
                ("Playlists", LibraryTab::Playlists),
                ("Me gusta", LibraryTab::Likes),
                ("Álbumes", LibraryTab::Albums),
                ("Artistas", LibraryTab::Artists),
                ("Historial", LibraryTab::History),
            ] {
                if ui.selectable_label(self.library_tab == tab, label).clicked() {
                    self.library_tab = tab;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("+ Nueva playlist").clicked() {
                    self.show_create_playlist = true;
                    self.new_playlist_title.clear();
                    self.new_playlist_desc.clear();
                }
            });
        });
        ui.add_space(12.0);
        match self.library_tab {
            LibraryTab::Playlists => {
                let items = Arc::clone(&self.library_playlists);
                ui.horizontal_wrapped(|ui| {
                    for item in items.iter() {
                        self.render_catalog_card(ui, item, ctx);
                    }
                });
            }
            LibraryTab::Albums => {
                let items = Arc::clone(&self.library_albums);
                if items.is_empty() {
                    ui.label(RichText::new("Sin álbumes guardados.").color(self.palette.text_muted));
                } else {
                    ui.horizontal_wrapped(|ui| {
                        for item in items.iter() {
                            self.render_catalog_card(ui, item, ctx);
                        }
                    });
                }
            }
            LibraryTab::Artists => {
                let items = Arc::clone(&self.library_artists);
                if items.is_empty() {
                    ui.label(RichText::new("Sin artistas guardados.").color(self.palette.text_muted));
                } else {
                    ui.horizontal_wrapped(|ui| {
                        for item in items.iter() {
                            self.render_catalog_card(ui, item, ctx);
                        }
                    });
                }
            }
            LibraryTab::Likes => {
                let tracks = Arc::clone(&self.library_likes);
                self.render_track_list(ui, &tracks, ctx);
                if let Some(tok) = self.library_likes_cont.clone() {
                    if ui.button("Cargar más").clicked() {
                        if let Some(creds) = self.active_creds() {
                            let ytm = self.ytm.clone();
                            let tx = self.tx.clone();
                            let c = ctx.clone();
                            self.library_likes_cont = None;
                            self.rt.spawn(async move {
                                let res = ytm
                                    .browse_tracks_continuation(&tok, Some(&creds))
                                    .await
                                    .map_err(|e| e.to_string());
                                let _ = tx.send(BgMsg::LibraryLikesMore(res));
                                c.request_repaint();
                            });
                        }
                    }
                }
            }
            LibraryTab::History => {
                let tracks = Arc::clone(&self.library_history);
                self.render_track_list(ui, &tracks, ctx);
                if let Some(tok) = self.library_history_cont.clone() {
                    if ui.button("Cargar más").clicked() {
                        if let Some(creds) = self.active_creds() {
                            let ytm = self.ytm.clone();
                            let tx = self.tx.clone();
                            let c = ctx.clone();
                            self.library_history_cont = None;
                            self.rt.spawn(async move {
                                let res = ytm
                                    .browse_tracks_continuation(&tok, Some(&creds))
                                    .await
                                    .map_err(|e| e.to_string());
                                let _ = tx.send(BgMsg::LibraryHistoryMore(res));
                                c.request_repaint();
                            });
                        }
                    }
                }
            }
        }
    }

    fn render_playlist_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(pl) = self.current_playlist.clone() else {
            ui.spinner();
            return;
        };
        if !pl.thumbnail.is_empty() {
            self.request_cover(&pl.id, &pl.thumbnail, true, ctx.clone());
        }
        let pal = self.palette;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(280.0);
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    ui.add_space(12.0);
                    self.draw_cover(ui, &pl.id, 220.0, false);
                    ui.add_space(14.0);
                    ui.label(RichText::new(&pl.title).size(24.0).strong());
                    if !pl.subtitle.is_empty() {
                        ui.label(RichText::new(&pl.subtitle).size(13.0).color(pal.text_muted));
                    }
                    ui.label(
                        RichText::new(format!("{} canciones", pl.tracks.len()))
                            .size(12.5)
                            .color(pal.text_muted),
                    );
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let (prect, presp) =
                            ui.allocate_exact_size(vec2(52.0, 52.0), Sense::click());
                        ui.painter().circle_filled(
                            prect.center(),
                            25.0,
                            if presp.hovered() {
                                Color32::from_rgb(235, 235, 235)
                            } else {
                                Color32::WHITE
                            },
                        );
                        icons::draw_icon(
                            ui.painter(),
                            Rect::from_center_size(prect.center(), vec2(20.0, 20.0)),
                            Icon::Play,
                            Color32::BLACK,
                        );
                        if presp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            self.shuffle = false;
                            self.play_tracks(pl.tracks.clone(), 0, ctx.clone());
                        }
                        if ui.button("Aleatorio").clicked() && !pl.tracks.is_empty() {
                            self.shuffle = true;
                            let idx = rand::thread_rng().gen_range(0..pl.tracks.len());
                            self.play_tracks(pl.tracks.clone(), idx, ctx.clone());
                        }
                        if icons::icon_button(ui, Icon::Download, 17.0, pal.text_secondary, true)
                            .on_hover_text("Descargar playlist")
                            .clicked()
                        {
                            self.spawn_batch_download(pl.tracks.clone(), ctx.clone());
                        }
                    });
                });
            });
            ui.add_space(24.0);
            ui.vertical(|ui| {
                self.render_track_list(ui, &pl.tracks, ctx);
                if let Some(tok) = pl.continuation {
                    if ui.button("Cargar más pistas").clicked() {
                        let ytm = self.ytm.clone();
                        let creds = self.active_creds();
                        let tx = self.tx.clone();
                        let c = ctx.clone();
                        let req_id = self.playlist_req_id;
                        if let Some(p) = &mut self.current_playlist {
                            p.continuation = None;
                        }
                        self.rt.spawn(async move {
                            let result = ytm
                                .browse_tracks_continuation(&tok, creds.as_ref())
                                .await
                                .map_err(|e| e.to_string());
                            let _ = tx.send(BgMsg::PlaylistMoreLoaded { req_id, result });
                            c.request_repaint();
                        });
                    }
                }
            });
        });
    }

    fn render_album_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(al) = self.current_album.clone() else {
            ui.spinner();
            return;
        };
        if !al.thumbnail.is_empty() {
            self.request_cover(&al.id, &al.thumbnail, true, ctx.clone());
        }
        let pal = self.palette;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(280.0);
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    ui.add_space(12.0);
                    self.draw_cover(ui, &al.id, 220.0, false);
                    ui.add_space(14.0);
                    ui.label(RichText::new(&al.title).size(24.0).strong());
                    if !al.artist.is_empty() {
                        let a_resp = ui
                            .add(
                                egui::Label::new(
                                    RichText::new(&al.artist).size(14.0).color(pal.text_secondary),
                                )
                                .sense(Sense::click()),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if a_resp.clicked() {
                            if let Some(ref aid) = al.artist_id {
                                self.navigate(Route::Artist(aid.clone()), ctx);
                            }
                        }
                    }
                    let meta = if al.year.is_empty() {
                        format!("{} pistas", al.tracks.len())
                    } else {
                        format!("{} · {} pistas", al.year, al.tracks.len())
                    };
                    ui.label(RichText::new(meta).size(12.5).color(pal.text_muted));
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let (prect, presp) =
                            ui.allocate_exact_size(vec2(52.0, 52.0), Sense::click());
                        ui.painter().circle_filled(prect.center(), 25.0, Color32::WHITE);
                        icons::draw_icon(
                            ui.painter(),
                            Rect::from_center_size(prect.center(), vec2(20.0, 20.0)),
                            Icon::Play,
                            Color32::BLACK,
                        );
                        if presp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            self.shuffle = false;
                            self.play_tracks(al.tracks.clone(), 0, ctx.clone());
                        }
                        if ui.button("Aleatorio").clicked() && !al.tracks.is_empty() {
                            self.shuffle = true;
                            let idx = rand::thread_rng().gen_range(0..al.tracks.len());
                            self.play_tracks(al.tracks.clone(), idx, ctx.clone());
                        }
                        if icons::icon_button(ui, Icon::Download, 17.0, pal.text_secondary, true)
                            .on_hover_text("Descargar álbum")
                            .clicked()
                        {
                            self.spawn_batch_download(al.tracks.clone(), ctx.clone());
                        }
                    });
                });
            });
            ui.add_space(24.0);
            ui.vertical(|ui| {
                self.render_track_list(ui, &al.tracks, ctx);
                if let Some(tok) = al.continuation {
                    if ui.button("Cargar más pistas").clicked() {
                        let ytm = self.ytm.clone();
                        let creds = self.active_creds();
                        let tx = self.tx.clone();
                        let c = ctx.clone();
                        let req_id = self.album_req_id;
                        if let Some(a) = &mut self.current_album {
                            a.continuation = None;
                        }
                        self.rt.spawn(async move {
                            let result = ytm
                                .browse_tracks_continuation(&tok, creds.as_ref())
                                .await
                                .map_err(|e| e.to_string());
                            let _ = tx.send(BgMsg::AlbumMoreLoaded { req_id, result });
                            c.request_repaint();
                        });
                    }
                }
            });
        });
    }

    fn spawn_batch_download(&mut self, tracks: Vec<Track>, ctx: egui::Context) {
        let dest = downloader::resolve_download_dir(&self.config.download_dir);
        let creds = self.active_creds();
        let itags = self.config.audio_quality.preferred_itags();
        let max_cache = self.config.cache_max_mb.max(32) * 1024 * 1024;
        let proxy = self.config.proxy.clone();
        let tx = self.tx.clone();
        self.push_toast(format!(
            "Descargando {} pistas en segundo plano…",
            tracks.len()
        ));
        self.rt.spawn(async move {
            let mut ok = 0usize;
            for tr in tracks {
                if let Ok(cached) = stream::resolve_and_cache_full(
                    &tr.id,
                    creds.as_ref(),
                    itags,
                    max_cache,
                    false,
                    &proxy,
                )
                .await
                {
                    if downloader::export_cached_track(&cached, &dest, &tr.artist, &tr.title)
                        .is_ok()
                    {
                        ok += 1;
                    }
                }
            }
            let _ = tx.send(BgMsg::Toast(format!(
                "Descarga completada: {ok} pistas en {}",
                dest.display()
            )));
            ctx.request_repaint();
        });
    }

    fn render_artist_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(ar) = self.current_artist.clone() else {
            ui.spinner();
            return;
        };
        ui.label(RichText::new(&ar.name).size(28.0).strong());
        if !ar.subscribers.is_empty() {
            ui.label(RichText::new(&ar.subscribers).color(self.palette.text_muted));
        }
        ui.add_space(14.0);
        if !ar.top_songs.is_empty() {
            ui.label(RichText::new("Canciones populares").size(18.0).strong());
            self.render_track_list(ui, &ar.top_songs, ctx);
            ui.add_space(14.0);
        }
        self.render_shelves(ui, &ar.shelves, ctx);
    }

    fn render_shelves(&mut self, ui: &mut egui::Ui, shelves: &[Shelf], ctx: &egui::Context) {
        if shelves.is_empty() {
            if self.loading_page || self.searching {
                ui.spinner();
            } else {
                ui.label(
                    RichText::new("Sin contenido disponible.").color(self.palette.text_muted),
                );
            }
            return;
        }
        for shelf in shelves {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&shelf.title).size(20.0).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let state_id = ui.make_persistent_id(format!("shelf_off_{}", shelf.title));
                    let mut cur_off = ui.ctx().data_mut(|d| d.get_temp::<f32>(state_id).unwrap_or(0.0));
                    if ui.small_button(">").on_hover_text("Desplazar derecha").clicked() {
                        cur_off += 360.0;
                        ui.ctx().data_mut(|d| d.insert_temp(state_id, cur_off));
                    }
                    if ui.small_button("<").on_hover_text("Desplazar izquierda").clicked() {
                        cur_off = (cur_off - 360.0).max(0.0);
                        ui.ctx().data_mut(|d| d.insert_temp(state_id, cur_off));
                    }
                });
            });
            ui.add_space(6.0);
            let state_id = ui.make_persistent_id(format!("shelf_off_{}", shelf.title));
            let target_off = ui.ctx().data_mut(|d| d.get_temp::<f32>(state_id));
            let mut scroll = ScrollArea::horizontal().id_salt(format!("shelf_{}", shelf.title));
            if let Some(x) = target_off {
                scroll = scroll.horizontal_scroll_offset(x);
            }
            let out = scroll.show(ui, |ui| {
                ui.horizontal(|ui| {
                    for item in &shelf.items {
                        self.render_catalog_card(ui, item, ctx);
                    }
                });
            });
            ui.ctx()
                .data_mut(|d| d.insert_temp(state_id, out.state.offset.x));
            ui.add_space(18.0);
        }
    }

    fn render_catalog_card(&mut self, ui: &mut egui::Ui, item: &CatalogItem, ctx: &egui::Context) {
        let pal = self.palette;
        if !item.thumbnail.is_empty() {
            self.request_cover(&item.id, &item.thumbnail, false, ctx.clone());
        }
        let resp = Frame::none()
            .fill(Color32::TRANSPARENT)
            .rounding(Rounding::same(10.0))
            .inner_margin(4.0)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(164.0);
                    let cover_resp =
                        self.draw_cover(ui, &item.id, 164.0, item.kind == ItemKind::Artist);
                    if cover_resp.hovered() {
                        let p = ui.painter();
                        p.rect_filled(
                            cover_resp.rect,
                            Rounding::same(if item.kind == ItemKind::Artist {
                                82.0
                            } else {
                                8.0
                            }),
                            Color32::from_black_alpha(90),
                        );
                        let badge_center = cover_resp.rect.right_bottom() - vec2(24.0, 24.0);
                        p.circle_filled(badge_center, 18.0, pal.ytm_red);
                        icons::draw_icon(
                            p,
                            Rect::from_center_size(badge_center, vec2(15.0, 15.0)),
                            Icon::Play,
                            Color32::WHITE,
                        );
                    }
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(RichText::new(&item.title).size(13.5).strong()).truncate(),
                    );
                    if !item.subtitle.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&item.subtitle)
                                    .size(12.0)
                                    .color(pal.text_muted),
                            )
                            .truncate(),
                        );
                    }
                });
            })
            .response
            .interact(Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            self.open_catalog_item(item, ctx);
        }
    }

    fn render_track_list(&mut self, ui: &mut egui::Ui, tracks: &[Track], ctx: &egui::Context) {
        let pal = self.palette;
        for (idx, track) in tracks.iter().enumerate() {
            if !track.thumbnail.is_empty() {
                self.request_cover(&track.id, &track.thumbnail, false, ctx.clone());
            }
            let is_cur = self
                .current_track
                .as_ref()
                .is_some_and(|t| t.id == track.id);
            let fill = if is_cur {
                Color32::from_white_alpha(18)
            } else {
                Color32::TRANSPARENT
            };
            let mut row_clicked = false;
            let frame_resp = Frame::none()
                .fill(fill)
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::symmetric(10.0, 7.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let cov = self.draw_cover(ui, &track.id, 42.0, false);
                        ui.add_space(6.0);
                        let text_resp = ui
                            .vertical(|ui| {
                                ui.label(
                                    RichText::new(&track.title).size(13.5).color(if is_cur {
                                        pal.ytm_red
                                    } else {
                                        pal.text_primary
                                    }),
                                );
                                ui.label(
                                    RichText::new(&track.artist)
                                        .size(12.0)
                                        .color(pal.text_muted),
                                );
                            })
                            .response;
                        if cov.interact(Sense::click()).clicked()
                            || text_resp.interact(Sense::click()).clicked()
                        {
                            row_clicked = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let menu_btn =
                                icons::icon_button(ui, Icon::MoreVert, 14.0, pal.text_muted, true)
                                    .on_hover_text("Más opciones");
                            let popup_id =
                                ui.make_persistent_id(format!("trk_menu_{idx}_{}", track.id));
                            if menu_btn.clicked() {
                                ui.memory_mut(|m| m.toggle_popup(popup_id));
                            }
                            egui::popup::popup_below_widget(
                                ui,
                                popup_id,
                                &menu_btn,
                                egui::PopupCloseBehavior::CloseOnClick,
                                |ui| {
                                    ui.set_min_width(190.0);
                                    if ui.button("Reproducir a continuación").clicked() {
                                        let insert_at = self
                                            .queue_index
                                            .map(|i| (i + 1).min(self.queue.len()))
                                            .unwrap_or(0);
                                        self.queue.insert(insert_at, track.clone());
                                        self.push_toast("Añadida como siguiente pista");
                                    }
                                    if ui.button("Añadir a la cola").clicked() {
                                        self.queue.push(track.clone());
                                        self.push_toast("Añadida a la cola");
                                    }
                                    if ui.button("Iniciar radio").clicked() {
                                        self.play_tracks(vec![track.clone()], 0, ctx.clone());
                                        self.start_radio(track.id.clone(), false, ctx.clone());
                                    }
                                    if self.active_creds().is_some()
                                        && ui.button("Añadir a playlist…").clicked()
                                    {
                                        self.playlist_picker_track = Some(track.clone());
                                    }
                                    if let Some(ref aid) = track.artist_id {
                                        if ui.button("Ir al artista").clicked() {
                                            self.navigate(Route::Artist(aid.clone()), ctx);
                                        }
                                    }
                                    if let Some(ref bid) = track.album_id {
                                        if ui.button("Ir al álbum").clicked() {
                                            self.navigate(Route::Album(bid.clone()), ctx);
                                        }
                                    }
                                    if ui.button("Descargar audio").clicked() {
                                        self.download_track(track.clone(), ctx.clone());
                                    }
                                    if ui.button("Copiar enlace").clicked() {
                                        ctx.copy_text(format!(
                                            "https://music.youtube.com/watch?v={}",
                                            track.id
                                        ));
                                        self.push_toast("Enlace copiado");
                                    }
                                },
                            );
                            ui.label(
                                RichText::new(&track.duration_label)
                                    .size(12.0)
                                    .color(pal.text_muted),
                            );
                        });
                    });
                });
            let resp = frame_resp
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if row_clicked || resp.clicked() {
                self.play_tracks(tracks.to_vec(), idx, ctx.clone());
            }
        }
    }

    fn draw_cover(&self, ui: &mut egui::Ui, id: &str, size: f32, circular: bool) -> egui::Response {
        let rounding = if circular {
            Rounding::same(size / 2.0)
        } else {
            Rounding::same(8.0)
        };
        if let Some(tex) = self.textures.get(id) {
            ui.add(
                egui::Image::new(tex)
                    .fit_to_exact_size(Vec2::splat(size))
                    .rounding(rounding),
            )
        } else {
            let bg = theme::placeholder_color(id);
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, rounding, bg);
            p.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "♪",
                egui::FontId::proportional((size * 0.35).max(14.0)),
                self.palette.text_muted,
            );
            resp
        }
    }
}

fn should_accept_engine_position(
    pending_resume: bool,
    seek_lock_until: Option<Instant>,
    now: Instant,
) -> bool {
    !pending_resume && seek_lock_until.is_none_or(|until| now >= until)
}

fn expanded_media_dimensions(col_w: f32, col_h: f32, is_video: bool) -> (f32, f32) {
    if is_video {
        let mut vid_w = (col_w * 0.90).clamp(280.0, 780.0);
        let mut vid_h = vid_w * 9.0 / 16.0;
        let max_h = (col_h - 190.0).max(170.0);
        if vid_h > max_h {
            vid_h = max_h;
            vid_w = (vid_h * 16.0 / 9.0).clamp(220.0, col_w * 0.92);
            vid_h = vid_w * 9.0 / 16.0;
        }
        (vid_w, vid_h)
    } else {
        let max_cov_h = (col_h - 255.0).max(200.0);
        let cov_size = (col_w * 0.80).min(max_cov_h).clamp(220.0, 440.0);
        (cov_size, cov_size)
    }
}

fn fmt_dur(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

/// Dibuja un halo radial suave mediante malla de triángulos hacia `TRANSPARENT` (sin borde duro).
fn paint_radial_glow(p: &egui::Painter, center: egui::Pos2, radius: f32, a: AmbientColor) {
    const SEGMENTS: usize = 48;
    let r = (a.r * 190.0).clamp(0.0, 255.0) as u8;
    let g = (a.g * 190.0).clamp(0.0, 255.0) as u8;
    let b = (a.b * 190.0).clamp(0.0, 255.0) as u8;
    let c_inner = Color32::from_rgba_unmultiplied(r, g, b, 92);
    let c_mid = Color32::from_rgba_unmultiplied(r, g, b, 34);
    let c_outer = Color32::TRANSPARENT;

    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, c_inner);
    let mid_r = radius * 0.55;
    for i in 0..=SEGMENTS {
        let ang = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let (sin, cos) = ang.sin_cos();
        mesh.colored_vertex(pos2(center.x + cos * mid_r, center.y + sin * mid_r), c_mid);
        mesh.colored_vertex(pos2(center.x + cos * radius, center.y + sin * radius), c_outer);
    }
    for i in 0..SEGMENTS {
        let m0 = 1 + (i * 2) as u32;
        let o0 = m0 + 1;
        let m1 = m0 + 2;
        let o1 = m0 + 3;
        mesh.add_triangle(0, m0, m1);
        mesh.add_triangle(m0, o0, o1);
        mesh.add_triangle(m0, o1, m1);
    }
    p.add(egui::Shape::mesh(mesh));
}

/// Pinta subtítulos estilo CC superpuestos dentro de la parte inferior del vídeo.
fn paint_cc_overlay(p: &egui::Painter, video_rect: Rect, text: &str) {
    paint_cc_overlay_offset(p, video_rect, text, 14.0);
}

fn paint_cc_overlay_offset(p: &egui::Painter, video_rect: Rect, text: &str, bottom_offset: f32) {
    let font = egui::FontId::proportional((video_rect.width() * 0.032).clamp(13.0, 19.0));
    let galley = p.layout(text.to_string(), font, Color32::WHITE, video_rect.width() * 0.86);
    let pad = vec2(10.0, 4.0);
    let box_size = galley.size() + pad * 2.0;
    let center = pos2(
        video_rect.center().x,
        video_rect.bottom() - box_size.y * 0.5 - bottom_offset,
    );
    let bg_rect = Rect::from_center_size(center, box_size);
    p.rect_filled(bg_rect, Rounding::same(6.0), Color32::from_black_alpha(178));
    p.galley(bg_rect.min + pad, galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_position_blocked_during_seek_lock_and_pending_resume() {
        let now = Instant::now();
        assert!(should_accept_engine_position(false, None, now));
        assert!(!should_accept_engine_position(true, None, now));
        assert!(!should_accept_engine_position(
            false,
            Some(now + Duration::from_millis(200)),
            now
        ));
        assert!(should_accept_engine_position(
            false,
            Some(now - Duration::from_millis(1)),
            now
        ));
        assert!(!should_accept_engine_position(
            true,
            Some(now - Duration::from_millis(1)),
            now
        ));
    }

    #[test]
    fn expanded_media_dimensions_video_preserves_16_9_and_width_band() {
        let (w, h) = expanded_media_dimensions(600.0, 720.0, true);
        assert!((w - 540.0).abs() < 0.01);
        assert!(((w / h) - (16.0 / 9.0)).abs() < 0.01);

        let (sw, sh) = expanded_media_dimensions(600.0, 380.0, true);
        assert!(sh <= 190.5);
        assert!(((sw / sh) - (16.0 / 9.0)).abs() < 0.01);
    }

    #[test]
    fn expanded_media_dimensions_song_is_square_and_clamped() {
        let (w, h) = expanded_media_dimensions(520.0, 760.0, false);
        assert_eq!(w, h);
        assert!((w - 416.0).abs() < 0.01);

        let (bw, bh) = expanded_media_dimensions(900.0, 1000.0, false);
        assert_eq!(bw, 440.0);
        assert_eq!(bh, 440.0);

        let (mw, mh) = expanded_media_dimensions(240.0, 360.0, false);
        assert_eq!(mw, 220.0);
        assert_eq!(mh, 220.0);
    }
}
