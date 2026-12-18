//! Descubrimiento mDNS (`_googlecast._tcp.local.`) y cliente CastV2 (TLS + Protobuf)
//! para enviar y controlar reproducción en dispositivos Chromecast.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio_rustls::TlsConnector;

const MDNS_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
const CAST_APP_DEFAULT_MEDIA_RECEIVER: &str = "CC1AD845";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastDevice {
    pub id: String,
    pub name: String,
    pub host: IpAddr,
    pub port: u16,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastMessage {
    pub protocol_version: u32,
    pub source_id: String,
    pub destination_id: String,
    pub namespace: String,
    pub payload_type: u32,
    pub payload_utf8: String,
}

impl CastMessage {
    pub fn utf8(source: &str, dest: &str, namespace: &str, payload: &str) -> Self {
        Self {
            protocol_version: 0,
            source_id: source.to_string(),
            destination_id: dest.to_string(),
            namespace: namespace.to_string(),
            payload_type: 0,
            payload_utf8: payload.to_string(),
        }
    }

    /// Codifica `CastMessage` en formato Protobuf `extensions.api.cast_channel.CastMessage`.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.payload_utf8.len() + 96);
        write_varint_field(&mut out, 1, self.protocol_version as u64);
        write_bytes_field(&mut out, 2, self.source_id.as_bytes());
        write_bytes_field(&mut out, 3, self.destination_id.as_bytes());
        write_bytes_field(&mut out, 4, self.namespace.as_bytes());
        write_varint_field(&mut out, 5, self.payload_type as u64);
        write_bytes_field(&mut out, 6, self.payload_utf8.as_bytes());
        out
    }

    /// Decodifica `CastMessage` desde Protobuf.
    pub fn decode(buf: &[u8]) -> Result<Self, String> {
        let mut i = 0usize;
        let mut msg = Self {
            protocol_version: 0,
            source_id: String::new(),
            destination_id: String::new(),
            namespace: String::new(),
            payload_type: 0,
            payload_utf8: String::new(),
        };
        while i < buf.len() {
            let tag = read_varint(buf, &mut i)?;
            let field = tag >> 3;
            let wire = tag & 0x07;
            match (field, wire) {
                (1, 0) => msg.protocol_version = read_varint(buf, &mut i)? as u32,
                (2, 2) => msg.source_id = read_string(buf, &mut i)?,
                (3, 2) => msg.destination_id = read_string(buf, &mut i)?,
                (4, 2) => msg.namespace = read_string(buf, &mut i)?,
                (5, 0) => msg.payload_type = read_varint(buf, &mut i)? as u32,
                (6, 2) => msg.payload_utf8 = read_string(buf, &mut i)?,
                (_, 0) => {
                    let _ = read_varint(buf, &mut i)?;
                }
                (_, 2) => {
                    let len = read_varint(buf, &mut i)? as usize;
                    i = i.checked_add(len).filter(|&end| end <= buf.len()).ok_or("eof")?;
                }
                _ => return Err(format!("wire type no soportado: {wire}")),
            }
        }
        Ok(msg)
    }
}

fn write_varint_field(out: &mut Vec<u8>, field: u32, val: u64) {
    write_varint(out, (field as u64) << 3);
    write_varint(out, val);
}

fn write_bytes_field(out: &mut Vec<u8>, field: u32, data: &[u8]) {
    write_varint(out, ((field as u64) << 3) | 2);
    write_varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            break;
        } else {
            out.push(b | 0x80);
        }
    }
}

fn read_varint(buf: &[u8], i: &mut usize) -> Result<u64, String> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *i < buf.len() {
        let b = buf[*i];
        *i += 1;
        val |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(val);
        }
        shift += 7;
        if shift >= 64 {
            return Err("varint overflow".into());
        }
    }
    Err("varint truncado".into())
}

fn read_string(buf: &[u8], i: &mut usize) -> Result<String, String> {
    let len = read_varint(buf, i)? as usize;
    let end = i.checked_add(len).filter(|&e| e <= buf.len()).ok_or("string truncado")?;
    let s = String::from_utf8_lossy(&buf[*i..end]).into_owned();
    *i = end;
    Ok(s)
}

/// Descubre dispositivos Chromecast en la red local mediante mDNS (`_googlecast._tcp.local.`).
pub async fn discover_devices(timeout: Duration) -> Result<Vec<CastDevice>, String> {
    let sock = UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|e| format!("mDNS bind: {e}"))?;
    let _ = sock.set_multicast_loop_v4(true);

    let query = build_mdns_ptr_query("_googlecast._tcp.local");
    let _ = sock.send_to(&query, MDNS_ADDR).await;

    let mut raw_packets = Vec::new();
    let deadline = tokio::time::Instant::now() + timeout;
    let mut buf = [0u8; 4096];

    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            break;
        }
        match tokio::time::timeout(rem, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, _addr))) => raw_packets.push(buf[..n].to_vec()),
            _ => break,
        }
    }

    Ok(parse_mdns_cast_responses(&raw_packets))
}

pub fn build_mdns_ptr_query(service: &str) -> Vec<u8> {
    let mut pkt = vec![
        0x00, 0x00, // ID
        0x00, 0x00, // Flags
        0x00, 0x01, // QDCOUNT = 1
        0x00, 0x00, // ANCOUNT
        0x00, 0x00, // NSCOUNT
        0x00, 0x00, // ARCOUNT
    ];
    for label in service.trim_end_matches('.').split('.') {
        pkt.push(label.len() as u8);
        pkt.extend_from_slice(label.as_bytes());
    }
    pkt.push(0);
    pkt.extend_from_slice(&[0x00, 0x0c]); // QTYPE = PTR (12)
    pkt.extend_from_slice(&[0x00, 0x01]); // QCLASS = IN (1)
    pkt
}

pub fn parse_mdns_cast_responses(packets: &[Vec<u8>]) -> Vec<CastDevice> {
    let mut srv_map: HashMap<String, (String, u16)> = HashMap::new();
    let mut txt_map: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut a_map: HashMap<String, IpAddr> = HashMap::new();
    let mut instances: Vec<String> = Vec::new();

    for pkt in packets {
        if pkt.len() < 12 {
            continue;
        }
        let qd = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
        let an = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
        let ns = u16::from_be_bytes([pkt[8], pkt[9]]) as usize;
        let ar = u16::from_be_bytes([pkt[10], pkt[11]]) as usize;

        let mut off = 12usize;
        for _ in 0..qd {
            if skip_dns_name(pkt, &mut off).is_none() || off + 4 > pkt.len() {
                off = pkt.len();
                break;
            }
            off += 4;
        }
        for _ in 0..(an + ns + ar) {
            let Some(name) = read_dns_name(pkt, &mut off) else {
                break;
            };
            if off + 10 > pkt.len() {
                break;
            }
            let rtype = u16::from_be_bytes([pkt[off], pkt[off + 1]]);
            let rdlen = u16::from_be_bytes([pkt[off + 8], pkt[off + 9]]) as usize;
            off += 10;
            if off + rdlen > pkt.len() {
                break;
            }
            let rdata = &pkt[off..off + rdlen];
            match rtype {
                12 if name.contains("_googlecast._tcp") => {
                    let mut p = off;
                    if let Some(inst) = read_dns_name(pkt, &mut p) {
                        if !instances.contains(&inst) {
                            instances.push(inst);
                        }
                    }
                }
                33 if rdlen >= 6 => {
                    let port = u16::from_be_bytes([rdata[4], rdata[5]]);
                    let mut p = off + 6;
                    if let Some(target) = read_dns_name(pkt, &mut p) {
                        srv_map.insert(name.clone(), (target, port));
                    }
                }
                16 => {
                    let mut p = 0usize;
                    let mut kv = HashMap::new();
                    while p < rdata.len() {
                        let l = rdata[p] as usize;
                        p += 1;
                        if p + l > rdata.len() {
                            break;
                        }
                        if let Ok(entry) = std::str::from_utf8(&rdata[p..p + l]) {
                            if let Some((k, v)) = entry.split_once('=') {
                                kv.insert(k.to_string(), v.to_string());
                            }
                        }
                        p += l;
                    }
                    txt_map.insert(name.clone(), kv);
                }
                1 if rdlen == 4 => {
                    a_map.insert(
                        name.clone(),
                        IpAddr::V4(Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3])),
                    );
                }
                _ => {}
            }
            off += rdlen;
        }
    }

    let mut out = Vec::new();
    for inst in instances {
        let Some((target, port)) = srv_map.get(&inst) else {
            continue;
        };
        let Some(&host) = a_map.get(target) else {
            continue;
        };
        let txt = txt_map.get(&inst);
        let name = txt
            .and_then(|m| m.get("fn"))
            .cloned()
            .unwrap_or_else(|| inst.split('.').next().unwrap_or("Chromecast").to_string());
        let id = txt.and_then(|m| m.get("id")).cloned().unwrap_or_else(|| inst.clone());
        let model = txt
            .and_then(|m| m.get("md"))
            .cloned()
            .unwrap_or_else(|| "Chromecast".into());
        out.push(CastDevice {
            id,
            name,
            host,
            port: *port,
            model,
        });
    }
    out
}

fn skip_dns_name(pkt: &[u8], off: &mut usize) -> Option<()> {
    read_dns_name(pkt, off).map(|_| ())
}

fn read_dns_name(pkt: &[u8], off: &mut usize) -> Option<String> {
    let mut parts = Vec::new();
    let mut pos = *off;
    let mut jumped = false;
    let mut jumps = 0;

    loop {
        if pos >= pkt.len() || jumps > 16 {
            return None;
        }
        let len = pkt[pos];
        if len == 0 {
            if !jumped {
                *off = pos + 1;
            }
            break;
        }
        if (len & 0xc0) == 0xc0 {
            if pos + 1 >= pkt.len() {
                return None;
            }
            let ptr = (((len & 0x3f) as usize) << 8) | (pkt[pos + 1] as usize);
            if !jumped {
                *off = pos + 2;
            }
            pos = ptr;
            jumped = true;
            jumps += 1;
            continue;
        }
        let l = len as usize;
        pos += 1;
        if pos + l > pkt.len() {
            return None;
        }
        parts.push(String::from_utf8_lossy(&pkt[pos..pos + l]).into_owned());
        pos += l;
    }
    Some(parts.join("."))
}

#[derive(Debug)]
struct AcceptAnyCastCert;

impl ServerCertVerifier for AcceptAnyCastCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::ED25519,
        ]
    }
}

/// Sesión activa con un dispositivo Chromecast por TLS/CastV2.
pub struct CastSession {
    stream: tokio_rustls::client::TlsStream<TcpStream>,
    transport_id: Option<String>,
    media_session_id: Option<i64>,
    req_id: i64,
}

impl CastSession {
    pub async fn connect(device: &CastDevice) -> Result<Self, String> {
        #[allow(deprecated)]
        let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("Cast TLS versions: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyCastCert))
        .with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(cfg));
        let tcp = TcpStream::connect((device.host, device.port))
            .await
            .map_err(|e| format!("Cast TCP: {e}"))?;
        let domain = ServerName::try_from("chromecast.local".to_string())
            .map_err(|e| format!("ServerName: {e}"))?;
        let stream = connector
            .connect(domain, tcp)
            .await
            .map_err(|e| format!("Cast TLS: {e}"))?;

        let mut sess = Self {
            stream,
            transport_id: None,
            media_session_id: None,
            req_id: 1,
        };
        sess.send_msg(&CastMessage::utf8(
            "sender-0",
            "receiver-0",
            "urn:x-cast:com.google.cast.tp.connection",
            r#"{"type":"CONNECT"}"#,
        ))
        .await?;
        Ok(sess)
    }

    async fn send_msg(&mut self, msg: &CastMessage) -> Result<(), String> {
        let body = msg.encode();
        let len = (body.len() as u32).to_be_bytes();
        self.stream
            .write_all(&len)
            .await
            .map_err(|e| format!("Cast write: {e}"))?;
        self.stream
            .write_all(&body)
            .await
            .map_err(|e| format!("Cast write: {e}"))?;
        self.stream.flush().await.map_err(|e| format!("Cast flush: {e}"))
    }

    async fn read_msg(&mut self) -> Result<CastMessage, String> {
        let mut len_buf = [0u8; 4];
        self.stream
            .read_exact(&mut len_buf)
            .await
            .map_err(|e| format!("Cast read len: {e}"))?;
        let len = u32::from_be_bytes(len_buf) as usize;
        if len > 1024 * 1024 {
            return Err("Cast frame demasiado grande".into());
        }
        let mut body = vec![0u8; len];
        self.stream
            .read_exact(&mut body)
            .await
            .map_err(|e| format!("Cast read body: {e}"))?;
        CastMessage::decode(&body)
    }

    fn next_req(&mut self) -> i64 {
        self.req_id += 1;
        self.req_id
    }

    /// Lanza el receptor multimedia por defecto (`CC1AD845`) y carga la URL de audio.
    pub async fn load_media(
        &mut self,
        media_url: &str,
        content_type: &str,
        title: &str,
        artist: &str,
        thumb_url: Option<&str>,
    ) -> Result<(), String> {
        let req_id = self.next_req();
        let launch = json!({
            "type": "LAUNCH",
            "appId": CAST_APP_DEFAULT_MEDIA_RECEIVER,
            "requestId": req_id
        });
        self.send_msg(&CastMessage::utf8(
            "sender-0",
            "receiver-0",
            "urn:x-cast:com.google.cast.receiver",
            &launch.to_string(),
        ))
        .await?;

        let transport_id = loop {
            let msg = tokio::time::timeout(Duration::from_secs(8), self.read_msg())
                .await
                .map_err(|_| "Timeout esperando LAUNCH de Chromecast".to_string())??;
            if msg.namespace == "urn:x-cast:com.google.cast.tp.heartbeat" {
                let _ = self
                    .send_msg(&CastMessage::utf8(
                        "sender-0",
                        "receiver-0",
                        "urn:x-cast:com.google.cast.tp.heartbeat",
                        r#"{"type":"PONG"}"#,
                    ))
                    .await;
                continue;
            }
            if msg.namespace == "urn:x-cast:com.google.cast.receiver" {
                if let Ok(v) = serde_json::from_str::<Value>(&msg.payload_utf8) {
                    if let Some(tid) = v
                        .pointer("/status/applications/0/transportId")
                        .and_then(Value::as_str)
                    {
                        break tid.to_string();
                    }
                }
            }
        };

        self.send_msg(&CastMessage::utf8(
            "sender-0",
            &transport_id,
            "urn:x-cast:com.google.cast.tp.connection",
            r#"{"type":"CONNECT"}"#,
        ))
        .await?;
        self.transport_id = Some(transport_id.clone());

        let req_id = self.next_req();
        let mut metadata = json!({
            "metadataType": 3,
            "title": title,
            "artist": artist
        });
        if let Some(t) = thumb_url {
            metadata["images"] = json!([{ "url": t }]);
        }
        let load = json!({
            "type": "LOAD",
            "requestId": req_id,
            "autoplay": true,
            "currentTime": 0,
            "media": {
                "contentId": media_url,
                "streamType": "BUFFERED",
                "contentType": content_type,
                "metadata": metadata
            }
        });
        self.send_msg(&CastMessage::utf8(
            "sender-0",
            &transport_id,
            "urn:x-cast:com.google.cast.media",
            &load.to_string(),
        ))
        .await?;

        if let Ok(Ok(msg)) = tokio::time::timeout(Duration::from_secs(5), self.read_msg()).await {
            if let Ok(v) = serde_json::from_str::<Value>(&msg.payload_utf8) {
                if let Some(msid) = v
                    .pointer("/status/0/mediaSessionId")
                    .and_then(Value::as_i64)
                {
                    self.media_session_id = Some(msid);
                }
            }
        }
        Ok(())
    }

    pub async fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        let Some(ref tid) = self.transport_id.clone() else {
            return Ok(());
        };
        let msid = self.media_session_id.unwrap_or(1);
        let req_id = self.next_req();
        let cmd = build_play_pause_payload(req_id, msid, paused);
        self.send_msg(&CastMessage::utf8(
            "sender-0",
            tid,
            "urn:x-cast:com.google.cast.media",
            &cmd.to_string(),
        ))
        .await
    }

    pub async fn seek(&mut self, seconds: f64) -> Result<(), String> {
        let Some(ref tid) = self.transport_id.clone() else {
            return Ok(());
        };
        let msid = self.media_session_id.unwrap_or(1);
        let req_id = self.next_req();
        let cmd = build_seek_payload(req_id, msid, seconds);
        self.send_msg(&CastMessage::utf8(
            "sender-0",
            tid,
            "urn:x-cast:com.google.cast.media",
            &cmd.to_string(),
        ))
        .await
    }

    pub async fn set_volume(&mut self, level: f32, muted: bool) -> Result<(), String> {
        let req_id = self.next_req();
        let cmd = build_set_volume_payload(req_id, level, muted);
        self.send_msg(&CastMessage::utf8(
            "sender-0",
            "receiver-0",
            "urn:x-cast:com.google.cast.receiver",
            &cmd.to_string(),
        ))
        .await
    }

    pub async fn send_heartbeat_ping(&mut self) -> Result<(), String> {
        self.send_msg(&CastMessage::utf8(
            "sender-0",
            "receiver-0",
            "urn:x-cast:com.google.cast.tp.heartbeat",
            r#"{"type":"PING"}"#,
        ))
        .await
    }

    pub async fn stop(&mut self) -> Result<(), String> {
        let req_id = self.next_req();
        let cmd = json!({ "type": "STOP", "requestId": req_id });
        self.send_msg(&CastMessage::utf8(
            "sender-0",
            "receiver-0",
            "urn:x-cast:com.google.cast.receiver",
            &cmd.to_string(),
        ))
        .await
    }
}

pub fn build_play_pause_payload(req_id: i64, media_session_id: i64, paused: bool) -> Value {
    json!({
        "type": if paused { "PAUSE" } else { "PLAY" },
        "mediaSessionId": media_session_id,
        "requestId": req_id
    })
}

pub fn build_seek_payload(req_id: i64, media_session_id: i64, seconds: f64) -> Value {
    json!({
        "type": "SEEK",
        "mediaSessionId": media_session_id,
        "currentTime": seconds.max(0.0),
        "requestId": req_id
    })
}

pub fn build_set_volume_payload(req_id: i64, level: f32, muted: bool) -> Value {
    json!({
        "type": "SET_VOLUME",
        "volume": {
            "level": level.clamp(0.0, 1.0),
            "muted": muted
        },
        "requestId": req_id
    })
}

/// Envía `PING` periódicos cada 5 s para evitar que Chromecast cierre la sesión TLS.
pub fn spawn_cast_heartbeat(
    session: Arc<tokio::sync::Mutex<CastSession>>,
) -> tokio::sync::oneshot::Sender<()> {
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                _ = interval.tick() => {
                    let mut guard = session.lock().await;
                    if guard.send_heartbeat_ping().await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    stop_tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_cast_message_protobuf() {
        let msg = CastMessage::utf8(
            "sender-0",
            "receiver-0",
            "urn:x-cast:com.google.cast.tp.connection",
            r#"{"type":"CONNECT"}"#,
        );
        let encoded = msg.encode();
        let decoded = CastMessage::decode(&encoded).expect("decode");
        assert_eq!(decoded, msg);
    }

    #[test]
    fn builds_valid_mdns_ptr_query() {
        let q = build_mdns_ptr_query("_googlecast._tcp.local");
        assert!(q.len() > 20);
        assert_eq!(&q[4..6], &[0x00, 0x01]);
        assert_eq!(&q[q.len() - 4..], &[0x00, 0x0c, 0x00, 0x01]);
    }

    #[test]
    fn builds_cast_control_payloads() {
        let vol = build_set_volume_payload(7, 1.4, true);
        assert_eq!(vol["type"], "SET_VOLUME");
        assert_eq!(vol["volume"]["level"], 1.0);
        assert_eq!(vol["volume"]["muted"], true);

        let pp = build_play_pause_payload(8, 3, true);
        assert_eq!(pp["type"], "PAUSE");
        assert_eq!(pp["mediaSessionId"], 3);

        let sk = build_seek_payload(9, 3, -5.0);
        assert_eq!(sk["type"], "SEEK");
        assert_eq!(sk["currentTime"], 0.0);
    }
}
