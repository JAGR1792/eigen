//! Cliente nativo Discord Rich Presence vía IPC local (Unix socket / Windows named pipe).

use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordActivity {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub video_id: String,
    pub cover_url: String,
    pub is_playing: bool,
    pub position_secs: u64,
    pub duration_secs: u64,
}

enum DiscordCommand {
    Update(Option<DiscordActivity>),
    Configure { enabled: bool, client_id: String },
    Shutdown,
}

pub struct DiscordRpcHandle {
    tx: Sender<DiscordCommand>,
}

impl DiscordRpcHandle {
    pub fn spawn(enabled: bool, client_id: String) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || run_worker(enabled, client_id, rx));
        Self { tx }
    }

    pub fn update(&self, activity: Option<DiscordActivity>) {
        let _ = self.tx.send(DiscordCommand::Update(activity));
    }

    pub fn configure(&self, enabled: bool, client_id: String) {
        let _ = self
            .tx
            .send(DiscordCommand::Configure { enabled, client_id });
    }
}

impl Drop for DiscordRpcHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(DiscordCommand::Shutdown);
    }
}

pub fn encode_ipc_frame(opcode: u32, payload: &str) -> Vec<u8> {
    let bytes = payload.as_bytes();
    let mut out = Vec::with_capacity(8 + bytes.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

pub fn decode_ipc_frame(buf: &[u8]) -> Option<(u32, String)> {
    if buf.len() < 8 {
        return None;
    }
    let op = u32::from_le_bytes(buf[0..4].try_into().ok()?);
    let len = u32::from_le_bytes(buf[4..8].try_into().ok()?) as usize;
    if buf.len() < 8 + len {
        return None;
    }
    let text = String::from_utf8(buf[8..8 + len].to_vec()).ok()?;
    Some((op, text))
}

pub fn build_set_activity_payload(
    pid: u32,
    nonce: &str,
    activity: Option<&DiscordActivity>,
) -> Value {
    let act_val = match activity {
        None => Value::Null,
        Some(a) => {
            let mut obj = json!({
                "type": 2,
                "details": truncate_str(&a.title, 128),
                "state": truncate_str(&a.artist, 128),
                "assets": {
                    "large_image": if a.cover_url.is_empty() { "ytm" } else { &a.cover_url },
                    "large_text": if a.album.is_empty() { "Eigen — YouTube Music" } else { &a.album },
                },
                "buttons": [
                    {
                        "label": "Escuchar en YouTube Music",
                        "url": format!("https://music.youtube.com/watch?v={}", a.video_id),
                    }
                ]
            });
            if a.is_playing && a.duration_secs > 0 {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let start = now.saturating_sub(a.position_secs);
                let end = start.saturating_add(a.duration_secs);
                obj["timestamps"] = json!({ "start": start, "end": end });
            }
            obj
        }
    };
    json!({
        "cmd": "SET_ACTIVITY",
        "args": {
            "pid": pid,
            "activity": act_val
        },
        "nonce": nonce
    })
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars.saturating_sub(1)).collect::<String>() + "…"
    }
}

fn run_worker(mut enabled: bool, mut client_id: String, rx: Receiver<DiscordCommand>) {
    let mut conn: Option<IpcConn> = None;
    let mut last_activity: Option<DiscordActivity> = None;
    let mut seq: u64 = 1;
    let pid = std::process::id();

    while let Ok(cmd) = rx.recv() {
        match cmd {
            DiscordCommand::Shutdown => {
                if let Some(mut c) = conn.take() {
                    let _ = send_frame(&mut c, OP_CLOSE, "{}");
                }
                break;
            }
            DiscordCommand::Configure {
                enabled: en,
                client_id: cid,
            } => {
                let id_changed = cid != client_id;
                enabled = en;
                client_id = cid;
                if !enabled || id_changed {
                    if let Some(mut c) = conn.take() {
                        let _ = send_frame(&mut c, OP_CLOSE, "{}");
                    }
                }
                if enabled {
                    try_push(
                        &mut conn,
                        &client_id,
                        pid,
                        &mut seq,
                        last_activity.as_ref(),
                    );
                }
            }
            DiscordCommand::Update(act) => {
                last_activity = act;
                if !enabled {
                    continue;
                }
                try_push(
                    &mut conn,
                    &client_id,
                    pid,
                    &mut seq,
                    last_activity.as_ref(),
                );
            }
        }
    }
}

fn try_push(
    conn: &mut Option<IpcConn>,
    client_id: &str,
    pid: u32,
    seq: &mut u64,
    activity: Option<&DiscordActivity>,
) {
    if client_id.trim().is_empty() {
        return;
    }
    if conn.is_none() {
        if let Some(mut fresh) = connect_ipc() {
            let hs = json!({ "v": 1, "client_id": client_id.trim() }).to_string();
            if send_frame(&mut fresh, OP_HANDSHAKE, &hs).is_ok() && drain_frame(&mut fresh).is_ok() {
                *conn = Some(fresh);
            }
        }
    }
    let Some(c) = conn.as_mut() else {
        return;
    };
    let nonce = format!("eigen-{seq}");
    *seq = seq.wrapping_add(1);
    let payload = build_set_activity_payload(pid, &nonce, activity).to_string();
    if send_frame(c, OP_FRAME, &payload).is_err() || drain_frame(c).is_err() {
        *conn = None;
    }
}

fn send_frame(conn: &mut IpcConn, opcode: u32, payload: &str) -> std::io::Result<()> {
    let frame = encode_ipc_frame(opcode, payload);
    conn.write_all(&frame)?;
    conn.flush()
}

fn drain_frame(conn: &mut IpcConn) -> std::io::Result<()> {
    let mut hdr = [0u8; 8];
    conn.read_exact(&mut hdr)?;
    let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
    if len > 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frame demasiado grande",
        ));
    }
    let mut body = vec![0u8; len];
    if !body.is_empty() {
        conn.read_exact(&mut body)?;
    }
    Ok(())
}

#[cfg(unix)]
type IpcConn = std::os::unix::net::UnixStream;

#[cfg(unix)]
fn connect_ipc() -> Option<IpcConn> {
    let mut dirs = Vec::new();
    for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Ok(v) = std::env::var(var) {
            if !v.is_empty() {
                dirs.push(v);
            }
        }
    }
    dirs.push("/tmp".into());
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        dirs.push(format!("{xdg}/app/com.discordapp.Discord"));
        dirs.push(format!("{xdg}/snap.discord"));
    }

    for dir in dirs {
        for i in 0..10 {
            let path = format!("{dir}/discord-ipc-{i}");
            if let Ok(stream) = std::os::unix::net::UnixStream::connect(&path) {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                return Some(stream);
            }
        }
    }
    None
}

#[cfg(windows)]
type IpcConn = std::fs::File;

#[cfg(windows)]
fn connect_ipc() -> Option<IpcConn> {
    use std::fs::OpenOptions;
    for i in 0..10 {
        let path = format!(r"\\.\pipe\discord-ipc-{i}");
        if let Ok(file) = OpenOptions::new().read(true).write(true).open(path) {
            return Some(file);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_ipc_frame() {
        let payload = r#"{"cmd":"PING"}"#;
        let encoded = encode_ipc_frame(OP_FRAME, payload);
        let (op, decoded) = decode_ipc_frame(&encoded).expect("decode");
        assert_eq!(op, OP_FRAME);
        assert_eq!(decoded, payload);
    }

    #[test]
    fn builds_listening_activity_json() {
        let act = DiscordActivity {
            title: "Around the World".into(),
            artist: "Daft Punk".into(),
            album: "Homework".into(),
            video_id: "K0HSD_i2DvA".into(),
            cover_url: "https://example.com/cover.jpg".into(),
            is_playing: true,
            position_secs: 30,
            duration_secs: 240,
        };
        let v = build_set_activity_payload(1234, "n1", Some(&act));
        assert_eq!(v["cmd"], "SET_ACTIVITY");
        assert_eq!(v["args"]["pid"], 1234);
        assert_eq!(v["args"]["activity"]["type"], 2);
        assert_eq!(v["args"]["activity"]["details"], "Around the World");
        assert_eq!(v["args"]["activity"]["state"], "Daft Punk");
        assert!(v["args"]["activity"]["timestamps"]["start"].is_u64());
        assert!(v["args"]["activity"]["timestamps"]["end"].is_u64());
    }
}
