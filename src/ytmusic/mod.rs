//! Cliente InnerTube (`WEB_REMIX`) para YouTube Music.
//! Soporta modo autenticado con Bearer OAuth 2.0 y modo invitado para catálogo público.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::auth;
use crate::error::ApiError;

#[derive(Debug, Clone)]
pub enum AuthCreds {
    Bearer(String),
    Browser { cookie: String, sapisid: String },
}

const INNERTUBE_BASE: &str = "https://music.youtube.com/youtubei/v1";
const WEB_REMIX_VERSION: &str = "1.20241127.01.00";
const WEB_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    Song,
    Playlist,
    Album,
    Artist,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub kind: ItemKind,
    pub thumbnail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shelf {
    pub title: String,
    pub items: Vec<CatalogItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_label: String,
    pub length: Duration,
    pub thumbnail: String,
    #[serde(default)]
    pub artist_id: Option<String>,
    #[serde(default)]
    pub album_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoodChip {
    pub label: String,
    pub params: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistPage {
    pub id: String,
    pub name: String,
    pub subscribers: String,
    pub top_songs: Vec<Track>,
    pub shelves: Vec<Shelf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricsPage {
    pub text: String,
    pub source: String,
    pub timed: Vec<(f64, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LikeStatus {
    Like,
    Dislike,
    Indifferent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistPage {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub thumbnail: String,
    pub tracks: Vec<Track>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumPage {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<String>,
    pub year: String,
    pub subtitle: String,
    pub thumbnail: String,
    pub tracks: Vec<Track>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoodGenreCategory {
    pub label: String,
    pub params: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagedTracks {
    pub tracks: Vec<Track>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagedShelves {
    pub shelves: Vec<Shelf>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchFilter {
    All,
    Songs,
    Albums,
    Playlists,
}

impl SearchFilter {
    fn params(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Songs => Some("EgWKAQIIAWoKEAkQBRAKEAMQBA=="),
            Self::Albums => Some("EgWKAQIYAWoKEAkQBRAKEAMQBA=="),
            Self::Playlists => Some("EgWKAQIoAWoKEAkQBRAKEAMQBA=="),
        }
    }
}

#[derive(Clone)]
pub struct YtMusicClient {
    http: reqwest::Client,
    lang: String,
}

impl YtMusicClient {
    pub fn new(lang: impl Into<String>) -> Result<Self, ApiError> {
        Self::with_options(lang, "")
    }

    pub fn with_options(lang: impl Into<String>, proxy: &str) -> Result<Self, ApiError> {
        let mut builder = reqwest::Client::builder()
            .user_agent(WEB_UA)
            .timeout(Duration::from_secs(20));
        let p = proxy.trim();
        if !p.is_empty() {
            let pr = reqwest::Proxy::all(p)
                .map_err(|e| ApiError::Network(format!("Proxy inválido: {e}")))?;
            builder = builder.proxy(pr);
        }
        let http = builder
            .build()
            .map_err(|e| ApiError::Network(e.to_string()))?;
        Ok(Self {
            http,
            lang: lang.into(),
        })
    }

    async fn post_innertube(
        &self,
        endpoint: &str,
        body: Value,
        creds: Option<&AuthCreds>,
    ) -> Result<Value, ApiError> {
        let url = format!("{INNERTUBE_BASE}/{endpoint}?prettyPrint=false");
        let mut req = self
            .http
            .post(url)
            .header("origin", "https://music.youtube.com")
            .header("referer", "https://music.youtube.com/")
            .header("x-youtube-client-name", "67")
            .header("x-youtube-client-version", WEB_REMIX_VERSION)
            .json(&body);

        if let Some(c) = creds {
            match c {
                AuthCreds::Bearer(token) => {
                    req = req.bearer_auth(token);
                }
                AuthCreds::Browser { cookie, sapisid } => {
                    req = req
                        .header("cookie", cookie)
                        .header("authorization", auth::sapisid_hash(sapisid))
                        .header("x-origin", "https://music.youtube.com")
                        .header("x-goog-authuser", "0");
                }
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED
            || resp.status() == reqwest::StatusCode::FORBIDDEN
        {
            return Err(ApiError::Unauthorized);
        }
        if !resp.status().is_success() {
            return Err(ApiError::Network(format!("InnerTube HTTP {}", resp.status())));
        }
        resp.json::<Value>()
            .await
            .map_err(|e| ApiError::Parse(e.to_string()))
    }

    fn context(&self) -> Value {
        json!({
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": WEB_REMIX_VERSION,
                "hl": self.lang,
                "gl": "US"
            }
        })
    }

    pub async fn home(&self, creds: Option<&AuthCreds>) -> Result<Vec<Shelf>, ApiError> {
        let (shelves, _) = self.home_with_moods(creds).await?;
        Ok(shelves)
    }

    pub async fn home_with_moods(
        &self,
        creds: Option<&AuthCreds>,
    ) -> Result<(Vec<Shelf>, Vec<String>), ApiError> {
        let (shelves, chips) = self.home_with_mood_chips(creds).await?;
        Ok((shelves, chips.into_iter().map(|c| c.label).collect()))
    }

    pub async fn home_with_mood_chips(
        &self,
        creds: Option<&AuthCreds>,
    ) -> Result<(Vec<Shelf>, Vec<MoodChip>), ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_home" });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok((parse_shelves(&val), parse_home_mood_chips(&val)))
    }

    pub async fn home_by_mood(
        &self,
        params: &str,
        creds: Option<&AuthCreds>,
    ) -> Result<Vec<Shelf>, ApiError> {
        let body = json!({
            "context": self.context(),
            "browseId": "FEmusic_home",
            "params": params
        });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok(parse_shelves(&val))
    }

    pub async fn explore(&self, creds: Option<&AuthCreds>) -> Result<Vec<Shelf>, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_explore" });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok(parse_shelves(&val))
    }

    pub async fn explore_new_releases(&self, creds: Option<&AuthCreds>) -> Result<Vec<Shelf>, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_new_releases" });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok(parse_shelves(&val))
    }

    pub async fn explore_charts(&self, creds: Option<&AuthCreds>) -> Result<Vec<Shelf>, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_charts" });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok(parse_shelves(&val))
    }

    pub async fn explore_moods_and_genres(
        &self,
        creds: Option<&AuthCreds>,
    ) -> Result<Vec<MoodGenreCategory>, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_moods_and_genres" });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok(parse_mood_categories(&val))
    }

    pub async fn explore_mood_category(
        &self,
        params: &str,
        creds: Option<&AuthCreds>,
    ) -> Result<Vec<Shelf>, ApiError> {
        let body = json!({
            "context": self.context(),
            "browseId": "FEmusic_moods_and_genres_category",
            "params": params
        });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok(parse_shelves(&val))
    }

    pub async fn library_playlists(&self, creds: &AuthCreds) -> Result<Vec<CatalogItem>, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_liked_playlists" });
        let val = self.post_innertube("browse", body, Some(creds)).await?;
        Ok(parse_shelves(&val)
            .into_iter()
            .flat_map(|s| s.items)
            .collect())
    }

    pub async fn library_albums(&self, creds: &AuthCreds) -> Result<Vec<CatalogItem>, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_liked_albums" });
        let val = self.post_innertube("browse", body, Some(creds)).await?;
        Ok(parse_shelves(&val)
            .into_iter()
            .flat_map(|s| s.items)
            .collect())
    }

    pub async fn library_artists(&self, creds: &AuthCreds) -> Result<Vec<CatalogItem>, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_library_corpus_track_artists" });
        let val = self.post_innertube("browse", body, Some(creds)).await?;
        Ok(parse_shelves(&val)
            .into_iter()
            .flat_map(|s| s.items)
            .collect())
    }

    pub async fn liked_songs(&self, creds: &AuthCreds) -> Result<Vec<Track>, ApiError> {
        Ok(self.liked_songs_paged(creds).await?.tracks)
    }

    pub async fn liked_songs_paged(&self, creds: &AuthCreds) -> Result<PagedTracks, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_liked_videos" });
        let val = self.post_innertube("browse", body, Some(creds)).await?;
        Ok(PagedTracks {
            tracks: parse_track_list(&val),
            continuation: extract_continuation(&val),
        })
    }

    pub async fn history(&self, creds: &AuthCreds) -> Result<Vec<Track>, ApiError> {
        Ok(self.history_paged(creds).await?.tracks)
    }

    pub async fn history_paged(&self, creds: &AuthCreds) -> Result<PagedTracks, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_history" });
        let val = self.post_innertube("browse", body, Some(creds)).await?;
        Ok(PagedTracks {
            tracks: parse_track_list(&val),
            continuation: extract_continuation(&val),
        })
    }

    pub async fn browse_tracks_continuation(
        &self,
        token: &str,
        creds: Option<&AuthCreds>,
    ) -> Result<PagedTracks, ApiError> {
        let body = json!({ "context": self.context(), "continuation": token });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok(PagedTracks {
            tracks: parse_track_list(&val),
            continuation: extract_continuation(&val),
        })
    }

    pub async fn account_name(&self, creds: &AuthCreds) -> Result<Option<String>, ApiError> {
        let body = json!({ "context": self.context() });
        let val = self.post_innertube("account/account_menu", body, Some(creds)).await?;
        Ok(text_runs(
            val.pointer("/actions/0/openPopupAction/popup/multiPageMenuRenderer/header/activeAccountHeaderRenderer/accountName"),
        ))
    }

    pub async fn search(
        &self,
        query: &str,
        filter: SearchFilter,
        creds: Option<&AuthCreds>,
    ) -> Result<Vec<Shelf>, ApiError> {
        Ok(self.search_paged(query, filter, creds).await?.shelves)
    }

    pub async fn search_paged(
        &self,
        query: &str,
        filter: SearchFilter,
        creds: Option<&AuthCreds>,
    ) -> Result<PagedShelves, ApiError> {
        let mut body = json!({ "context": self.context(), "query": query });
        if let Some(params) = filter.params() {
            body["params"] = json!(params);
        }
        let val = self.post_innertube("search", body, creds).await?;
        Ok(PagedShelves {
            shelves: parse_shelves(&val),
            continuation: extract_continuation(&val),
        })
    }

    pub async fn search_continuation(
        &self,
        token: &str,
        creds: Option<&AuthCreds>,
    ) -> Result<PagedShelves, ApiError> {
        let body = json!({ "context": self.context(), "continuation": token });
        let val = self.post_innertube("search", body, creds).await?;
        Ok(PagedShelves {
            shelves: parse_shelves(&val),
            continuation: extract_continuation(&val),
        })
    }

    pub async fn album(&self, id: &str, creds: Option<&AuthCreds>) -> Result<AlbumPage, ApiError> {
        let body = json!({ "context": self.context(), "browseId": id });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok(parse_album_page(id, &val))
    }

    pub async fn related_shelves(
        &self,
        video_id: &str,
        creds: Option<&AuthCreds>,
    ) -> Result<Vec<Shelf>, ApiError> {
        let next_body = json!({ "context": self.context(), "videoId": video_id });
        let next_val = self.post_innertube("next", next_body, creds).await?;
        let Some(bid) = find_tab_browse_id(&next_val, "MPTRt") else {
            return Ok(Vec::new());
        };
        let body = json!({ "context": self.context(), "browseId": bid });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok(parse_shelves(&val))
    }

    pub async fn playlist(&self, id: &str, creds: Option<&AuthCreds>) -> Result<PlaylistPage, ApiError> {
        let browse_id = if id.starts_with("VL") || id.starts_with("MPRE") {
            id.to_string()
        } else {
            format!("VL{id}")
        };
        let body = json!({ "context": self.context(), "browseId": browse_id });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok(parse_playlist_page(id, &val))
    }

    pub async fn watch_playlist(
        &self,
        video_id: &str,
        creds: Option<&AuthCreds>,
    ) -> Result<Vec<Track>, ApiError> {
        let body = json!({
            "context": self.context(),
            "videoId": video_id,
            "isAudioOnly": true
        });
        let val = self.post_innertube("next", body, creds).await?;
        Ok(parse_watch_tracks(&val))
    }

    pub async fn artist(&self, channel_id: &str, creds: Option<&AuthCreds>) -> Result<ArtistPage, ApiError> {
        let body = json!({ "context": self.context(), "browseId": channel_id });
        let val = self.post_innertube("browse", body, creds).await?;
        let name = text_runs(val.pointer("/header/musicImmersiveHeaderRenderer/title"))
            .or_else(|| text_runs(val.pointer("/header/musicVisualHeaderRenderer/title")))
            .unwrap_or_else(|| "Artista".into());
        let subscribers = text_runs(
            val.pointer("/header/musicImmersiveHeaderRenderer/subscriptionButton/subscribeButtonRenderer/subscriberCountText"),
        )
        .unwrap_or_default();
        let top_songs = parse_track_list(&val);
        let shelves = parse_shelves(&val);
        Ok(ArtistPage {
            id: channel_id.to_string(),
            name,
            subscribers,
            top_songs,
            shelves,
        })
    }

    pub async fn lyrics(
        &self,
        video_id: &str,
        creds: Option<&AuthCreds>,
    ) -> Result<Option<LyricsPage>, ApiError> {
        let next_body = json!({ "context": self.context(), "videoId": video_id });
        let next_val = self.post_innertube("next", next_body, creds).await?;
        let lyrics_id = find_lyrics_browse_id(&next_val);
        let Some(bid) = lyrics_id else {
            return Ok(None);
        };
        let browse_body = json!({ "context": self.context(), "browseId": bid });
        let val = self.post_innertube("browse", browse_body, creds).await?;
        let timed = parse_timed_lyrics_data(&val);
        let text = text_runs(
            val.pointer("/contents/sectionListRenderer/contents/0/musicDescriptionShelfRenderer/description"),
        )
        .or_else(|| {
            (!timed.is_empty()).then(|| {
                timed
                    .iter()
                    .map(|(_, l)| l.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        });
        let source = text_runs(
            val.pointer("/contents/sectionListRenderer/contents/0/musicDescriptionShelfRenderer/footer"),
        )
        .unwrap_or_default();
        Ok(text.map(|t| LyricsPage {
            text: t,
            source,
            timed,
        }))
    }

    pub async fn rate_song(
        &self,
        video_id: &str,
        status: LikeStatus,
        creds: &AuthCreds,
    ) -> Result<LikeStatus, ApiError> {
        let endpoint = match status {
            LikeStatus::Like => "like/like",
            LikeStatus::Dislike => "like/dislike",
            LikeStatus::Indifferent => "like/removelike",
        };
        let body = json!({
            "context": self.context(),
            "target": { "videoId": video_id }
        });
        let _ = self.post_innertube(endpoint, body, Some(creds)).await?;
        Ok(status)
    }

    pub async fn create_playlist(
        &self,
        title: &str,
        description: &str,
        privacy: &str,
        creds: &AuthCreds,
    ) -> Result<String, ApiError> {
        let body = json!({
            "context": self.context(),
            "title": title,
            "description": description,
            "privacyStatus": privacy
        });
        let val = self.post_innertube("playlist/create", body, Some(creds)).await?;
        val.get("playlistId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ApiError::Parse("InnerTube no devolvió playlistId".into()))
    }

    pub async fn add_to_playlist(
        &self,
        playlist_id: &str,
        video_id: &str,
        creds: &AuthCreds,
    ) -> Result<(), ApiError> {
        let clean_id = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let body = json!({
            "context": self.context(),
            "playlistId": clean_id,
            "actions": [{
                "action": "ACTION_ADD_VIDEO",
                "addedVideoId": video_id
            }]
        });
        let _ = self
            .post_innertube("browse/edit_playlist", body, Some(creds))
            .await?;
        Ok(())
    }

    pub async fn search_suggestions(
        &self,
        input: &str,
        creds: Option<&AuthCreds>,
    ) -> Result<Vec<String>, ApiError> {
        let body = json!({
            "context": self.context(),
            "input": input
        });
        let val = self
            .post_innertube("music/get_search_suggestions", body, creds)
            .await?;
        Ok(parse_search_suggestions(&val))
    }

    pub async fn thumbnail_bytes(&self, url: &str) -> Option<Vec<u8>> {
        if !url.starts_with("https://") {
            return None;
        }
        let resp = self.http.get(url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.bytes().await.ok().map(|b| b.to_vec())
    }
}

pub fn parse_home_moods(root: &Value) -> Vec<String> {
    parse_home_mood_chips(root)
        .into_iter()
        .map(|c| c.label)
        .collect()
}

pub fn parse_home_mood_chips(root: &Value) -> Vec<MoodChip> {
    let mut out: Vec<MoodChip> = Vec::new();
    let chips = root.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/header/chipCloudRenderer/chips");
    if let Some(arr) = chips.and_then(Value::as_array) {
        for chip in arr {
            if let Some(label) = text_runs(chip.pointer("/chipCloudChipRenderer/text")) {
                if !out.iter().any(|c| c.label == label) {
                    let params = chip
                        .pointer("/chipCloudChipRenderer/navigationEndpoint/browseEndpoint/params")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    out.push(MoodChip { label, params });
                }
            }
        }
    }
    out
}

pub fn parse_search_suggestions(root: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let Some(contents) = root.get("contents").and_then(Value::as_array) else {
        return out;
    };
    for section in contents {
        if let Some(arr) = section
            .pointer("/searchSuggestionsSectionRenderer/contents")
            .and_then(Value::as_array)
        {
            for item in arr {
                if let Some(text) = text_runs(item.pointer("/searchSuggestionRenderer/suggestion"))
                {
                    if !out.contains(&text) {
                        out.push(text);
                    }
                }
            }
        }
    }
    out
}

pub fn parse_shelves(root: &Value) -> Vec<Shelf> {
    let mut shelves = Vec::new();
    collect_shelves(root, &mut shelves);
    shelves
}

fn collect_shelves(node: &Value, out: &mut Vec<Shelf>) {
    match node {
        Value::Object(map) => {
            if let Some(shelf) = map.get("musicCarouselShelfRenderer") {
                let title = text_runs(shelf.pointer("/header/musicCarouselShelfBasicHeaderRenderer/title"))
                    .unwrap_or_else(|| "Recomendados".into());
                let items: Vec<CatalogItem> = shelf
                    .get("contents")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(parse_catalog_item).collect())
                    .unwrap_or_default();
                if !items.is_empty() {
                    out.push(Shelf { title, items });
                }
            } else if let Some(shelf) = map.get("musicShelfRenderer") {
                let title = text_runs(shelf.get("title")).unwrap_or_else(|| "Resultados".into());
                let items: Vec<CatalogItem> = shelf
                    .get("contents")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(parse_catalog_item).collect())
                    .unwrap_or_default();
                if !items.is_empty() {
                    out.push(Shelf { title, items });
                }
            } else if let Some(grid) = map.get("gridRenderer") {
                let title = text_runs(grid.pointer("/header/gridHeaderRenderer/title"))
                    .unwrap_or_else(|| "Biblioteca".into());
                let items: Vec<CatalogItem> = grid
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(parse_catalog_item).collect())
                    .unwrap_or_default();
                if !items.is_empty() {
                    out.push(Shelf { title, items });
                }
            }
            for v in map.values() {
                collect_shelves(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_shelves(v, out);
            }
        }
        _ => {}
    }
}

pub fn parse_catalog_item(node: &Value) -> Option<CatalogItem> {
    if let Some(card) = node.get("musicTwoRowItemRenderer") {
        let title = text_runs(card.get("title"))?;
        let subtitle = text_runs(card.get("subtitle")).unwrap_or_default();
        let thumbnail = last_thumb(card.pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails"))
            .unwrap_or_default();
        let nav = card.get("navigationEndpoint")?;
        if let Some(vid) = nav.pointer("/watchEndpoint/videoId").and_then(Value::as_str) {
            return Some(CatalogItem {
                id: vid.to_string(),
                title,
                subtitle,
                kind: ItemKind::Song,
                thumbnail,
            });
        }
        if let Some(bid) = nav.pointer("/browseEndpoint/browseId").and_then(Value::as_str) {
            let kind = if bid.starts_with("UC") {
                ItemKind::Artist
            } else if bid.starts_with("MPRE") {
                ItemKind::Album
            } else {
                ItemKind::Playlist
            };
            return Some(CatalogItem {
                id: bid.to_string(),
                title,
                subtitle,
                kind,
                thumbnail,
            });
        }
    }

    if let Some(row) = node.get("musicResponsiveListItemRenderer") {
        let track = parse_track_from_responsive_row(row)?;
        return Some(CatalogItem {
            id: track.id,
            title: track.title,
            subtitle: track.artist,
            kind: ItemKind::Song,
            thumbnail: track.thumbnail,
        });
    }
    None
}

pub fn parse_track_list(root: &Value) -> Vec<Track> {
    let mut tracks = Vec::new();
    collect_tracks(root, &mut tracks);
    tracks
}

fn collect_tracks(node: &Value, out: &mut Vec<Track>) {
    match node {
        Value::Object(map) => {
            if let Some(row) = map.get("musicResponsiveListItemRenderer") {
                if let Some(track) = parse_track_from_responsive_row(row) {
                    out.push(track);
                }
            }
            for v in map.values() {
                collect_tracks(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_tracks(v, out);
            }
        }
        _ => {}
    }
}

fn parse_track_from_responsive_row(row: &Value) -> Option<Track> {
    let video_id = row
        .pointer("/playlistItemData/videoId")
        .or_else(|| row.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId"))
        .and_then(Value::as_str)?
        .to_string();

    let cols = row.get("flexColumns").and_then(Value::as_array)?;
    let title = cols
        .first()
        .and_then(|c| text_runs(c.pointer("/musicResponsiveListItemFlexColumnRenderer/text")))?;
    let artist = cols
        .get(1)
        .and_then(|c| text_runs(c.pointer("/musicResponsiveListItemFlexColumnRenderer/text")))
        .unwrap_or_else(|| "Artista desconocido".into());
    let duration_label = row
        .pointer("/fixedColumns/0/musicResponsiveListItemFixedColumnRenderer/text")
        .and_then(|v| text_runs(Some(v)))
        .unwrap_or_default();
    let thumbnail = last_thumb(row.pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails"))
        .unwrap_or_default();

    let (artist_id, album_id) = extract_browse_ids(cols);

    Some(Track {
        id: video_id,
        title,
        artist,
        album: String::new(),
        length: parse_duration_label(&duration_label),
        duration_label,
        thumbnail,
        artist_id,
        album_id,
    })
}

fn extract_browse_ids(cols: &[Value]) -> (Option<String>, Option<String>) {
    let mut artist_id = None;
    let mut album_id = None;
    for col in cols.iter().skip(1).take(2) {
        if let Some(runs) = col
            .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")
            .and_then(Value::as_array)
        {
            for run in runs {
                if let Some(bid) = run
                    .pointer("/navigationEndpoint/browseEndpoint/browseId")
                    .and_then(Value::as_str)
                {
                    if bid.starts_with("UC") && artist_id.is_none() {
                        artist_id = Some(bid.to_string());
                    } else if bid.starts_with("MPRE") && album_id.is_none() {
                        album_id = Some(bid.to_string());
                    }
                }
            }
        }
    }
    (artist_id, album_id)
}

pub fn parse_playlist_page(id: &str, root: &Value) -> PlaylistPage {
    let header = root
        .pointer("/header/musicDetailHeaderRenderer")
        .or_else(|| root.pointer("/header/musicEditablePlaylistDetailHeaderRenderer/header/musicDetailHeaderRenderer"))
        .or_else(|| root.pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicResponsiveHeaderRenderer"))
        .or_else(|| root.pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicEditablePlaylistDetailHeaderRenderer/header/musicResponsiveHeaderRenderer"));
    let title = header
        .and_then(|h| text_runs(h.get("title")))
        .unwrap_or_else(|| "Playlist".into());
    let subtitle = header
        .and_then(|h| text_runs(h.get("subtitle")).or_else(|| text_runs(h.get("secondSubtitle"))))
        .unwrap_or_default();
    let thumbnail = header
        .and_then(|h| {
            last_thumb(h.pointer("/thumbnail/croppedSquareThumbnailRenderer/thumbnail/thumbnails"))
                .or_else(|| last_thumb(h.pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")))
        })
        .unwrap_or_default();
    let tracks = parse_track_list(root);
    PlaylistPage {
        id: id.to_string(),
        title,
        subtitle,
        thumbnail,
        tracks,
        continuation: extract_continuation(root),
    }
}

pub fn parse_album_page(id: &str, root: &Value) -> AlbumPage {
    let header = root
        .pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicResponsiveHeaderRenderer")
        .or_else(|| root.pointer("/header/musicDetailHeaderRenderer"));
    let title = header
        .and_then(|h| text_runs(h.get("title")))
        .unwrap_or_else(|| "Álbum".into());
    let subtitle = header
        .and_then(|h| text_runs(h.get("subtitle")))
        .unwrap_or_default();
    let mut artist = String::new();
    let mut artist_id = None;
    let mut year = String::new();
    if let Some(runs) = header.and_then(|h| h.pointer("/straplineTextOne/runs").or_else(|| h.pointer("/subtitle/runs"))).and_then(Value::as_array) {
        for run in runs {
            let txt = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if let Some(bid) = run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) {
                if bid.starts_with("UC") && artist_id.is_none() {
                    artist_id = Some(bid.to_string());
                    artist = txt.to_string();
                }
            }
            if txt.len() == 4 && txt.bytes().all(|b| b.is_ascii_digit()) {
                year = txt.to_string();
            }
        }
    }
    if artist.is_empty() {
        artist = subtitle
            .split('•')
            .nth(1)
            .unwrap_or("")
            .trim()
            .to_string();
    }
    let thumbnail = header
        .and_then(|h| {
            last_thumb(h.pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails"))
                .or_else(|| last_thumb(h.pointer("/thumbnail/croppedSquareThumbnailRenderer/thumbnail/thumbnails")))
        })
        .unwrap_or_default();
    let mut tracks = parse_track_list(root);
    for t in &mut tracks {
        if t.album.is_empty() {
            t.album = title.clone();
        }
        if t.artist_id.is_none() {
            t.artist_id = artist_id.clone();
        }
        if t.thumbnail.is_empty() {
            t.thumbnail = thumbnail.clone();
        }
    }
    AlbumPage {
        id: id.to_string(),
        title,
        artist,
        artist_id,
        year,
        subtitle,
        thumbnail,
        tracks,
        continuation: extract_continuation(root),
    }
}

pub fn parse_mood_categories(root: &Value) -> Vec<MoodGenreCategory> {
    let mut out = Vec::new();
    collect_mood_categories(root, &mut out);
    out
}

fn collect_mood_categories(node: &Value, out: &mut Vec<MoodGenreCategory>) {
    match node {
        Value::Object(map) => {
            if let Some(btn) = map.get("musicNavigationButtonRenderer") {
                let label = text_runs(btn.get("buttonText")).unwrap_or_default();
                let params = btn
                    .pointer("/clickCommand/browseEndpoint/params")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if !label.is_empty() && !params.is_empty() {
                    out.push(MoodGenreCategory { label, params });
                }
            }
            for v in map.values() {
                collect_mood_categories(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_mood_categories(v, out);
            }
        }
        _ => {}
    }
}

pub fn extract_continuation(node: &Value) -> Option<String> {
    match node {
        Value::Object(map) => {
            if let Some(tok) = node
                .pointer("/nextContinuationData/continuation")
                .and_then(Value::as_str)
            {
                return Some(tok.to_string());
            }
            if let Some(tok) = node
                .pointer("/continuationEndpoint/continuationCommand/token")
                .and_then(Value::as_str)
            {
                return Some(tok.to_string());
            }
            for v in map.values() {
                if let Some(found) = extract_continuation(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for v in arr {
                if let Some(found) = extract_continuation(v) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

pub fn parse_timed_lyrics_data(root: &Value) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    collect_timed_lyrics(root, &mut out);
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

fn collect_timed_lyrics(node: &Value, out: &mut Vec<(f64, String)>) {
    match node {
        Value::Object(map) => {
            if let Some(arr) = map.get("timedLyricsData").and_then(Value::as_array) {
                for item in arr {
                    let line = item
                        .get("lyricLine")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    let start_ms: f64 = item
                        .pointer("/cueRange/startTimeMilliseconds")
                        .and_then(|v| v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_f64()))
                        .unwrap_or(-1.0);
                    if start_ms >= 0.0 {
                        out.push((start_ms / 1000.0, line.to_string()));
                    }
                }
                return;
            }
            for v in map.values() {
                collect_timed_lyrics(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_timed_lyrics(v, out);
            }
        }
        _ => {}
    }
}

pub fn parse_watch_tracks(root: &Value) -> Vec<Track> {
    let mut out = Vec::new();
    let contents = root.pointer("/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs/0/tabRenderer/content/musicQueueRenderer/content/playlistPanelRenderer/contents");
    if let Some(arr) = contents.and_then(Value::as_array) {
        for item in arr {
            if let Some(r) = item.get("playlistPanelVideoRenderer") {
                if let Some(id) = r.get("videoId").and_then(Value::as_str) {
                    let title = text_runs(r.get("title")).unwrap_or_else(|| "Pista".into());
                    let artist = text_runs(r.get("longBylineText")).unwrap_or_default();
                    let duration_label = text_runs(r.get("lengthText")).unwrap_or_default();
                    let thumbnail = last_thumb(r.pointer("/thumbnail/thumbnails")).unwrap_or_default();
                    out.push(Track {
                        id: id.to_string(),
                        title,
                        artist,
                        album: String::new(),
                        length: parse_duration_label(&duration_label),
                        duration_label,
                        thumbnail,
                        artist_id: None,
                        album_id: None,
                    });
                }
            }
        }
    }
    out
}

fn find_lyrics_browse_id(node: &Value) -> Option<String> {
    find_tab_browse_id(node, "MPLYt")
}

fn find_tab_browse_id(node: &Value, prefix: &str) -> Option<String> {
    let tabs = node.pointer("/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs")?.as_array()?;
    for tab in tabs {
        if let Some(bid) = tab
            .pointer("/tabRenderer/endpoint/browseEndpoint/browseId")
            .and_then(Value::as_str)
        {
            if bid.starts_with(prefix) {
                return Some(bid.to_string());
            }
        }
    }
    None
}

fn text_runs(val: Option<&Value>) -> Option<String> {
    let v = val?;
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return Some(s.to_string());
    }
    let runs = v.get("runs").and_then(Value::as_array)?;
    let joined: String = runs
        .iter()
        .filter_map(|r| r.get("text").and_then(Value::as_str))
        .collect();
    (!joined.trim().is_empty()).then_some(joined)
}

fn last_thumb(val: Option<&Value>) -> Option<String> {
    val?.as_array()?
        .last()?
        .get("url")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn parse_duration_label(label: &str) -> Duration {
    let mut parts = label.trim().split(':').rev();
    let secs: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let mins: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let hrs: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    Duration::from_secs(hrs * 3600 + mins * 60 + secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_carousel_shelf_and_song_item() {
        let json = json!({
            "contents": {
                "musicCarouselShelfRenderer": {
                    "header": {
                        "musicCarouselShelfBasicHeaderRenderer": {
                            "title": { "runs": [{ "text": "Selección rápida" }] }
                        }
                    },
                    "contents": [{
                        "musicTwoRowItemRenderer": {
                            "title": { "runs": [{ "text": "Tema de prueba" }] },
                            "subtitle": { "runs": [{ "text": "Artista X" }] },
                            "thumbnailRenderer": {
                                "musicThumbnailRenderer": {
                                    "thumbnail": { "thumbnails": [{ "url": "https://img.example/1.jpg" }] }
                                }
                            },
                            "navigationEndpoint": { "watchEndpoint": { "videoId": "dQw4w9WgXcQ" } }
                        }
                    }]
                }
            }
        });
        let shelves = parse_shelves(&json);
        assert_eq!(shelves.len(), 1);
        assert_eq!(shelves[0].title, "Selección rápida");
        assert_eq!(shelves[0].items[0].id, "dQw4w9WgXcQ");
        assert_eq!(shelves[0].items[0].kind, ItemKind::Song);
    }

    #[test]
    fn parses_duration_labels() {
        assert_eq!(parse_duration_label("3:45"), Duration::from_secs(225));
        assert_eq!(parse_duration_label("1:02:03"), Duration::from_secs(3723));
    }

    #[test]
    fn parses_home_mood_chips_with_params() {
        let val = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "header": {
                                        "chipCloudRenderer": {
                                            "chips": [{
                                                "chipCloudChipRenderer": {
                                                    "text": { "runs": [{ "text": "Energía" }] },
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": { "params": "ggMPOg1uX1JOQWZFeDByc2Jm" }
                                                    }
                                                }
                                            }]
                                        }
                                    }
                                }
                            }
                        }
                    }]
                }
            }
        });
        let chips = parse_home_mood_chips(&val);
        assert_eq!(chips.len(), 1);
        assert_eq!(chips[0].label, "Energía");
        assert_eq!(chips[0].params.as_deref(), Some("ggMPOg1uX1JOQWZFeDByc2Jm"));
    }

    #[test]
    fn parses_search_suggestions_and_browse_ids() {
        let sug_json = json!({
            "contents": [{
                "searchSuggestionsSectionRenderer": {
                    "contents": [
                        { "searchSuggestionRenderer": { "suggestion": { "runs": [{ "text": "daft punk" }] } } },
                        { "searchSuggestionRenderer": { "suggestion": { "runs": [{ "text": "daft punk alive" }] } } }
                    ]
                }
            }]
        });
        let list = parse_search_suggestions(&sug_json);
        assert_eq!(list, vec!["daft punk", "daft punk alive"]);

        let row = json!({
            "playlistItemData": { "videoId": "abc123def45" },
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Song" }] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC123456" } } }] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Album", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_999" } } }] } } }
            ]
        });
        let tr = parse_track_from_responsive_row(&row).expect("track");
        assert_eq!(tr.artist_id.as_deref(), Some("UC123456"));
        assert_eq!(tr.album_id.as_deref(), Some("MPREb_999"));
    }

    #[test]
    fn parses_album_page_continuation_moods_and_timed_lyrics() {
        let album_json = json!({
            "header": {
                "musicDetailHeaderRenderer": {
                    "title": { "runs": [{ "text": "Discovery" }] },
                    "subtitle": { "runs": [
                        { "text": "Álbum" },
                        { "text": " • " },
                        { "text": "Daft Punk", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC_DP" } } },
                        { "text": " • " },
                        { "text": "2001" }
                    ]}
                }
            },
            "continuations": [{ "nextContinuationData": { "continuation": "TOK_NEXT_1" } }]
        });
        let page = parse_album_page("MPREb_123", &album_json);
        assert_eq!(page.title, "Discovery");
        assert_eq!(page.artist, "Daft Punk");
        assert_eq!(page.artist_id.as_deref(), Some("UC_DP"));
        assert_eq!(page.year, "2001");
        assert_eq!(page.continuation.as_deref(), Some("TOK_NEXT_1"));

        let moods = json!({
            "items": [{
                "musicNavigationButtonRenderer": {
                    "buttonText": { "runs": [{ "text": "Rock" }] },
                    "clickCommand": { "browseEndpoint": { "params": "ggMPOg1uX1JPQ0s" } }
                }
            }]
        });
        let cats = parse_mood_categories(&moods);
        assert_eq!(cats.len(), 1);
        assert_eq!(cats[0].label, "Rock");

        let timed_val = json!({
            "contents": {
                "elementRenderer": {
                    "timedLyricsData": [
                        { "lyricLine": "One more time", "cueRange": { "startTimeMilliseconds": "1500" } }
                    ]
                }
            }
        });
        let timed = parse_timed_lyrics_data(&timed_val);
        assert_eq!(timed, vec![(1.5, "One more time".to_string())]);
    }
}
