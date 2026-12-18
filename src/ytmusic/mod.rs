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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistPage {
    pub id: String,
    pub name: String,
    pub subscribers: String,
    pub top_songs: Vec<Track>,
    pub shelves: Vec<Shelf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsPage {
    pub text: String,
    pub source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LikeStatus {
    Like,
    Indifferent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistPage {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub thumbnail: String,
    pub tracks: Vec<Track>,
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
        let http = reqwest::Client::builder()
            .user_agent(WEB_UA)
            .timeout(Duration::from_secs(20))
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
        let body = json!({ "context": self.context(), "browseId": "FEmusic_home" });
        let val = self.post_innertube("browse", body, creds).await?;
        Ok((parse_shelves(&val), parse_home_moods(&val)))
    }

    pub async fn explore(&self, creds: Option<&AuthCreds>) -> Result<Vec<Shelf>, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_explore" });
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

    pub async fn liked_songs(&self, creds: &AuthCreds) -> Result<Vec<Track>, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_liked_videos" });
        let val = self.post_innertube("browse", body, Some(creds)).await?;
        Ok(parse_track_list(&val))
    }

    pub async fn history(&self, creds: &AuthCreds) -> Result<Vec<Track>, ApiError> {
        let body = json!({ "context": self.context(), "browseId": "FEmusic_history" });
        let val = self.post_innertube("browse", body, Some(creds)).await?;
        Ok(parse_track_list(&val))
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
        let mut body = json!({ "context": self.context(), "query": query });
        if let Some(params) = filter.params() {
            body["params"] = json!(params);
        }
        let val = self.post_innertube("search", body, creds).await?;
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
        let text = text_runs(
            val.pointer("/contents/sectionListRenderer/contents/0/musicDescriptionShelfRenderer/description"),
        );
        let source = text_runs(
            val.pointer("/contents/sectionListRenderer/contents/0/musicDescriptionShelfRenderer/footer"),
        )
        .unwrap_or_default();
        Ok(text.map(|t| LyricsPage { text: t, source }))
    }

    pub async fn rate_song(
        &self,
        video_id: &str,
        status: LikeStatus,
        creds: &AuthCreds,
    ) -> Result<LikeStatus, ApiError> {
        let endpoint = match status {
            LikeStatus::Like => "like/like",
            LikeStatus::Indifferent => "like/removelike",
        };
        let body = json!({
            "context": self.context(),
            "target": { "videoId": video_id }
        });
        let _ = self.post_innertube(endpoint, body, Some(creds)).await?;
        Ok(status)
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
    let mut out = Vec::new();
    let chips = root.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/header/chipCloudRenderer/chips");
    if let Some(arr) = chips.and_then(Value::as_array) {
        for chip in arr {
            if let Some(label) = text_runs(chip.pointer("/chipCloudChipRenderer/text")) {
                if !out.contains(&label) {
                    out.push(label);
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

    Some(Track {
        id: video_id,
        title,
        artist,
        album: String::new(),
        length: parse_duration_label(&duration_label),
        duration_label,
        thumbnail,
    })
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
                    });
                }
            }
        }
    }
    out
}

fn find_lyrics_browse_id(node: &Value) -> Option<String> {
    let tabs = node.pointer("/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs")?.as_array()?;
    for tab in tabs {
        let bid = tab
            .pointer("/tabRenderer/endpoint/browseEndpoint/browseId")
            .and_then(Value::as_str)?;
        if bid.starts_with("MPLYt") {
            return Some(bid.to_string());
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
}
