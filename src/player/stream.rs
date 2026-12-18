//! Resolución de streams de audio de YouTube con cascada multi-cliente
//! (`IOS` → `ANDROID_VR` → `ANDROID` → `TVHTML5_SIMPLY_EMBEDDED_PLAYER`),
//! soporte de `adaptiveFormats` de solo audio, diagnóstico explícito de `signatureCipher`
//! y caché LRU multiplataforma en disco.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};

use crate::auth;
use crate::error::PlayerError;
use crate::player::cipher;
use crate::ytmusic::AuthCreds;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptionTrack {
    pub base_url: String,
    pub language_code: String,
    pub name: String,
}

static CAPTION_CACHE: OnceLock<StdMutex<HashMap<String, Vec<CaptionTrack>>>> = OnceLock::new();

pub fn cached_caption_tracks(video_id: &str) -> Vec<CaptionTrack> {
    CAPTION_CACHE
        .get_or_init(|| StdMutex::new(HashMap::new()))
        .lock()
        .ok()
        .and_then(|m| m.get(video_id).cloned())
        .unwrap_or_default()
}

fn store_caption_tracks(video_id: &str, tracks: Vec<CaptionTrack>) {
    if tracks.is_empty() {
        return;
    }
    if let Ok(mut m) = CAPTION_CACHE
        .get_or_init(|| StdMutex::new(HashMap::new()))
        .lock()
    {
        m.insert(video_id.to_string(), tracks);
    }
}

pub fn extract_caption_tracks(payload: &Value) -> Vec<CaptionTrack> {
    let Some(arr) = payload
        .pointer("/captions/playerCaptionsTracklistRenderer/captionTracks")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|t| {
            let base_url = t.get("baseUrl").and_then(Value::as_str)?.to_string();
            let language_code = t
                .get("languageCode")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let name = t
                .pointer("/name/simpleText")
                .and_then(Value::as_str)
                .or_else(|| t.pointer("/name/runs/0/text").and_then(Value::as_str))
                .unwrap_or(&language_code)
                .to_string();
            Some(CaptionTrack {
                base_url,
                language_code,
                name,
            })
        })
        .collect()
}

fn shared_http_clients(proxy: &str) -> Result<(reqwest::Client, reqwest::Client), PlayerError> {
    let proxy = proxy.trim();
    if proxy.is_empty() {
        static CLIENTS: OnceLock<Result<(reqwest::Client, reqwest::Client), String>> =
            OnceLock::new();
        let res = CLIENTS.get_or_init(|| {
            let h1 = reqwest::Client::builder()
                .http1_only()
                .timeout(Duration::from_secs(15))
                .build()
                .map_err(|e| e.to_string())?;
            let dl = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(20))
                .build()
                .map_err(|e| e.to_string())?;
            Ok((h1, dl))
        });
        return res
            .clone()
            .map_err(PlayerError::Download);
    }

    let p = reqwest::Proxy::all(proxy).map_err(|e| PlayerError::Download(format!("Proxy inválido: {e}")))?;
    let h1 = reqwest::Client::builder()
        .http1_only()
        .proxy(p.clone())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| PlayerError::Download(e.to_string()))?;
    let dl = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .proxy(p)
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| PlayerError::Download(e.to_string()))?;
    Ok((h1, dl))
}

pub const MAX_CACHE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InnerTubePlayerClient {
    WebRemix,
    Web,
    Tv,
    Ios,
    AndroidVr,
    Android,
    TvEmbedded,
}

impl InnerTubePlayerClient {
    pub const CASCADE: [Self; 4] = [
        Self::Ios,
        Self::AndroidVr,
        Self::Android,
        Self::TvEmbedded,
    ];

    fn endpoint_url(self) -> &'static str {
        match self {
            Self::WebRemix => "https://music.youtube.com/youtubei/v1/player?prettyPrint=false",
            _ => "https://www.youtube.com/youtubei/v1/player?prettyPrint=false",
        }
    }

    fn client_name(self) -> &'static str {
        match self {
            Self::WebRemix => "WEB_REMIX",
            Self::Web => "WEB",
            Self::Tv => "TVHTML5",
            Self::Ios => "IOS",
            Self::AndroidVr => "ANDROID_VR",
            Self::Android => "ANDROID",
            Self::TvEmbedded => "TVHTML5_SIMPLY_EMBEDDED_PLAYER",
        }
    }

    fn client_version(self) -> &'static str {
        match self {
            Self::WebRemix => "1.20241127.01.00",
            Self::Web => "2.20241127.01.00",
            Self::Tv => "7.20241127.14.00",
            Self::Ios => "20.10.4",
            Self::AndroidVr => "1.60.19",
            Self::Android => "21.26.364",
            Self::TvEmbedded => "2.0",
        }
    }

    fn client_id_header(self) -> &'static str {
        match self {
            Self::WebRemix => "67",
            Self::Web => "1",
            Self::Tv => "7",
            Self::Ios => "5",
            Self::AndroidVr => "28",
            Self::Android => "3",
            Self::TvEmbedded => "85",
        }
    }

    fn user_agent(self) -> &'static str {
        match self {
            Self::WebRemix | Self::Web => "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            Self::Tv | Self::TvEmbedded => {
                "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version"
            }
            Self::Ios => "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X)",
            Self::AndroidVr => "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
            Self::Android => "com.google.android.youtube/21.26.364 (Linux; U; Android 11) gzip",
        }
    }

    fn payload(self, video_id: &str, sts: Option<&str>) -> Value {
        let mut client = json!({
            "clientName": self.client_name(),
            "clientVersion": self.client_version(),
            "hl": "es",
            "gl": "US"
        });
        match self {
            Self::WebRemix | Self::Web | Self::Tv => {}
            Self::Ios => {
                client["deviceMake"] = json!("Apple");
                client["deviceModel"] = json!("iPhone16,2");
                client["osName"] = json!("iPhone");
                client["osVersion"] = json!("18.3.2.22D82");
            }
            Self::AndroidVr => {
                client["androidSdkVersion"] = json!(32);
                client["osName"] = json!("Android");
                client["osVersion"] = json!("12L");
            }
            Self::Android => {
                client["androidSdkVersion"] = json!(30);
                client["userAgent"] = json!(self.user_agent());
                client["osName"] = json!("Android");
                client["osVersion"] = json!("11");
            }
            Self::TvEmbedded => {
                client["clientScreen"] = json!("EMBED");
            }
        }
        let mut body = json!({
            "context": { "client": client },
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true
        });
        if let Some(s) = sts {
            if let Ok(n) = s.parse::<u64>() {
                body["playbackContext"] = json!({
                    "contentPlaybackContext": { "signatureTimestamp": n }
                });
            }
        }
        if self == Self::TvEmbedded {
            body["context"]["thirdParty"] = json!({ "embedUrl": "https://music.youtube.com/" });
        }
        body
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedStream {
    pub url: String,
    pub user_agent: String,
    pub mime_type: String,
    pub itag: u64,
    pub client: InnerTubePlayerClient,
}

/// Selecciona el mejor stream reproducible de una respuesta `/player` de InnerTube.
/// Prioriza `adaptiveFormats` de solo audio (`itag` 140/139/251) y usa `formats` (`18`) como fallback.
pub fn select_playable_stream(
    payload: &Value,
    client: InnerTubePlayerClient,
) -> Result<ResolvedStream, PlayerError> {
    candidate_streams(payload, client)
        .map(|mut list| list.remove(0))
}

/// Devuelve los streams candidatos ordenados por prioridad (solo audio primero, luego muxed).
pub fn candidate_streams(
    payload: &Value,
    client: InnerTubePlayerClient,
) -> Result<Vec<ResolvedStream>, PlayerError> {
    candidate_streams_with_itags(payload, client, &[140, 251, 139, 250, 249])
}

pub fn candidate_streams_with_itags(
    payload: &Value,
    client: InnerTubePlayerClient,
    preferred_itags: &[u64],
) -> Result<Vec<ResolvedStream>, PlayerError> {
    let status = payload
        .pointer("/playabilityStatus/status")
        .and_then(Value::as_str)
        .unwrap_or("ERROR");
    if status != "OK" {
        let reason = payload
            .pointer("/playabilityStatus/reason")
            .and_then(Value::as_str)
            .unwrap_or("sin detalle")
            .to_string();
        return Err(PlayerError::Unplayable { reason });
    }

    let adaptive = payload
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let muxed = payload
        .pointer("/streamingData/formats")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut out = Vec::new();

    // 1. Solo audio directo en adaptiveFormats según preferencia de calidad
    for &target in preferred_itags {
        if let Some(f) = adaptive.iter().find(|f| {
            f.get("itag").and_then(Value::as_u64) == Some(target)
                && f.get("url").and_then(Value::as_str).is_some()
        }) {
            out.push(build_resolved(f, client));
        }
    }

    // 2. Fallback a formats muxed con URL directa (itag 18 primero)
    if let Some(f) = muxed
        .iter()
        .find(|f| f.get("itag").and_then(Value::as_u64) == Some(18) && f.get("url").is_some())
    {
        out.push(build_resolved(f, client));
    }
    for f in muxed {
        if f.get("url").and_then(Value::as_str).is_some() {
            let r = build_resolved(f, client);
            if !out.iter().any(|x| x.itag == r.itag) {
                out.push(r);
            }
        }
    }

    if !out.is_empty() {
        return Ok(out);
    }

    let has_cipher = adaptive
        .iter()
        .chain(muxed.iter())
        .any(|f| f.get("signatureCipher").is_some() || f.get("cipher").is_some());
    if has_cipher {
        return Err(PlayerError::SignatureCipherRequired);
    }

    Err(PlayerError::Unplayable {
        reason: "no hay formatos con URL directa".into(),
    })
}

fn decipher_candidates(
    payload: &Value,
    client: InnerTubePlayerClient,
    player_cipher: &cipher::PlayerCipher,
    preferred_itags: &[u64],
    video_mode: bool,
) -> Result<Vec<ResolvedStream>, PlayerError> {
    let adaptive = payload
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let muxed = payload
        .pointer("/streamingData/formats")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut out = Vec::new();
    if !video_mode {
        for &target in preferred_itags {
            if let Some(f) = adaptive
                .iter()
                .find(|f| f.get("itag").and_then(Value::as_u64) == Some(target))
            {
                if let Some(raw_cipher) = f
                    .get("signatureCipher")
                    .or_else(|| f.get("cipher"))
                    .and_then(Value::as_str)
                {
                    if let Ok(url) = cipher::unpack_signature_cipher(raw_cipher, player_cipher) {
                        out.push(ResolvedStream {
                            url,
                            user_agent: client.user_agent().to_string(),
                            mime_type: f
                                .get("mimeType")
                                .and_then(Value::as_str)
                                .unwrap_or("audio/mp4")
                                .to_string(),
                            itag: target,
                            client,
                        });
                    }
                }
            }
        }
    }
    for f in muxed {
        if let Some(raw_cipher) = f
            .get("signatureCipher")
            .or_else(|| f.get("cipher"))
            .and_then(Value::as_str)
        {
            if let Ok(url) = cipher::unpack_signature_cipher(raw_cipher, player_cipher) {
                out.push(ResolvedStream {
                    url,
                    user_agent: client.user_agent().to_string(),
                    mime_type: f
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("video/mp4")
                        .to_string(),
                    itag: f.get("itag").and_then(Value::as_u64).unwrap_or(18),
                    client,
                });
            }
        }
    }
    if video_mode {
        out.sort_by_key(|s| match s.itag {
            22 => 0,
            18 => 1,
            _ => 2,
        });
    }
    if out.is_empty() {
        Err(PlayerError::SignatureCipherRequired)
    } else {
        Ok(out)
    }
}

fn candidate_video_streams(
    payload: &Value,
    client: InnerTubePlayerClient,
) -> Result<Vec<ResolvedStream>, PlayerError> {
    let status = payload
        .pointer("/playabilityStatus/status")
        .and_then(Value::as_str)
        .unwrap_or("ERROR");
    if status != "OK" {
        let reason = payload
            .pointer("/playabilityStatus/reason")
            .and_then(Value::as_str)
            .unwrap_or("sin detalle")
            .to_string();
        return Err(PlayerError::Unplayable { reason });
    }
    let muxed = payload
        .pointer("/streamingData/formats")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut out = Vec::new();
    for target in [22u64, 18] {
        if let Some(f) = muxed
            .iter()
            .find(|f| f.get("itag").and_then(Value::as_u64) == Some(target) && f.get("url").is_some())
        {
            out.push(build_resolved(f, client));
        }
    }
    for f in muxed {
        let is_video = f
            .get("mimeType")
            .and_then(Value::as_str)
            .is_none_or(|m| m.starts_with("video/"));
        if is_video && f.get("url").and_then(Value::as_str).is_some() {
            let r = build_resolved(f, client);
            if !out.iter().any(|x| x.itag == r.itag) {
                out.push(r);
            }
        }
    }
    if !out.is_empty() {
        return Ok(out);
    }
    if muxed
        .iter()
        .any(|f| f.get("signatureCipher").is_some() || f.get("cipher").is_some())
    {
        return Err(PlayerError::SignatureCipherRequired);
    }
    Err(PlayerError::Unplayable {
        reason: "no hay formato de vídeo muxed disponible".into(),
    })
}

fn build_resolved(f: &Value, client: InnerTubePlayerClient) -> ResolvedStream {
    ResolvedStream {
        url: f.get("url").and_then(Value::as_str).unwrap_or_default().to_string(),
        user_agent: client.user_agent().to_string(),
        mime_type: f
            .get("mimeType")
            .and_then(Value::as_str)
            .unwrap_or("audio/mp4")
            .to_string(),
        itag: f.get("itag").and_then(Value::as_u64).unwrap_or(0),
        client,
    }
}

pub async fn resolve_and_cache(
    video_id: &str,
    creds: Option<&AuthCreds>,
) -> Result<PathBuf, PlayerError> {
    resolve_and_cache_with_options(video_id, creds, &[140, 251, 139, 250, 249], MAX_CACHE_BYTES)
        .await
}

pub async fn resolve_and_cache_with_options(
    video_id: &str,
    creds: Option<&AuthCreds>,
    preferred_itags: &[u64],
    max_cache_bytes: u64,
) -> Result<PathBuf, PlayerError> {
    resolve_and_cache_full(video_id, creds, preferred_itags, max_cache_bytes, false, "").await
}

pub async fn resolve_and_cache_full(
    video_id: &str,
    creds: Option<&AuthCreds>,
    preferred_itags: &[u64],
    max_cache_bytes: u64,
    video_mode: bool,
    proxy: &str,
) -> Result<PathBuf, PlayerError> {
    if !valid_video_id(video_id) {
        return Err(PlayerError::InvalidVideoId);
    }

    let ext = if video_mode { "video" } else { "audio" };
    let cache_file = cache_dir().join(format!("{video_id}.{ext}"));
    if let Ok(meta) = tokio::fs::metadata(&cache_file).await {
        if meta.len() > 10_000 {
            return Ok(cache_file);
        }
    }

    let (http, dl_http) = shared_http_clients(proxy)?;
    let mut last_err = PlayerError::Unplayable {
        reason: "sin respuesta".into(),
    };

    for attempt in 0..2 {
        let mut saw_403_410 = false;
        let order: Vec<InnerTubePlayerClient> = match creds {
            Some(AuthCreds::Browser { .. }) => {
                if video_mode {
                    vec![
                        InnerTubePlayerClient::WebRemix,
                        InnerTubePlayerClient::Web,
                        InnerTubePlayerClient::Tv,
                        InnerTubePlayerClient::Ios,
                        InnerTubePlayerClient::AndroidVr,
                    ]
                } else {
                    vec![
                        InnerTubePlayerClient::WebRemix,
                        InnerTubePlayerClient::Tv,
                        InnerTubePlayerClient::Ios,
                        InnerTubePlayerClient::AndroidVr,
                    ]
                }
            }
            Some(AuthCreds::Bearer(_)) => vec![
                InnerTubePlayerClient::AndroidVr,
                InnerTubePlayerClient::Android,
                InnerTubePlayerClient::Ios,
                InnerTubePlayerClient::TvEmbedded,
            ],
            None => {
                if video_mode {
                    vec![
                        InnerTubePlayerClient::Web,
                        InnerTubePlayerClient::Ios,
                        InnerTubePlayerClient::AndroidVr,
                        InnerTubePlayerClient::Android,
                    ]
                } else {
                    InnerTubePlayerClient::CASCADE.to_vec()
                }
            }
        };

        let player_cipher = cipher::cached_player_cipher(&http).await;
        let sts = player_cipher.as_ref().and_then(|c| c.sts.as_deref());

        for client in order {
            let mut req = http
                .post(client.endpoint_url())
                .header("user-agent", client.user_agent())
                .header("x-youtube-client-name", client.client_id_header())
                .header("x-youtube-client-version", client.client_version())
                .json(&client.payload(video_id, sts));
            if let Some(c) = creds {
                match c {
                    AuthCreds::Bearer(tok) if client != InnerTubePlayerClient::TvEmbedded => {
                        req = req.bearer_auth(tok);
                    }
                    AuthCreds::Browser { cookie, sapisid }
                        if matches!(
                            client,
                            InnerTubePlayerClient::WebRemix
                                | InnerTubePlayerClient::Web
                                | InnerTubePlayerClient::Tv
                        ) =>
                    {
                        let origin = if client == InnerTubePlayerClient::WebRemix {
                            "https://music.youtube.com"
                        } else {
                            "https://www.youtube.com"
                        };
                        req = req
                            .header("cookie", cookie)
                            .header(
                                "authorization",
                                auth::sapisid_hash_for_origin(sapisid, origin),
                            )
                            .header("origin", origin)
                            .header("x-origin", origin)
                            .header("x-goog-authuser", "0");
                    }
                    _ => {}
                }
            }
            let Ok(resp) = req.send().await else {
                continue;
            };
            let Ok(payload) = resp.json::<Value>().await else {
                continue;
            };

            let caps = extract_caption_tracks(&payload);
            if !caps.is_empty() {
                store_caption_tracks(video_id, caps);
            }

            let raw_res = if video_mode {
                candidate_video_streams(&payload, client)
            } else {
                candidate_streams_with_itags(&payload, client, preferred_itags)
            };

            let resolved_list = match raw_res {
                Ok(mut list) => {
                    if let Some(ref c) = player_cipher {
                        for s in &mut list {
                            s.url = cipher::apply_n_param(&s.url, c);
                        }
                    }
                    Ok(list)
                }
                Err(PlayerError::SignatureCipherRequired) => {
                    if let Some(ref c) = player_cipher {
                        decipher_candidates(&payload, client, c, preferred_itags, video_mode)
                    } else {
                        Err(PlayerError::SignatureCipherRequired)
                    }
                }
                Err(e) => Err(e),
            };
            match resolved_list {
                Ok(streams) => {
                    if let Some(stream) = streams.into_iter().next() {
                        match download_to_cache(&dl_http, &stream, &cache_file).await {
                            Ok(()) => {
                                prune_lru_cache(&cache_dir(), max_cache_bytes, Some(&cache_file));
                                return Ok(cache_file);
                            }
                            Err(e) => {
                                if let PlayerError::Download(ref m) = e {
                                    if m.contains("403") || m.contains("410") {
                                        saw_403_410 = true;
                                    }
                                }
                                last_err = e;
                            }
                        }
                    }
                }
                Err(e) => {
                    let is_empty_detail = matches!(
                        e,
                        PlayerError::Unplayable { ref reason } if reason == "sin detalle"
                    );
                    let is_unauth_bot_check = creds.is_some()
                        && !matches!(
                            client,
                            InnerTubePlayerClient::WebRemix
                                | InnerTubePlayerClient::Web
                                | InnerTubePlayerClient::Tv
                        )
                        && matches!(
                            e,
                            PlayerError::Unplayable { ref reason }
                                if reason.contains("Inicia sesión") || reason.contains("Sign in")
                        )
                        && !matches!(
                            last_err,
                            PlayerError::Unplayable { ref reason } if reason == "sin respuesta"
                        );
                    if !is_empty_detail && !is_unauth_bot_check {
                        last_err = e;
                    }
                }
            }
        }

        if attempt == 0 && saw_403_410 {
            cipher::invalidate_cached_cipher().await;
            continue;
        }
        break;
    }

    if creds.is_none() {
        if let PlayerError::Download(ref msg) = last_err {
            if msg.contains("403") {
                return Err(PlayerError::Unplayable {
                    reason: "YouTube bloqueó la descarga completa sin sesión. Inicia sesión en «Cuenta».".into(),
                });
            }
        }
    }

    Err(last_err)
}

async fn get_range_following_redirects(
    http: &reqwest::Client,
    initial_url: &str,
    user_agent: &str,
    range: Option<&str>,
) -> Result<reqwest::Response, PlayerError> {
    let mut url = initial_url.to_string();
    for _ in 0..5 {
        let mut req = http.get(&url).header("user-agent", user_agent);
        if let Some(r) = range {
            req = req.header("range", r);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| PlayerError::Download(e.to_string()))?;
        if resp.status().is_redirection() {
            if let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok()) {
                url = loc.to_string();
                continue;
            }
        }
        return Ok(resp);
    }
    Err(PlayerError::Download("demasiadas redirecciones CDN".into()))
}

async fn download_to_cache(
    http: &reqwest::Client,
    stream: &ResolvedStream,
    dest: &Path,
) -> Result<(), PlayerError> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| PlayerError::Download(e.to_string()))?;
    }

    let probe = get_range_following_redirects(
        http,
        &stream.url,
        &stream.user_agent,
        Some("bytes=0-1023"),
    )
    .await?;

    if !probe.status().is_success() {
        return Err(PlayerError::Download(format!("CDN probe HTTP {}", probe.status())));
    }

    let total = probe
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.rsplit('/').next()?.parse::<u64>().ok());

    let tmp = dest.with_extension("partial");
    let range_hdr = total
        .filter(|&n| n > 0)
        .map(|n| format!("bytes=0-{}", n - 1));
    let mut resp = get_range_following_redirects(
        http,
        &stream.url,
        &stream.user_agent,
        range_hdr.as_deref(),
    )
    .await?;
    if !resp.status().is_success() {
        return Err(PlayerError::Download(format!("CDN HTTP {}", resp.status())));
    }

    let mut file = tokio::fs::File::create(&tmp)
        .await
        .map_err(|e| PlayerError::Download(e.to_string()))?;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| PlayerError::Download(e.to_string()))?
    {
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
            .await
            .map_err(|e| PlayerError::Download(e.to_string()))?;
    }
    tokio::io::AsyncWriteExt::flush(&mut file)
        .await
        .map_err(|e| PlayerError::Download(e.to_string()))?;

    tokio::fs::rename(&tmp, dest)
        .await
        .map_err(|e| PlayerError::Download(e.to_string()))?;
    Ok(())
}

pub fn valid_video_id(id: &str) -> bool {
    let len = id.len();
    (8..=16).contains(&len)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn cache_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("eigen").join("cache");
    }
    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join("Library/Caches/eigen");
    }
    std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".cache")
        })
        .join("eigen")
}

pub fn prune_lru_cache(dir: &Path, max_bytes: u64, keep: Option<&Path>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if keep.is_some_and(|k| k == p) {
                return None;
            }
            let meta = e.metadata().ok()?;
            meta.is_file().then(|| {
                let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                (p, meta.len(), mtime)
            })
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
    if total <= max_bytes {
        return;
    }
    files.sort_by_key(|(_, _, t)| *t);
    for (p, len, _) in files {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_file(p).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_caption_tracks_from_player_payload() {
        let payload = json!({
            "captions": {
                "playerCaptionsTracklistRenderer": {
                    "captionTracks": [
                        {
                            "baseUrl": "https://www.youtube.com/api/timedtext?v=abc",
                            "languageCode": "es",
                            "name": { "simpleText": "Español" }
                        }
                    ]
                }
            }
        });
        let tracks = extract_caption_tracks(&payload);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].language_code, "es");
        assert_eq!(tracks[0].name, "Español");
    }

    #[test]
    fn decipher_candidates_respects_preferred_itags() {
        let payload = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "adaptiveFormats": [
                    { "itag": 140, "mimeType": "audio/mp4", "signatureCipher": "s=123&sp=sig&url=https%3A%2F%2Fexample.com%2Fa" },
                    { "itag": 251, "mimeType": "audio/webm", "signatureCipher": "s=456&sp=sig&url=https%3A%2F%2Fexample.com%2Fb" }
                ]
            }
        });
        let cipher = cipher::PlayerCipher {
            sts: None,
            ops: vec![cipher::CipherOp::Reverse],
            js: None,
        };
        let list = decipher_candidates(&payload, InnerTubePlayerClient::WebRemix, &cipher, &[251, 140], false)
            .expect("decipher");
        assert_eq!(list[0].itag, 251);
        assert_eq!(list[1].itag, 140);
    }

    #[test]
    fn candidate_video_streams_falls_back_to_any_muxed_video() {
        let payload = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "formats": [
                    { "itag": 37, "mimeType": "video/mp4; codecs=\"avc1\"", "url": "https://example.com/v37" }
                ]
            }
        });
        let list = candidate_video_streams(&payload, InnerTubePlayerClient::Web).expect("video");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].itag, 37);
    }
}
