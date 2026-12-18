//! Plugin nativo Scrobbler para ListenBrainz y Last.fm con almacenamiento seguro en keyring
//! y MD5 puro RFC 1321 (cero dependencias externas adicionales).

use std::time::Duration;

use keyring::Entry;
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::{Zeroize, ZeroizeOnDrop};

const KEYRING_SERVICE: &str = "dev.eigen.pear_port";
const KEYRING_SCROBBLER_ACCOUNT: &str = "scrobbler_secrets";

#[derive(Debug, Clone, Default, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct ScrobbleSecrets {
    pub listenbrainz_token: String,
    pub lastfm_api_secret: String,
    pub lastfm_session_key: String,
}

pub fn load_secrets() -> ScrobbleSecrets {
    let Ok(entry) = Entry::new(KEYRING_SERVICE, KEYRING_SCROBBLER_ACCOUNT) else {
        return ScrobbleSecrets::default();
    };
    let Ok(raw) = entry.get_password() else {
        return ScrobbleSecrets::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_secrets(secrets: &ScrobbleSecrets) -> Result<(), String> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_SCROBBLER_ACCOUNT).map_err(|e| e.to_string())?;
    let json = serde_json::to_string(secrets).map_err(|e| e.to_string())?;
    entry.set_password(&json).map_err(|e| e.to_string())
}

pub fn should_scrobble(elapsed_secs: f64, duration_secs: f64, percent: u8) -> bool {
    if duration_secs < 30.0 {
        return false;
    }
    let ratio = percent.clamp(25, 95) as f64 / 100.0;
    let threshold = (duration_secs * ratio).min(240.0);
    elapsed_secs >= threshold
}

pub fn build_lastfm_sig(params: &[(&str, &str)], api_secret: &str) -> String {
    let mut sorted: Vec<(&str, &str)> = params.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut buf = String::new();
    for (k, v) in sorted {
        buf.push_str(k);
        buf.push_str(v);
    }
    buf.push_str(api_secret);
    md5_hex(buf.as_bytes())
}

pub async fn listenbrainz_playing_now(
    token: &str,
    artist: &str,
    title: &str,
    album: &str,
    duration_secs: u64,
) -> Result<(), String> {
    let body = json!({
        "listen_type": "playing_now",
        "payload": [{
            "track_metadata": {
                "artist_name": artist,
                "track_name": title,
                "release_name": album,
                "additional_info": {
                    "duration": duration_secs,
                    "media_player": "Eigen"
                }
            }
        }]
    });
    send_listenbrainz(token, &body).await
}

pub async fn listenbrainz_scrobble(
    token: &str,
    artist: &str,
    title: &str,
    album: &str,
    duration_secs: u64,
    listened_at_epoch: u64,
) -> Result<(), String> {
    let body = json!({
        "listen_type": "single",
        "payload": [{
            "listened_at": listened_at_epoch,
            "track_metadata": {
                "artist_name": artist,
                "track_name": title,
                "release_name": album,
                "additional_info": {
                    "duration": duration_secs,
                    "media_player": "Eigen"
                }
            }
        }]
    });
    send_listenbrainz(token, &body).await
}

async fn send_listenbrainz(token: &str, body: &serde_json::Value) -> Result<(), String> {
    if token.trim().is_empty() {
        return Err("Falta token de ListenBrainz".into());
    }
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = http
        .post("https://api.listenbrainz.org/1/submit-listens")
        .header("Authorization", format!("Token {}", token.trim()))
        .json(body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("ListenBrainz HTTP {}", resp.status()));
    }
    Ok(())
}

pub async fn lastfm_update_now_playing(
    api_key: &str,
    secret: &str,
    session_key: &str,
    artist: &str,
    title: &str,
    album: &str,
    duration_secs: u64,
) -> Result<(), String> {
    let dur_s = duration_secs.to_string();
    let mut params = vec![
        ("method", "track.updateNowPlaying"),
        ("api_key", api_key.trim()),
        ("sk", session_key.trim()),
        ("artist", artist),
        ("track", title),
    ];
    if !album.is_empty() {
        params.push(("album", album));
    }
    if duration_secs > 0 {
        params.push(("duration", &dur_s));
    }
    send_lastfm(params, secret.trim()).await
}

pub async fn lastfm_scrobble(
    api_key: &str,
    secret: &str,
    session_key: &str,
    artist: &str,
    title: &str,
    album: &str,
    timestamp_epoch: u64,
) -> Result<(), String> {
    let ts_s = timestamp_epoch.to_string();
    let mut params = vec![
        ("method", "track.scrobble"),
        ("api_key", api_key.trim()),
        ("sk", session_key.trim()),
        ("artist", artist),
        ("track", title),
        ("timestamp", &ts_s),
    ];
    if !album.is_empty() {
        params.push(("album", album));
    }
    send_lastfm(params, secret.trim()).await
}

async fn send_lastfm(mut params: Vec<(&str, &str)>, secret: &str) -> Result<(), String> {
    if secret.is_empty() {
        return Err("Falta API secret de Last.fm".into());
    }
    let sig = build_lastfm_sig(&params, secret);
    params.push(("api_sig", &sig));
    params.push(("format", "json"));
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = http
        .post("https://ws.audioscrobbler.com/2.0/")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Last.fm HTTP {}", resp.status()));
    }
    Ok(())
}

/// Implementación pura de MD5 (RFC 1321) para firma `api_sig` de Last.fm.
pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];

    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            let b = &chunk[i * 4..i * 4 + 4];
            *w = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());

    let mut hex = String::with_capacity(32);
    for byte in out {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn computes_lastfm_signature_sorted() {
        let sig = build_lastfm_sig(&[("b", "2"), ("a", "1")], "sec");
        assert_eq!(sig, md5_hex(b"a1b2sec"));
    }

    #[test]
    fn checks_scrobble_threshold() {
        assert!(!should_scrobble(25.0, 25.0, 50));
        assert!(!should_scrobble(90.0, 200.0, 50));
        assert!(should_scrobble(100.0, 200.0, 50));
        assert!(should_scrobble(240.0, 900.0, 50));
    }
}
