//! Servidor HTTP/WebSocket de control remoto compatible con `/api/v1/*` de Pear Desktop,
//! Web Remote UI autocontenida (`GET /`), stream SSE (`GET /api/v1/events`),
//! WebSocket RFC 6455 (`GET /api/v1/ws`), servidor opcional Tuna OBS (`127.0.0.1:1608`)
//! y servicio de archivos de audio en caché para reproducción en Chromecast.

pub mod cast;

use std::net::{IpAddr, SocketAddr, UdpSocket as StdUdpSocket};
use std::sync::Arc;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, Mutex};

use crate::player::stream;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLrcLine {
    pub time_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RemotePlaybackState {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub video_id: String,
    pub image_src: Option<String>,
    pub elapsed_seconds: f64,
    pub song_duration: f64,
    pub is_paused: bool,
    pub is_muted: bool,
    pub volume: u8,
    pub like_status: String,
    pub repeat_mode: String,
    pub shuffle: bool,
    pub playback_rate: f64,
    pub lyrics_synced: Vec<RemoteLrcLine>,
    pub lyrics_plain: Option<String>,
    pub queue: Vec<RemoteQueueItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteQueueItem {
    pub video_id: String,
    pub title: String,
    pub artist: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RemoteCommand {
    TogglePlay,
    Play,
    Pause,
    Next,
    Previous,
    Seek(f64),
    GoBack(f64),
    GoForward(f64),
    SetVolume(f32),
    ToggleMute,
    Like,
    Dislike,
    ToggleShuffle,
    CycleRepeat,
    PlayIndex(usize),
    SetRate(f64),
}

pub struct RemoteServerHandle {
    state_tx: watch::Sender<RemotePlaybackState>,
    shutdown_tx: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    pub port: u16,
    pub bound_lan: bool,
}

impl RemoteServerHandle {
    pub fn update_state(&self, state: RemotePlaybackState) {
        let _ = self.state_tx.send(state);
    }

    pub fn subscribe(&self) -> watch::Receiver<RemotePlaybackState> {
        self.state_tx.subscribe()
    }

    pub async fn stop(&self) {
        if let Some(tx) = self.shutdown_tx.lock().await.take() {
            let _ = tx.send(());
        }
    }
}

/// Inicia el servidor HTTP/WebSocket en `127.0.0.1:<port>` (o `0.0.0.0:<port>` si `allow_lan`).
pub async fn start_remote_server(
    port: u16,
    allow_lan: bool,
    auth_token: Option<String>,
    cmd_tx: mpsc::UnboundedSender<RemoteCommand>,
) -> Result<Arc<RemoteServerHandle>, String> {
    let ip = if allow_lan {
        [0, 0, 0, 0]
    } else {
        [127, 0, 0, 1]
    };
    let addr: SocketAddr = (ip, port).into();
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("No se pudo abrir puerto remoto {port}: {e}"))?;
    let actual_port = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();

    let token = auth_token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let token_arc = Arc::new(token);

    let (state_tx, state_rx) = watch::channel(RemotePlaybackState::default());
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { continue; };
                    let rx = state_rx.clone();
                    let tx = cmd_tx.clone();
                    let tok = Arc::clone(&token_arc);
                    tokio::spawn(async move {
                        let _ = handle_http_conn(stream, rx, tx, tok).await;
                    });
                }
            }
        }
    });

    Ok(Arc::new(RemoteServerHandle {
        state_tx,
        shutdown_tx: Mutex::new(Some(shutdown_tx)),
        port: actual_port,
        bound_lan: allow_lan,
    }))
}

/// Servidor local ligero compatible con OBS Tuna en `127.0.0.1:1608`.
pub async fn start_tuna_server(
    state_rx: watch::Receiver<RemotePlaybackState>,
) -> Result<tokio::sync::oneshot::Sender<()>, String> {
    let listener = TcpListener::bind("127.0.0.1:1608")
        .await
        .map_err(|e| format!("Tuna OBS puerto 1608 ocupado: {e}"))?;
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((mut sock, _)) = accepted else { continue; };
                    let st = state_rx.borrow().clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 512];
                        let _ = sock.read(&mut buf).await;
                        let payload = json!({
                            "status": if st.is_paused { "stopped" } else { "playing" },
                            "cover_url": st.image_src.unwrap_or_default(),
                            "title": st.title,
                            "artists": [st.artist],
                            "album": st.album,
                            "progress": (st.elapsed_seconds * 1000.0) as u64,
                            "duration": (st.song_duration * 1000.0) as u64,
                        })
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                            payload.len()
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            }
        }
    });
    Ok(shutdown_tx)
}

/// Obtiene la IP LAN local saliente para construir URLs accesibles desde Chromecast y móvil.
pub fn local_lan_ip() -> Option<IpAddr> {
    let sock = StdUdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    Some(sock.local_addr().ok()?.ip())
}

fn check_bearer(required: Option<&str>, auth_header: Option<&str>) -> bool {
    let Some(expected) = required else {
        return true;
    };
    let Some(hdr) = auth_header else {
        return false;
    };
    hdr.strip_prefix("Bearer ")
        .or_else(|| hdr.strip_prefix("bearer "))
        .is_some_and(|got| got.trim() == expected)
}

pub fn ws_accept_key(client_key: &str) -> String {
    const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let mut hasher = Sha1::new();
    hasher.update(client_key.trim().as_bytes());
    hasher.update(GUID.as_bytes());
    STANDARD.encode(hasher.finalize())
}

pub fn encode_ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(10 + payload.len());
    out.push(0x80 | (opcode & 0x0F));
    let len = payload.len();
    if len <= 125 {
        out.push(len as u8);
    } else if len <= 65535 {
        out.push(126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

async fn read_ws_frame(sock: &mut TcpStream) -> std::io::Result<Option<(u8, Vec<u8>)>> {
    let mut hdr = [0u8; 2];
    if sock.read_exact(&mut hdr).await.is_err() {
        return Ok(None);
    }
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;
    let mut len = (hdr[1] & 0x7F) as u64;
    if len == 126 {
        let mut ext = [0u8; 2];
        sock.read_exact(&mut ext).await?;
        len = u16::from_be_bytes(ext) as u64;
    } else if len == 127 {
        let mut ext = [0u8; 8];
        sock.read_exact(&mut ext).await?;
        len = u64::from_be_bytes(ext);
    }
    if len > 256 * 1024 {
        return Ok(None);
    }
    let mut mask = [0u8; 4];
    if masked {
        sock.read_exact(&mut mask).await?;
    }
    let mut payload = vec![0u8; len as usize];
    if !payload.is_empty() {
        sock.read_exact(&mut payload).await?;
    }
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Ok(Some((opcode, payload)))
}

async fn serve_websocket(
    mut sock: TcpStream,
    ws_key: &str,
    mut state_rx: watch::Receiver<RemotePlaybackState>,
    cmd_tx: mpsc::UnboundedSender<RemoteCommand>,
) -> std::io::Result<()> {
    let accept = ws_accept_key(ws_key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    sock.write_all(resp.as_bytes()).await?;

    let initial = serde_json::to_vec(&*state_rx.borrow()).unwrap_or_else(|_| b"{}".to_vec());
    sock.write_all(&encode_ws_frame(0x1, &initial)).await?;

    loop {
        tokio::select! {
            res = state_rx.changed() => {
                if res.is_err() {
                    break;
                }
                let data = serde_json::to_vec(&*state_rx.borrow()).unwrap_or_else(|_| b"{}".to_vec());
                if sock.write_all(&encode_ws_frame(0x1, &data)).await.is_err() {
                    break;
                }
            }
            frame = read_ws_frame(&mut sock) => {
                let Ok(Some((opcode, payload))) = frame else {
                    break;
                };
                match opcode {
                    0x8 => {
                        let _ = sock.write_all(&encode_ws_frame(0x8, &[])).await;
                        break;
                    }
                    0x9 => {
                        let _ = sock.write_all(&encode_ws_frame(0xA, &payload)).await;
                    }
                    0x1 => {
                        if let Some(cmd) = parse_ws_command(&payload) {
                            let _ = cmd_tx.send(cmd);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

pub fn parse_ws_command(payload: &[u8]) -> Option<RemoteCommand> {
    let v: Value = serde_json::from_slice(payload).ok()?;
    let cmd = v
        .get("command")
        .or_else(|| v.get("type"))
        .and_then(Value::as_str)?;
    match cmd {
        "toggle-play" => Some(RemoteCommand::TogglePlay),
        "play" => Some(RemoteCommand::Play),
        "pause" => Some(RemoteCommand::Pause),
        "next" => Some(RemoteCommand::Next),
        "previous" => Some(RemoteCommand::Previous),
        "toggle-mute" => Some(RemoteCommand::ToggleMute),
        "like" => Some(RemoteCommand::Like),
        "dislike" => Some(RemoteCommand::Dislike),
        "shuffle" => Some(RemoteCommand::ToggleShuffle),
        "repeat" | "switch-repeat" => Some(RemoteCommand::CycleRepeat),
        "seek" => v
            .get("seconds")
            .and_then(Value::as_f64)
            .map(|s| RemoteCommand::Seek(s.max(0.0))),
        "volume" => v
            .get("volume")
            .and_then(Value::as_f64)
            .map(|vol| RemoteCommand::SetVolume((vol / 100.0).clamp(0.0, 1.0) as f32)),
        "play-index" => v
            .get("index")
            .and_then(Value::as_u64)
            .map(|i| RemoteCommand::PlayIndex(i as usize)),
        "rate" => v
            .get("rate")
            .and_then(Value::as_f64)
            .map(|r| RemoteCommand::SetRate(r.clamp(0.5, 2.0))),
        _ => None,
    }
}

async fn handle_http_conn(
    stream: TcpStream,
    state_rx: watch::Receiver<RemotePlaybackState>,
    cmd_tx: mpsc::UnboundedSender<RemoteCommand>,
    auth_token: Arc<Option<String>>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).await? == 0 {
        return Ok(());
    }
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or(raw_path);

    let mut content_len = 0usize;
    let mut range_hdr: Option<String> = None;
    let mut auth_hdr: Option<String> = None;
    let mut ws_key: Option<String> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("range") {
                range_hdr = Some(v.trim().to_string());
            } else if k.eq_ignore_ascii_case("authorization") {
                auth_hdr = Some(v.trim().to_string());
            } else if k.eq_ignore_ascii_case("sec-websocket-key") {
                ws_key = Some(v.trim().to_string());
            }
        }
    }

    let mut body = vec![0u8; content_len.min(64 * 1024)];
    if !body.is_empty() {
        reader.read_exact(&mut body).await?;
    }
    let mut sock = reader.into_inner();

    if method == "OPTIONS" {
        return sock
            .write_all(
                b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
    }

    if method == "GET" && path == "/api/v1/ws" {
        if let Some(key) = ws_key {
            return serve_websocket(sock, &key, state_rx, cmd_tx).await;
        }
    }

    if method == "GET" && (path == "/" || path == "/index.html") {
        let html = WEB_REMOTE_HTML;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        return sock.write_all(resp.as_bytes()).await;
    }

    if method == "GET" && path == "/api/v1/events" {
        return serve_sse(&mut sock, state_rx).await;
    }

    if method == "GET" && path.starts_with("/api/v1/cast/media/") {
        let vid = path.trim_start_matches("/api/v1/cast/media/");
        return serve_cached_audio(&mut sock, vid, range_hdr.as_deref()).await;
    }

    if method == "POST" && !check_bearer(auth_token.as_deref(), auth_hdr.as_deref()) {
        let payload = r#"{"error":"No autorizado"}"#;
        let resp = format!(
            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        return sock.write_all(resp.as_bytes()).await;
    }

    let state = state_rx.borrow().clone();
    let (status, json_body) = route_api(method, path, &body, &state, &cmd_tx);
    let payload = json_body.to_string();
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    sock.write_all(resp.as_bytes()).await
}

async fn serve_sse(
    sock: &mut TcpStream,
    mut state_rx: watch::Receiver<RemotePlaybackState>,
) -> std::io::Result<()> {
    sock.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\nAccess-Control-Allow-Origin: *\r\n\r\n",
    )
    .await?;

    let initial = serde_json::to_string(&*state_rx.borrow()).unwrap_or_else(|_| "{}".into());
    sock.write_all(format!("data: {initial}\n\n").as_bytes())
        .await?;

    loop {
        tokio::select! {
            res = state_rx.changed() => {
                if res.is_err() {
                    break;
                }
                let data = serde_json::to_string(&*state_rx.borrow()).unwrap_or_else(|_| "{}".into());
                if sock.write_all(format!("data: {data}\n\n").as_bytes()).await.is_err() {
                    break;
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(15)) => {
                if sock.write_all(b": keep-alive\n\n").await.is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}

pub fn route_api(
    method: &str,
    path: &str,
    body: &[u8],
    state: &RemotePlaybackState,
    cmd_tx: &mpsc::UnboundedSender<RemoteCommand>,
) -> (&'static str, Value) {
    match (method, path) {
        ("GET", "/api/v1/song") => ("200 OK", serde_json::to_value(state).unwrap_or(Value::Null)),
        ("GET", "/api/v1/queue") => ("200 OK", json!({ "items": state.queue })),
        ("GET", "/api/v1/lyrics") => (
            "200 OK",
            json!({
                "synced": state.lyrics_synced,
                "plain": state.lyrics_plain
            }),
        ),
        ("POST", "/api/v1/toggle-play") => {
            let _ = cmd_tx.send(RemoteCommand::TogglePlay);
            ("200 OK", json!({ "ok": true }))
        }
        ("POST", "/api/v1/play") => {
            let _ = cmd_tx.send(RemoteCommand::Play);
            ("200 OK", json!({ "ok": true }))
        }
        ("POST", "/api/v1/pause") => {
            let _ = cmd_tx.send(RemoteCommand::Pause);
            ("200 OK", json!({ "ok": true }))
        }
        ("POST", "/api/v1/next") => {
            let _ = cmd_tx.send(RemoteCommand::Next);
            ("200 OK", json!({ "ok": true }))
        }
        ("POST", "/api/v1/previous") => {
            let _ = cmd_tx.send(RemoteCommand::Previous);
            ("200 OK", json!({ "ok": true }))
        }
        ("POST", "/api/v1/toggle-mute") => {
            let _ = cmd_tx.send(RemoteCommand::ToggleMute);
            ("200 OK", json!({ "ok": true }))
        }
        ("POST", "/api/v1/like") => {
            let _ = cmd_tx.send(RemoteCommand::Like);
            ("200 OK", json!({ "ok": true }))
        }
        ("POST", "/api/v1/dislike") => {
            let _ = cmd_tx.send(RemoteCommand::Dislike);
            ("200 OK", json!({ "ok": true }))
        }
        ("POST", "/api/v1/shuffle") => {
            let _ = cmd_tx.send(RemoteCommand::ToggleShuffle);
            ("200 OK", json!({ "ok": true }))
        }
        ("POST", "/api/v1/switch-repeat") | ("POST", "/api/v1/repeat") => {
            let _ = cmd_tx.send(RemoteCommand::CycleRepeat);
            ("200 OK", json!({ "ok": true }))
        }
        ("POST", "/api/v1/seek") => {
            let secs = json_f64(body, "seconds", 0.0).max(0.0);
            let _ = cmd_tx.send(RemoteCommand::Seek(secs));
            ("200 OK", json!({ "ok": true, "seconds": secs }))
        }
        ("POST", "/api/v1/go-back") => {
            let secs = json_f64(body, "seconds", 10.0).max(0.0);
            let _ = cmd_tx.send(RemoteCommand::GoBack(secs));
            ("200 OK", json!({ "ok": true, "seconds": secs }))
        }
        ("POST", "/api/v1/go-forward") => {
            let secs = json_f64(body, "seconds", 10.0).max(0.0);
            let _ = cmd_tx.send(RemoteCommand::GoForward(secs));
            ("200 OK", json!({ "ok": true, "seconds": secs }))
        }
        ("POST", "/api/v1/volume") => {
            let vol = json_f64(body, "volume", 85.0);
            let norm = (vol / 100.0).clamp(0.0, 1.0) as f32;
            let _ = cmd_tx.send(RemoteCommand::SetVolume(norm));
            ("200 OK", json!({ "ok": true, "volume": vol }))
        }
        ("POST", "/api/v1/play-index") => {
            let idx = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|v| v.get("index").and_then(Value::as_u64))
                .unwrap_or(0) as usize;
            let _ = cmd_tx.send(RemoteCommand::PlayIndex(idx));
            ("200 OK", json!({ "ok": true, "index": idx }))
        }
        ("POST", "/api/v1/rate") => {
            let rate = json_f64(body, "rate", 1.0).clamp(0.5, 2.0);
            let _ = cmd_tx.send(RemoteCommand::SetRate(rate));
            ("200 OK", json!({ "ok": true, "rate": rate }))
        }
        _ => ("404 Not Found", json!({ "error": "endpoint no encontrado" })),
    }
}

fn json_f64(body: &[u8], key: &str, default: f64) -> f64 {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.get(key).and_then(Value::as_f64))
        .unwrap_or(default)
}

async fn serve_cached_audio(
    sock: &mut TcpStream,
    video_id: &str,
    range_hdr: Option<&str>,
) -> std::io::Result<()> {
    if !stream::valid_video_id(video_id) {
        return sock
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await;
    }
    let path = stream::cache_dir().join(format!("{video_id}.audio"));
    let Ok(mut file) = tokio::fs::File::open(&path).await else {
        return sock
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
            .await;
    };
    let len = file.metadata().await?.len();
    let (start, end, is_partial) = parse_range(range_hdr, len);
    let chunk_len = end.saturating_sub(start) + 1;
    file.seek(std::io::SeekFrom::Start(start)).await?;

    let header = if is_partial {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{len}\r\nContent-Length: {chunk_len}\r\nConnection: close\r\n\r\n"
        )
    } else {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: audio/mp4\r\nAccept-Ranges: bytes\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
        )
    };
    sock.write_all(header.as_bytes()).await?;

    let mut remaining = chunk_len;
    let mut buf = [0u8; 16 * 1024];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = file.read(&mut buf[..to_read]).await?;
        if n == 0 {
            break;
        }
        sock.write_all(&buf[..n]).await?;
        remaining -= n as u64;
    }
    Ok(())
}

fn parse_range(hdr: Option<&str>, total: u64) -> (u64, u64, bool) {
    if total == 0 {
        return (0, 0, false);
    }
    let Some(h) = hdr.and_then(|s| s.strip_prefix("bytes=")) else {
        return (0, total - 1, false);
    };
    let Some((a, b)) = h.split_once('-') else {
        return (0, total - 1, false);
    };
    let start = a.trim().parse::<u64>().unwrap_or(0).min(total - 1);
    let end = b
        .trim()
        .parse::<u64>()
        .unwrap_or(total - 1)
        .min(total - 1)
        .max(start);
    (start, end, true)
}

pub const WEB_REMOTE_HTML: &str = r#"<!doctype html>
<html lang="es"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Eigen Remote</title>
<style>
body{margin:0;background:#09090b;color:#f4f4f5;font-family:system-ui,-apple-system,sans-serif;display:flex;justify-content:center;padding:18px}
.card{width:100%;max-width:420px;background:#18181b;border:1px solid #27272a;border-radius:18px;padding:20px;box-sizing:border-box}
img{width:100%;aspect-ratio:1;object-fit:cover;border-radius:12px;background:#27272a}
h1{font-size:20px;margin:14px 0 4px}p{margin:0;color:#a1a1aa;font-size:14px}
.row{display:flex;align-items:center;justify-content:center;gap:12px;margin:16px 0}
button{background:#27272a;color:#fff;border:0;border-radius:999px;padding:10px 14px;font-size:15px;cursor:pointer}
button.pri{background:#ff0033;padding:14px 20px;font-weight:700}
input[type=range]{width:100%;accent-color:#ff0033}
.q{max-height:220px;overflow:auto;margin-top:12px;border-top:1px solid #27272a;padding-top:8px}
.qi{padding:8px;border-radius:8px;cursor:pointer;font-size:13px}.qi:hover{background:#27272a}
.hdr{display:flex;justify-content:space-between;align-items:center;margin-bottom:10px;font-size:12px;color:#a1a1aa}
#tok{width:130px;background:#09090b;border:1px solid #3f3f46;color:#fff;border-radius:8px;padding:4px 8px}
</style></head><body><div class="card">
<div class="hdr"><span>EIGEN REMOTE</span><input id="tok" placeholder="Token opcional" type="password"></div>
<img id="cov" alt=""><h1 id="tit">Sin pista activa</h1><p id="art">—</p>
<div style="margin-top:12px"><input id="seek" type="range" min="0" max="100" value="0"></div>
<div class="row">
<button onclick="api('/api/v1/shuffle')">🔀</button>
<button onclick="api('/api/v1/previous')">⏮</button>
<button class="pri" id="pp" onclick="api('/api/v1/toggle-play')">▶</button>
<button onclick="api('/api/v1/next')">⏭</button>
<button onclick="api('/api/v1/repeat')">🔁</button>
</div>
<div class="row">
<button onclick="api('/api/v1/like')">♥</button>
<button onclick="api('/api/v1/dislike')">👎</button>
<button onclick="api('/api/v1/toggle-mute')">🔇</button>
<input id="vol" type="range" min="0" max="100" value="85" style="max-width:140px" onchange="api('/api/v1/volume',{volume:+this.value})">
</div>
<div class="q" id="queue"></div>
</div>
<script>
const tok=document.getElementById('tok');
tok.value=localStorage.getItem('eigen_tok')||'';
tok.onchange=()=>localStorage.setItem('eigen_tok',tok.value);
async function api(p,b){
  const h={'Content-Type':'application/json'};
  if(tok.value.trim()) h['Authorization']='Bearer '+tok.value.trim();
  await fetch(p,{method:'POST',headers:h,body:b?JSON.stringify(b):'{}'});
}
const seek=document.getElementById('seek');
let dur=1;
seek.onchange=()=>api('/api/v1/seek',{seconds:+seek.value});
function apply(s){
  document.getElementById('tit').textContent=s.title||'Sin pista activa';
  document.getElementById('art').textContent=s.artist||'—';
  const cov=document.getElementById('cov');
  if(s.imageSrc && cov.src!==s.imageSrc) cov.src=s.imageSrc;
  document.getElementById('pp').textContent=s.isPaused?'▶':'⏸';
  dur=Math.max(1,s.songDuration||1); seek.max=Math.round(dur); seek.value=Math.round(s.elapsedSeconds||0);
  document.getElementById('vol').value=s.volume??85;
  const q=document.getElementById('queue'); q.innerHTML='';
  (s.queue||[]).forEach((it,i)=>{
    const d=document.createElement('div'); d.className='qi';
    d.textContent=(it.videoId===s.videoId?'♪ ':'')+it.title+' — '+it.artist;
    d.onclick=()=>api('/api/v1/play-index',{index:i});
    q.appendChild(d);
  });
}
const es=new EventSource('/api/v1/events');
es.onmessage=e=>{try{apply(JSON.parse(e.data))}catch{}};
</script></body></html>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_remote_commands_and_song_state() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let state = RemotePlaybackState {
            title: "Test".into(),
            artist: "Artist".into(),
            video_id: "dQw4w9WgXcQ".into(),
            lyrics_plain: Some("Hola mundo".into()),
            ..Default::default()
        };
        let (st, val) = route_api("GET", "/api/v1/song", b"", &state, &tx);
        assert_eq!(st, "200 OK");
        assert_eq!(val["title"], "Test");

        let (st_l, lyr) = route_api("GET", "/api/v1/lyrics", b"", &state, &tx);
        assert_eq!(st_l, "200 OK");
        assert_eq!(lyr["plain"], "Hola mundo");

        for (path, body, expected) in [
            ("/api/v1/seek", br#"{"seconds":42.5}"#.as_slice(), RemoteCommand::Seek(42.5)),
            ("/api/v1/toggle-mute", b"{}", RemoteCommand::ToggleMute),
            ("/api/v1/like", b"{}", RemoteCommand::Like),
            ("/api/v1/dislike", b"{}", RemoteCommand::Dislike),
            ("/api/v1/shuffle", b"{}", RemoteCommand::ToggleShuffle),
            ("/api/v1/switch-repeat", b"{}", RemoteCommand::CycleRepeat),
            ("/api/v1/repeat", b"{}", RemoteCommand::CycleRepeat),
            ("/api/v1/go-back", br#"{"seconds":15}"#, RemoteCommand::GoBack(15.0)),
            ("/api/v1/go-forward", br#"{"seconds":12}"#, RemoteCommand::GoForward(12.0)),
            ("/api/v1/play-index", br#"{"index":3}"#, RemoteCommand::PlayIndex(3)),
            ("/api/v1/rate", br#"{"rate":1.5}"#, RemoteCommand::SetRate(1.5)),
        ] {
            let (s, _) = route_api("POST", path, body, &state, &tx);
            assert_eq!(s, "200 OK");
            assert_eq!(rx.try_recv().unwrap(), expected);
        }
    }

    #[test]
    fn computes_rfc6455_accept_key() {
        // Vector oficial RFC 6455 §1.3
        assert_eq!(
            ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn checks_bearer_auth_helper() {
        assert!(check_bearer(None, None));
        assert!(!check_bearer(Some("tok"), None));
        assert!(!check_bearer(Some("tok"), Some("Bearer wrong")));
        assert!(check_bearer(Some("tok"), Some("Bearer tok")));
    }

    #[test]
    fn web_remote_html_contains_sse_client() {
        assert!(WEB_REMOTE_HTML.contains("EventSource('/api/v1/events')"));
        assert!(WEB_REMOTE_HTML.contains("/api/v1/toggle-play"));
    }

    #[tokio::test]
    async fn tcp_integration_http_range_and_websocket() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let handle = start_remote_server(0, false, None, tx)
            .await
            .expect("start server");
        let port = handle.port;
        handle.update_state(RemotePlaybackState {
            title: "WS Song".into(),
            video_id: "dQw4w9WgXcQ".into(),
            ..Default::default()
        });

        // GET /api/v1/song
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(b"GET /api/v1/song HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).await.unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"));
        assert!(resp.contains("WS Song"));

        // POST /api/v1/seek
        let mut s2 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let body = r#"{"seconds":12}"#;
        let req = format!(
            "POST /api/v1/seek HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        s2.write_all(req.as_bytes()).await.unwrap();
        let mut resp2 = String::new();
        s2.read_to_string(&mut resp2).await.unwrap();
        assert!(resp2.starts_with("HTTP/1.1 200 OK"));
        assert_eq!(rx.recv().await.unwrap(), RemoteCommand::Seek(12.0));

        // GET /api/v1/ws handshake + initial state frame + client command
        let mut ws = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        ws.write_all(
            b"GET /api/v1/ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        )
        .await
        .unwrap();
        let mut ws_buf = vec![0u8; 512];
        let n = ws.read(&mut ws_buf).await.unwrap();
        let hdr_text = String::from_utf8_lossy(&ws_buf[..n]);
        assert!(hdr_text.contains("101 Switching Protocols"));
        assert!(hdr_text.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));

        // Enviar trama masked {"command":"next"}
        let payload = br#"{"command":"next"}"#;
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        let mut frame = vec![0x81u8, 0x80 | (payload.len() as u8)];
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        ws.write_all(&frame).await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), RemoteCommand::Next);

        handle.stop().await;
    }
}
