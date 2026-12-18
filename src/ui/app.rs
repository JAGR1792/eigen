//! Aplicación principal de Eigen (`eframe::App`), integrando OAuth persistente,
//! InnerTube (`ytmusic`) y reproducción nativa (`AudioEngine` + resolvedor multi-cliente).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc,
};
use std::time::{Duration, Instant};

use egui::{
    pos2, vec2, Align, Button, Color32, ColorImage, Frame, Key, Layout, Margin, Rect, RichText,
    Rounding, ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};

use crate::auth::{
    self, authenticate_interactive, delete_browser_session, delete_tokens, ensure_valid_tokens,
    fetch_userinfo, load_browser_session, open_ytmusic_in_browser, revoke_token,
    save_browser_session, save_tokens, scan_ytm_browser_session, AuthUiEvent, AuthUiState,
    BrowserSession, GoogleProfile, OAuthConfig, TokenBundle,
};
use crate::error::AuthError;
use crate::platform::{self, os_media::MediaHandle, MediaCommand, MediaFeed};
use crate::player::{stream, AudioEngine};
use crate::ui::icons::{self, Icon};
use crate::ui::theme::{self, AmbientColor, DARK};
use crate::ytmusic::{
    ArtistPage, AuthCreds, CatalogItem, ItemKind, LikeStatus, LyricsPage, PlaylistPage,
    SearchFilter, Shelf, Track, YtMusicClient,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Home,
    Explore,
    Library,
    Search,
    Playlist(String),
    Artist(String),
    Account,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrawerTab {
    Queue,
    Lyrics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LibraryTab {
    Playlists,
    Likes,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepeatMode {
    Off,
    All,
    One,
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
    HomeLoaded(Result<(Vec<Shelf>, Vec<String>), String>),
    ExploreLoaded(Result<Vec<Shelf>, String>),
    LibraryLoaded {
        playlists: Result<Vec<CatalogItem>, String>,
        likes: Result<Vec<Track>, String>,
        history: Result<Vec<Track>, String>,
    },
    SearchFinished(Result<Vec<Shelf>, String>),
    PlaylistLoaded(Result<PlaylistPage, String>),
    ArtistLoaded(Result<ArtistPage, String>),
    LyricsLoaded(Result<Option<LyricsPage>, String>),
    RatedSong(Result<LikeStatus, String>),
    WatchLoaded(Result<Vec<Track>, String>),
    TrackPrepared {
        track: Track,
        result: Result<PathBuf, String>,
    },
    CoverLoaded {
        id: String,
        bytes: Vec<u8>,
        set_ambient: bool,
    },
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
    show_queue: bool,
    drawer_tab: DrawerTab,
    library_tab: LibraryTab,
    search_filter: SearchFilter,
    focus_search: bool,

    query: String,
    searching: bool,
    loading_page: bool,
    home_shelves: Vec<Shelf>,
    home_moods: Vec<String>,
    explore_shelves: Vec<Shelf>,
    search_shelves: Vec<Shelf>,
    library_playlists: Vec<CatalogItem>,
    library_likes: Vec<Track>,
    library_history: Vec<Track>,
    current_playlist: Option<PlaylistPage>,
    current_artist: Option<ArtistPage>,
    current_lyrics: Option<LyricsPage>,
    current_like: LikeStatus,

    textures: HashMap<String, TextureHandle>,
    loading_covers: HashSet<String>,
    ambient: Option<AmbientColor>,

    engine: Option<AudioEngine>,
    engine_error: Option<String>,
    playback_error: String,
    media_handle: MediaHandle,
    queue: Vec<Track>,
    queue_index: Option<usize>,
    current_track: Option<Track>,
    is_playing: bool,
    preparing_track: bool,
    position: Duration,
    duration: Duration,
    volume: f64,
    muted: bool,
    repeat: RepeatMode,

    ram_mb: Option<f64>,
    last_mem_poll: Instant,
    last_media_poll: Instant,
}

impl PearRustApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply_theme(&cc.egui_ctx);

        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime"),
        );
        let ytm = YtMusicClient::new("es").expect("reqwest client");
        let (tx, rx) = mpsc::channel();
        let (engine, engine_error) = match AudioEngine::new() {
            Ok(e) => (Some(e), None),
            Err(e) => (None, Some(e.to_string())),
        };

        let mut app = Self {
            rt,
            ytm,
            tx,
            rx,
            oauth_config: OAuthConfig::from_env(),
            auth_state: AuthUiState::SignedOut,
            tokens: None,
            browser_session: None,
            auth_cancel: Arc::new(AtomicBool::new(false)),
            route: Route::Home,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            show_sidebar: true,
            show_queue: false,
            drawer_tab: DrawerTab::Queue,
            library_tab: LibraryTab::Playlists,
            search_filter: SearchFilter::All,
            focus_search: false,
            query: String::new(),
            searching: false,
            loading_page: false,
            home_shelves: Vec::new(),
            home_moods: Vec::new(),
            explore_shelves: Vec::new(),
            search_shelves: Vec::new(),
            library_playlists: Vec::new(),
            library_likes: Vec::new(),
            library_history: Vec::new(),
            current_playlist: None,
            current_artist: None,
            current_lyrics: None,
            current_like: LikeStatus::Indifferent,
            textures: HashMap::new(),
            loading_covers: HashSet::new(),
            ambient: None,
            engine,
            engine_error,
            playback_error: String::new(),
            media_handle: MediaHandle::spawn(),
            queue: Vec::new(),
            queue_index: None,
            current_track: None,
            is_playing: false,
            preparing_track: false,
            position: Duration::ZERO,
            duration: Duration::ZERO,
            volume: 0.85,
            muted: false,
            repeat: RepeatMode::Off,
            ram_mb: platform::process_ram_mb(),
            last_mem_poll: Instant::now(),
            last_media_poll: Instant::now(),
        };

        if let Some(eng) = &app.engine {
            eng.set_volume(app.volume);
        }
        app.restore_session(cc.egui_ctx.clone());
        app.load_home(cc.egui_ctx.clone());
        app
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

            // Flujo estilo Epic sin Google Cloud Console: abre YouTube Music en el navegador
            // si no hay sesión previa y espera hasta detectar la sesión automáticamente.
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
        self.library_playlists.clear();
        self.library_likes.clear();
        self.library_history.clear();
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
        match next {
            Route::Home if self.home_shelves.is_empty() => self.load_home(ctx.clone()),
            Route::Explore if self.explore_shelves.is_empty() => self.load_explore(ctx.clone()),
            Route::Library => self.load_library(ctx.clone()),
            Route::Playlist(id) => self.load_playlist(id, ctx.clone()),
            Route::Artist(id) => self.load_artist(id, ctx.clone()),
            _ => {}
        }
    }

    fn go_back(&mut self, ctx: &egui::Context) {
        if let Some(prev) = self.history_back.pop() {
            let cur = std::mem::replace(&mut self.route, prev.clone());
            self.history_forward.push(cur);
            if let Route::Playlist(id) = prev {
                self.load_playlist(id, ctx.clone());
            }
        }
    }

    fn go_forward(&mut self, ctx: &egui::Context) {
        if let Some(next) = self.history_forward.pop() {
            let cur = std::mem::replace(&mut self.route, next.clone());
            self.history_back.push(cur);
            if let Route::Playlist(id) = next {
                self.load_playlist(id, ctx.clone());
            }
        }
    }

    fn load_home(&mut self, ctx: egui::Context) {
        self.loading_page = true;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = ytm
                .home_with_moods(creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::HomeLoaded(res));
            ctx.request_repaint();
        });
    }

    fn load_explore(&mut self, ctx: egui::Context) {
        self.loading_page = true;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = ytm.explore(creds.as_ref()).await.map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::ExploreLoaded(res));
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
            let playlists = ytm.library_playlists(&creds).await.map_err(|e| e.to_string());
            let likes = ytm.liked_songs(&creds).await.map_err(|e| e.to_string());
            let history = ytm.history(&creds).await.map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::LibraryLoaded {
                playlists,
                likes,
                history,
            });
            ctx.request_repaint();
        });
    }

    fn run_search(&mut self, ctx: egui::Context) {
        let q = self.query.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.searching = true;
        self.route = Route::Search;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let filter = self.search_filter;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = ytm
                .search(&q, filter, creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::SearchFinished(res));
            ctx.request_repaint();
        });
    }

    fn load_playlist(&mut self, id: String, ctx: egui::Context) {
        self.loading_page = true;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = ytm
                .playlist(&id, creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::PlaylistLoaded(res));
            ctx.request_repaint();
        });
    }

    fn load_artist(&mut self, id: String, ctx: egui::Context) {
        self.loading_page = true;
        let ytm = self.ytm.clone();
        let creds = self.active_creds();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = ytm
                .artist(&id, creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::ArtistLoaded(res));
            ctx.request_repaint();
        });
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
                };
                self.play_tracks(vec![track.clone()], 0, ctx.clone());
                let ytm = self.ytm.clone();
                let creds = self.active_creds();
                let tx = self.tx.clone();
                let ctx_w = ctx.clone();
                self.rt.spawn(async move {
                    let res = ytm
                        .watch_playlist(&track.id, creds.as_ref())
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgMsg::WatchLoaded(res));
                    ctx_w.request_repaint();
                });
            }
            ItemKind::Playlist | ItemKind::Album => {
                self.navigate(Route::Playlist(item.id.clone()), ctx);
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
        self.queue = tracks;
        self.queue_index = Some(index);
        self.play_current_index(ctx);
    }

    fn play_current_index(&mut self, ctx: egui::Context) {
        let Some(idx) = self.queue_index else {
            return;
        };
        let Some(track) = self.queue.get(idx).cloned() else {
            return;
        };
        self.current_track = Some(track.clone());
        self.preparing_track = true;
        self.playback_error.clear();
        self.is_playing = false;
        self.position = Duration::ZERO;
        self.duration = track.length;
        self.current_lyrics = None;
        self.current_like = LikeStatus::Indifferent;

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

        let tx = self.tx.clone();
        let creds = self.active_creds();
        let next_id = self.queue.get(idx + 1).map(|t| t.id.clone());
        self.rt.spawn(async move {
            let result = stream::resolve_and_cache(&track.id, creds.as_ref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgMsg::TrackPrepared { track, result });
            ctx.request_repaint();
            if let Some(nid) = next_id {
                let _ = stream::resolve_and_cache(&nid, creds.as_ref()).await;
            }
        });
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
        } else if let Some(eng) = &self.engine {
            eng.stop();
            self.is_playing = false;
        }
    }

    fn prev_track(&mut self, ctx: egui::Context) {
        if self.position.as_secs() > 3 {
            if let Some(eng) = &self.engine {
                eng.seek(Duration::ZERO);
            }
            return;
        }
        if let Some(idx) = self.queue_index {
            if idx > 0 {
                self.queue_index = Some(idx - 1);
                self.play_current_index(ctx);
            }
        }
    }

    fn toggle_play_pause(&mut self) {
        let Some(eng) = &self.engine else {
            return;
        };
        if eng.is_playing() {
            eng.pause();
            self.is_playing = false;
        } else if eng.is_paused() {
            eng.resume();
            self.is_playing = true;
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
            if let Some(bytes) = ytm.thumbnail_bytes(&url).await {
                let _ = tx.send(BgMsg::CoverLoaded {
                    id,
                    bytes,
                    set_ambient,
                });
                ctx.request_repaint();
            }
        });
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
                    if let Ok((shelves, moods)) = res {
                        self.home_shelves = shelves;
                        self.home_moods = moods;
                    }
                }
                BgMsg::ExploreLoaded(res) => {
                    self.loading_page = false;
                    if let Ok(shelves) = res {
                        self.explore_shelves = shelves;
                    }
                }
                BgMsg::LibraryLoaded {
                    playlists,
                    likes,
                    history,
                } => {
                    self.loading_page = false;
                    if let Ok(p) = playlists {
                        self.library_playlists = p;
                    }
                    if let Ok(l) = likes {
                        self.library_likes = l;
                    }
                    if let Ok(h) = history {
                        self.library_history = h;
                    }
                }
                BgMsg::SearchFinished(res) => {
                    self.searching = false;
                    if let Ok(shelves) = res {
                        self.search_shelves = shelves;
                    }
                }
                BgMsg::PlaylistLoaded(res) => {
                    self.loading_page = false;
                    if let Ok(mut pl) = res {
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
                BgMsg::ArtistLoaded(res) => {
                    self.loading_page = false;
                    if let Ok(ar) = res {
                        self.current_artist = Some(ar);
                    }
                }
                BgMsg::LyricsLoaded(Ok(lyr)) => {
                    self.current_lyrics = lyr;
                }
                BgMsg::LyricsLoaded(Err(_)) => {}
                BgMsg::RatedSong(Ok(st)) => {
                    self.current_like = st;
                }
                BgMsg::RatedSong(Err(_)) => {}
                BgMsg::WatchLoaded(Ok(tracks)) => {
                    if let Some(cur) = &self.current_track {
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
                BgMsg::WatchLoaded(Err(_)) => {}
                BgMsg::TrackPrepared { track, result } => {
                    self.preparing_track = false;
                    match result {
                        Ok(path) => {
                            if let Some(eng) = &self.engine {
                                match eng.play_file(&path) {
                                    Ok(()) => {
                                        self.playback_error.clear();
                                        self.is_playing = true;
                                        self.media_handle.send(MediaFeed::Track {
                                            id: track.id,
                                            title: track.title,
                                            artist: track.artist,
                                            album: track.album,
                                            art: track.thumbnail,
                                            length_micros: track.length.as_micros() as i64,
                                        });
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
                        self.textures.insert(id, tex);
                    }
                }
            }
        }

        for cmd in self.media_handle.poll() {
            match cmd {
                MediaCommand::Toggle => self.toggle_play_pause(),
                MediaCommand::Play => {
                    if let Some(eng) = &self.engine {
                        eng.resume();
                        self.is_playing = true;
                    }
                }
                MediaCommand::Pause => {
                    if let Some(eng) = &self.engine {
                        eng.pause();
                        self.is_playing = false;
                    }
                }
                MediaCommand::Next => self.next_track(ctx.clone()),
                MediaCommand::Previous => self.prev_track(ctx.clone()),
                MediaCommand::Stop => {
                    if let Some(eng) = &self.engine {
                        eng.stop();
                        self.is_playing = false;
                    }
                }
                MediaCommand::SeekToMicros(m) => {
                    if let Some(eng) = &self.engine {
                        eng.seek(Duration::from_micros(m.max(0) as u64));
                    }
                }
                MediaCommand::SeekByMicros(d) => {
                    let target = if d >= 0 {
                        self.position.saturating_add(Duration::from_micros(d as u64))
                    } else {
                        self.position
                            .saturating_sub(Duration::from_micros((-d) as u64))
                    };
                    if let Some(eng) = &self.engine {
                        eng.seek(target);
                    }
                }
                MediaCommand::Volume(v) => {
                    self.volume = v.clamp(0.0, 1.0);
                    if let Some(eng) = &self.engine {
                        eng.set_volume(self.volume);
                    }
                }
            }
        }

        if let Some(eng) = &self.engine {
            if let Some(pos) = eng.position() {
                self.position = pos;
            }
            if let Some(dur) = eng.duration() {
                self.duration = dur;
            }
            if !self.preparing_track && (eng.is_playing() || eng.is_paused()) {
                self.is_playing = eng.is_playing();
            }
            if eng.take_eos().unwrap_or(false) {
                self.next_track(ctx.clone());
            }
        }

        if self.last_mem_poll.elapsed() >= Duration::from_secs(3) {
            self.last_mem_poll = Instant::now();
            self.ram_mb = platform::process_ram_mb();
        }
        if self.last_media_poll.elapsed() >= Duration::from_millis(500) {
            self.last_media_poll = Instant::now();
            self.media_handle.send(MediaFeed::Status(self.is_playing));
            self.media_handle
                .send(MediaFeed::PositionMicros(self.position.as_micros() as i64));
        }

        if self.is_playing
            || self.preparing_track
            || matches!(
                self.auth_state,
                AuthUiState::AwaitingBrowser | AuthUiState::LoadingSession
            )
        {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        ctx.input(|i| {
            if i.key_pressed(Key::Space) || i.key_pressed(Key::K) {
                self.toggle_play_pause();
            } else if i.key_pressed(Key::N) {
                self.next_track(ctx.clone());
            } else if i.key_pressed(Key::P) {
                self.prev_track(ctx.clone());
            } else if i.key_pressed(Key::M) {
                self.muted = !self.muted;
                if let Some(eng) = &self.engine {
                    eng.set_volume(if self.muted { 0.0 } else { self.volume });
                }
            } else if (i.modifiers.ctrl && i.key_pressed(Key::K)) || i.key_pressed(Key::Slash) {
                self.focus_search = true;
            }
        });
    }
}

impl eframe::App for PearRustApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background(ctx);
        self.handle_shortcuts(ctx);
        self.render_top_bar(ctx);
        self.render_player_bar(ctx);
        if self.show_sidebar {
            self.render_sidebar(ctx);
        }
        if self.show_queue {
            self.render_queue_drawer(ctx);
        }
        self.render_central(ctx);
    }
}

impl PearRustApp {
    fn render_top_bar(&mut self, ctx: &egui::Context) {
        let bg = self.ambient.map(|a| a.surface_tint()).unwrap_or(DARK.bg);
        egui::TopBottomPanel::top("top_bar")
            .frame(
                Frame::none()
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, DARK.hairline))
                    .inner_margin(Margin::symmetric(16.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if icons::icon_button(ui, Icon::Menu, 17.0, DARK.text_secondary, true).clicked()
                    {
                        self.show_sidebar = !self.show_sidebar;
                    }
                    icons::ytm_brand_badge(ui);
                    ui.label(RichText::new("Eigen").size(18.0).strong());
                    ui.add_space(6.0);
                    ui.add_enabled_ui(!self.history_back.is_empty(), |ui| {
                        if icons::icon_button(ui, Icon::Back, 15.0, DARK.text_secondary, true)
                            .clicked()
                        {
                            self.go_back(ctx);
                        }
                    });
                    ui.add_enabled_ui(!self.history_forward.is_empty(), |ui| {
                        if icons::icon_button(ui, Icon::Forward, 15.0, DARK.text_secondary, true)
                            .clicked()
                        {
                            self.go_forward(ctx);
                        }
                    });
                    ui.add_space(12.0);

                    Frame::none()
                        .fill(DARK.pill)
                        .stroke(Stroke::new(1.0_f32, DARK.hairline))
                        .rounding(Rounding::same(18.0))
                        .inner_margin(Margin::symmetric(12.0, 4.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                icons::draw_icon(
                                    ui.painter(),
                                    Rect::from_center_size(
                                        ui.cursor().min + vec2(8.0, 12.0),
                                        vec2(14.0, 14.0),
                                    ),
                                    Icon::Search,
                                    DARK.text_muted,
                                );
                                ui.add_space(20.0);
                                let resp = ui.add_sized(
                                    [280.0, 24.0],
                                    egui::TextEdit::singleline(&mut self.query)
                                        .frame(false)
                                        .hint_text("Buscar canciones, álbumes, artistas..."),
                                );
                                if self.focus_search {
                                    resp.request_focus();
                                    self.focus_search = false;
                                }
                                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                    self.run_search(ctx.clone());
                                }
                            });
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (label, fill, fg) = match &self.auth_state {
                            AuthUiState::Authenticated(p) => (
                                p.given_name
                                    .as_deref()
                                    .or(p.name.as_deref())
                                    .unwrap_or("Cuenta")
                                    .to_string(),
                                DARK.pill,
                                Color32::WHITE,
                            ),
                            AuthUiState::AwaitingBrowser => {
                                ("Conectando…".into(), DARK.google_blue, Color32::WHITE)
                            }
                            _ => ("Acceder".into(), Color32::WHITE, Color32::BLACK),
                        };
                        if ui
                            .add(
                                Button::new(RichText::new(label).color(fg).strong())
                                    .fill(fill)
                                    .rounding(Rounding::same(18.0)),
                            )
                            .clicked()
                        {
                            self.navigate(Route::Account, ctx);
                        }

                        if let Some(mb) = self.ram_mb {
                            Frame::none()
                                .fill(DARK.surface)
                                .rounding(Rounding::same(14.0))
                                .inner_margin(Margin::symmetric(10.0, 5.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!("{mb:.1} MB"))
                                            .size(11.5)
                                            .color(DARK.text_muted),
                                    );
                                });
                        }
                    });
                });
            });
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("sidebar")
            .resizable(false)
            .default_width(220.0)
            .frame(
                Frame::none()
                    .fill(DARK.sidebar)
                    .stroke(Stroke::new(1.0_f32, DARK.hairline))
                    .inner_margin(Margin::same(12.0)),
            )
            .show(ctx, |ui| {
                let nav_items = [
                    (Icon::Home, "Inicio", Route::Home),
                    (Icon::Explore, "Explorar", Route::Explore),
                    (Icon::Library, "Biblioteca", Route::Library),
                    (Icon::User, "Cuenta", Route::Account),
                ];
                for (icon, label, target) in nav_items {
                    let active = self.route == target;
                    let fill = if active { DARK.pill } else { Color32::TRANSPARENT };
                    let text_col = if active { DARK.text_primary } else { DARK.text_secondary };
                    let resp = Frame::none()
                        .fill(fill)
                        .rounding(Rounding::same(8.0))
                        .inner_margin(Margin::symmetric(10.0, 8.0))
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
                                ui.label(RichText::new(label).size(14.0).color(text_col));
                            });
                        })
                        .response
                        .interact(Sense::click());
                    if resp.clicked() {
                        self.navigate(target, ctx);
                    }
                }

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(RichText::new("TUS PLAYLISTS").size(11.0).color(DARK.text_muted));
                ScrollArea::vertical().show(ui, |ui| {
                    let lists = self.library_playlists.clone();
                    if lists.is_empty() {
                        ui.label(
                            RichText::new("Inicia sesión para cargar tus playlists.")
                                .size(12.0)
                                .color(DARK.text_muted),
                        );
                    } else {
                        for pl in lists {
                            let resp = Frame::none()
                                .fill(if self.route == Route::Playlist(pl.id.clone()) {
                                    DARK.pill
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
                                                .color(DARK.text_secondary),
                                        )
                                        .truncate(),
                                    );
                                })
                                .response
                                .interact(Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.clicked() {
                                self.navigate(Route::Playlist(pl.id), ctx);
                            }
                        }
                    }
                });
            });
    }

    fn render_queue_drawer(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("queue_drawer")
            .resizable(true)
            .default_width(300.0)
            .frame(
                Frame::none()
                    .fill(DARK.sidebar)
                    .stroke(Stroke::new(1.0_f32, DARK.hairline))
                    .inner_margin(Margin::same(14.0)),
            )
            .show(ctx, |ui| {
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
                        if self.current_lyrics.is_none() {
                            if let Some(t) = &self.current_track {
                                let ytm = self.ytm.clone();
                                let creds = self.active_creds();
                                let tx = self.tx.clone();
                                let vid = t.id.clone();
                                let ctx_l = ctx.clone();
                                self.rt.spawn(async move {
                                    let res = ytm
                                        .lyrics(&vid, creds.as_ref())
                                        .await
                                        .map_err(|e| e.to_string());
                                    let _ = tx.send(BgMsg::LyricsLoaded(res));
                                    ctx_l.request_repaint();
                                });
                            }
                        }
                    }
                });
                ui.separator();
                ScrollArea::vertical().show(ui, |ui| match self.drawer_tab {
                    DrawerTab::Queue => {
                        let q = self.queue.clone();
                        for (idx, t) in q.iter().enumerate() {
                            let is_cur = self.queue_index == Some(idx);
                            if ui
                                .add_sized(
                                    [ui.available_width(), 38.0],
                                    Button::new(
                                        RichText::new(format!("{} — {}", t.title, t.artist))
                                            .size(12.5)
                                            .color(if is_cur {
                                                DARK.ytm_red
                                            } else {
                                                DARK.text_primary
                                            }),
                                    )
                                    .fill(if is_cur {
                                        DARK.pill
                                    } else {
                                        Color32::TRANSPARENT
                                    }),
                                )
                                .clicked()
                            {
                                self.queue_index = Some(idx);
                                self.play_current_index(ctx.clone());
                            }
                        }
                    }
                    DrawerTab::Lyrics => {
                        if let Some(lyr) = &self.current_lyrics {
                            ui.label(RichText::new(&lyr.text).size(13.5));
                            if !lyr.source.is_empty() {
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new(&lyr.source)
                                        .size(11.5)
                                        .color(DARK.text_muted),
                                );
                            }
                        } else {
                            ui.label(
                                RichText::new("Sin letra disponible para esta pista.")
                                    .color(DARK.text_muted),
                            );
                        }
                    }
                });
            });
    }

    fn render_player_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("player_bar")
            .frame(Frame::none().fill(DARK.player_bar).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                let total_secs = self.duration.as_secs_f32().max(1.0);
                let pos_secs = self.position.as_secs_f32().min(total_secs);
                let frac = (pos_secs / total_secs).clamp(0.0, 1.0);
                let (bar_rect, bar_resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::click_and_drag());
                let hovered = bar_resp.hovered() || bar_resp.dragged();
                let track_h = if hovered { 4.5 } else { 2.5 };
                let track_rect = Rect::from_min_max(
                    bar_rect.left_top(),
                    pos2(bar_rect.right(), bar_rect.top() + track_h),
                );
                let p = ui.painter();
                p.rect_filled(track_rect, 0.0, Color32::from_white_alpha(38));
                let filled_w = track_rect.width() * frac;
                p.rect_filled(
                    Rect::from_min_size(track_rect.min, vec2(filled_w, track_h)),
                    0.0,
                    DARK.ytm_red,
                );
                if hovered {
                    p.circle_filled(
                        pos2(track_rect.left() + filled_w, track_rect.center().y),
                        6.0,
                        DARK.ytm_red,
                    );
                }
                if bar_resp.clicked() || bar_resp.dragged() {
                    if let Some(pointer) = bar_resp.interact_pointer_pos() {
                        let new_frac =
                            ((pointer.x - bar_rect.left()) / bar_rect.width()).clamp(0.0, 1.0);
                        if let Some(eng) = &self.engine {
                            eng.seek(Duration::from_secs_f32(new_frac * total_secs));
                        }
                    }
                }

                Frame::none()
                    .inner_margin(Margin::symmetric(16.0, 8.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if icons::icon_button(ui, Icon::Prev, 16.0, DARK.text_secondary, true)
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
                                ui.allocate_exact_size(vec2(38.0, 38.0), Sense::click());
                            ui.painter().circle_filled(play_rect.center(), 18.0, Color32::WHITE);
                            icons::draw_icon(
                                ui.painter(),
                                Rect::from_center_size(play_rect.center(), vec2(15.0, 15.0)),
                                play_icon,
                                Color32::BLACK,
                            );
                            if play_resp.clicked() {
                                self.toggle_play_pause();
                            }
                            if icons::icon_button(ui, Icon::Next, 16.0, DARK.text_secondary, true)
                                .clicked()
                            {
                                self.next_track(ctx.clone());
                            }
                            ui.label(
                                RichText::new(format!(
                                    "{} / {}",
                                    fmt_dur(self.position),
                                    fmt_dur(self.duration)
                                ))
                                .size(11.5)
                                .color(DARK.text_muted),
                            );
                            ui.add_space(20.0);
                            if let Some(t) = &self.current_track {
                                self.draw_cover(ui, &t.id, 44.0, false);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&t.title).size(13.5).strong());
                                    ui.label(
                                        RichText::new(&t.artist)
                                            .size(12.0)
                                            .color(DARK.text_muted),
                                    );
                                });
                                if let Some(creds) = self.active_creds() {
                                    let liked = self.current_like == LikeStatus::Like;
                                    if ui
                                        .add(
                                            Button::new(
                                                RichText::new(if liked { "♥" } else { "♡" })
                                                    .color(if liked {
                                                        DARK.ytm_red
                                                    } else {
                                                        DARK.text_secondary
                                                    }),
                                            )
                                            .fill(Color32::TRANSPARENT),
                                        )
                                        .clicked()
                                    {
                                        let next_st = if liked {
                                            LikeStatus::Indifferent
                                        } else {
                                            LikeStatus::Like
                                        };
                                        let ytm = self.ytm.clone();
                                        let tx = self.tx.clone();
                                        let vid = t.id.clone();
                                        let ctx_r = ctx.clone();
                                        self.rt.spawn(async move {
                                            let res = ytm
                                                .rate_song(&vid, next_st, &creds)
                                                .await
                                                .map_err(|e| e.to_string());
                                            let _ = tx.send(BgMsg::RatedSong(res));
                                            ctx_r.request_repaint();
                                        });
                                    }
                                }
                            } else {
                                ui.label(
                                    RichText::new("Elige una canción para empezar")
                                        .size(13.0)
                                        .color(DARK.text_muted),
                                );
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let qcol = if self.show_queue {
                                    DARK.ytm_red
                                } else {
                                    DARK.text_secondary
                                };
                                if icons::icon_button(ui, Icon::Queue, 17.0, qcol, true).clicked()
                                {
                                    self.show_queue = !self.show_queue;
                                }
                                let mut vol = if self.muted { 0.0 } else { self.volume as f32 };
                                let (vrect, vresp) =
                                    ui.allocate_exact_size(vec2(78.0, 18.0), Sense::click_and_drag());
                                let vp = ui.painter();
                                let vbar = Rect::from_center_size(vrect.center(), vec2(vrect.width(), 3.5));
                                vp.rect_filled(vbar, 2.0, Color32::from_white_alpha(60));
                                let vfill = vbar.width() * vol.clamp(0.0, 1.0);
                                vp.rect_filled(
                                    Rect::from_min_size(vbar.min, vec2(vfill, 3.5)),
                                    2.0,
                                    Color32::WHITE,
                                );
                                vp.circle_filled(
                                    pos2(vbar.left() + vfill, vbar.center().y),
                                    if vresp.hovered() || vresp.dragged() { 6.0 } else { 4.5 },
                                    Color32::WHITE,
                                );
                                if vresp.clicked() || vresp.dragged() {
                                    if let Some(pt) = vresp.interact_pointer_pos() {
                                        vol = ((pt.x - vbar.left()) / vbar.width()).clamp(0.0, 1.0);
                                        self.volume = vol as f64;
                                        self.muted = vol == 0.0;
                                        if let Some(eng) = &self.engine {
                                            eng.set_volume(self.volume);
                                        }
                                    }
                                }
                                let vicon = if self.muted {
                                    Icon::VolumeOff
                                } else {
                                    Icon::VolumeOn
                                };
                                if icons::icon_button(ui, vicon, 17.0, DARK.text_secondary, true)
                                    .clicked()
                                {
                                    self.muted = !self.muted;
                                    if let Some(eng) = &self.engine {
                                        eng.set_volume(if self.muted { 0.0 } else { self.volume });
                                    }
                                }
                                let rcol = if self.repeat == RepeatMode::Off {
                                    DARK.text_muted
                                } else {
                                    DARK.ytm_red
                                };
                                if icons::icon_button(ui, Icon::Repeat, 16.0, rcol, true).clicked()
                                {
                                    self.repeat = match self.repeat {
                                        RepeatMode::Off => RepeatMode::All,
                                        RepeatMode::All => RepeatMode::One,
                                        RepeatMode::One => RepeatMode::Off,
                                    };
                                }
                            });
                        });
                    });
            });
    }

    fn render_central(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(
                Frame::central_panel(&ctx.style())
                    .fill(DARK.bg)
                    .inner_margin(Margin::symmetric(24.0, 16.0)),
            )
            .show(ctx, |ui| {
                if let Some(a) = self.ambient {
                    let rect = ui.max_rect();
                    let top_col = a.surface_tint();
                    let mid_y = rect.top() + rect.height() * 0.48;
                    let mut mesh = egui::Mesh::default();
                    let i0 = mesh.vertices.len() as u32;
                    mesh.colored_vertex(rect.left_top(), top_col);
                    mesh.colored_vertex(rect.right_top(), top_col);
                    mesh.colored_vertex(pos2(rect.right(), mid_y), DARK.bg);
                    mesh.colored_vertex(pos2(rect.left(), mid_y), DARK.bg);
                    mesh.add_triangle(i0, i0 + 1, i0 + 2);
                    mesh.add_triangle(i0, i0 + 2, i0 + 3);
                    ui.painter().add(egui::Shape::mesh(mesh));
                }
                if !self.playback_error.is_empty() {
                    let err_msg = self.playback_error.clone();
                    Frame::none()
                        .fill(DARK.surface)
                        .stroke(Stroke::new(1.0_f32, DARK.danger))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(14.0, 10.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(err_msg).color(DARK.danger).size(13.0));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button("Cerrar").clicked() {
                                        self.playback_error.clear();
                                    }
                                });
                            });
                        });
                    ui.add_space(10.0);
                }

                ScrollArea::vertical().show(ui, |ui| match self.route.clone() {
                    Route::Account => self.render_account_view(ui, ctx),
                    Route::Home => {
                        if !self.home_moods.is_empty() {
                            let moods = self.home_moods.clone();
                            ScrollArea::horizontal().id_salt("home_moods").show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    for mood in moods {
                                        if ui
                                            .add(
                                                Button::new(RichText::new(&mood).size(13.0))
                                                    .fill(DARK.pill)
                                                    .rounding(Rounding::same(8.0)),
                                            )
                                            .clicked()
                                        {
                                            self.query = mood;
                                            self.run_search(ctx.clone());
                                        }
                                    }
                                });
                            });
                            ui.add_space(14.0);
                        }
                        let shelves = self.home_shelves.clone();
                        self.render_shelves(ui, &shelves, ctx);
                    }
                    Route::Explore => {
                        let shelves = self.explore_shelves.clone();
                        self.render_shelves(ui, &shelves, ctx);
                    }
                    Route::Search => self.render_search_view(ui, ctx),
                    Route::Library => self.render_library_view(ui, ctx),
                    Route::Playlist(_) => self.render_playlist_view(ui, ctx),
                    Route::Artist(_) => self.render_artist_view(ui, ctx),
                });
            });
    }

    fn render_account_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.vertical_centered(|ui| {
            ui.set_max_width(520.0);
            Frame::none()
                .fill(DARK.surface)
                .stroke(Stroke::new(1.0_f32, DARK.hairline))
                .rounding(Rounding::same(16.0))
                .inner_margin(24.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("Cuenta de Google / YouTube Music").size(20.0).strong());
                    ui.label(
                        RichText::new(
                            "Inicia sesión mediante OAuth 2.0 en tu navegador. Los tokens se guardan en el llavero seguro del sistema y se renuevan automáticamente.",
                        )
                        .size(12.5)
                        .color(DARK.text_muted),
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
                                    .fill(DARK.google_blue)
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
                                    .color(DARK.text_muted),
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
                                        .fill(DARK.danger),
                                    )
                                    .clicked()
                                {
                                    self.sign_out(ctx.clone());
                                }
                            });
                        }
                        AuthUiState::Cancelled => {
                            ui.label(
                                RichText::new("Inicio de sesión cancelado.").color(DARK.warning),
                            );
                            if ui.button("Intentar de nuevo").clicked() {
                                self.start_login(ctx.clone());
                            }
                        }
                        AuthUiState::Error(msg) => {
                            ui.label(RichText::new(msg).color(DARK.danger));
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
            let filters = [
                ("Todo", SearchFilter::All),
                ("Canciones", SearchFilter::Songs),
                ("Álbumes", SearchFilter::Albums),
                ("Playlists", SearchFilter::Playlists),
            ];
            for (label, f) in filters {
                if ui.selectable_label(self.search_filter == f, label).clicked() {
                    self.search_filter = f;
                    self.run_search(ctx.clone());
                }
            }
        });
        ui.add_space(12.0);
        let shelves = self.search_shelves.clone();
        self.render_shelves(ui, &shelves, ctx);
    }

    fn render_library_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.active_creds().is_none() {
            ui.label(
                RichText::new("Inicia sesión en «Cuenta» para cargar tus playlists, Me gusta e historial.")
                    .color(DARK.text_muted),
            );
            return;
        }
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.library_tab == LibraryTab::Playlists, "Playlists")
                .clicked()
            {
                self.library_tab = LibraryTab::Playlists;
            }
            if ui
                .selectable_label(self.library_tab == LibraryTab::Likes, "Me gusta")
                .clicked()
            {
                self.library_tab = LibraryTab::Likes;
            }
            if ui
                .selectable_label(self.library_tab == LibraryTab::History, "Historial")
                .clicked()
            {
                self.library_tab = LibraryTab::History;
            }
        });
        ui.add_space(12.0);
        match self.library_tab {
            LibraryTab::Playlists => {
                let items = self.library_playlists.clone();
                ui.horizontal_wrapped(|ui| {
                    for item in &items {
                        self.render_catalog_card(ui, item, ctx);
                    }
                });
            }
            LibraryTab::Likes => {
                let tracks = self.library_likes.clone();
                self.render_track_list(ui, &tracks, ctx);
            }
            LibraryTab::History => {
                let tracks = self.library_history.clone();
                self.render_track_list(ui, &tracks, ctx);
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
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(280.0);
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    ui.add_space(12.0);
                    self.draw_cover(ui, &pl.id, 220.0, false);
                    ui.add_space(14.0);
                    ui.label(RichText::new(&pl.title).size(24.0).strong());
                    if !pl.subtitle.is_empty() {
                        ui.label(RichText::new(&pl.subtitle).size(13.0).color(DARK.text_muted));
                    }
                    ui.label(
                        RichText::new(format!("{} canciones", pl.tracks.len()))
                            .size(12.5)
                            .color(DARK.text_muted),
                    );
                    ui.add_space(14.0);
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
                        self.play_tracks(pl.tracks.clone(), 0, ctx.clone());
                    }
                });
            });
            ui.add_space(24.0);
            ui.vertical(|ui| {
                self.render_track_list(ui, &pl.tracks, ctx);
            });
        });
    }

    fn render_artist_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(ar) = self.current_artist.clone() else {
            ui.spinner();
            return;
        };
        ui.label(RichText::new(&ar.name).size(28.0).strong());
        if !ar.subscribers.is_empty() {
            ui.label(RichText::new(&ar.subscribers).color(DARK.text_muted));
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
                ui.label(RichText::new("Sin contenido disponible.").color(DARK.text_muted));
            }
            return;
        }
        for shelf in shelves {
            ui.label(RichText::new(&shelf.title).size(20.0).strong());
            ui.add_space(6.0);
            ScrollArea::horizontal()
                .id_salt(format!("shelf_{}", shelf.title))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for item in &shelf.items {
                            self.render_catalog_card(ui, item, ctx);
                        }
                    });
                });
            ui.add_space(18.0);
        }
    }

    fn render_catalog_card(&mut self, ui: &mut egui::Ui, item: &CatalogItem, ctx: &egui::Context) {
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
                            Rounding::same(if item.kind == ItemKind::Artist { 82.0 } else { 8.0 }),
                            Color32::from_black_alpha(90),
                        );
                        let badge_center = cover_resp.rect.right_bottom() - vec2(24.0, 24.0);
                        p.circle_filled(badge_center, 18.0, DARK.ytm_red);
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
                                    .color(DARK.text_muted),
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
            let resp = Frame::none()
                .fill(fill)
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::symmetric(10.0, 7.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        self.draw_cover(ui, &track.id, 42.0, false);
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(&track.title)
                                    .size(13.5)
                                    .color(if is_cur { DARK.ytm_red } else { DARK.text_primary }),
                            );
                            ui.label(
                                RichText::new(&track.artist)
                                    .size(12.0)
                                    .color(DARK.text_muted),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(&track.duration_label)
                                    .size(12.0)
                                    .color(DARK.text_muted),
                            );
                        });
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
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
                DARK.text_muted,
            );
            resp
        }
    }
}

fn fmt_dur(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}
