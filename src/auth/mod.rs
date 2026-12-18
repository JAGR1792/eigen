//! Autenticación nativa OAuth 2.0 con Google (navegador del sistema + callback loopback),
//! PKCE S256, validación de `state` anti-CSRF, renovación automática y llavero del SO.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use keyring::Entry;
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::AuthError;

const GOOGLE_AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_ENDPOINT: &str = "https://openidconnect.googleapis.com/v1/userinfo";
const GOOGLE_REVOKE_ENDPOINT: &str = "https://oauth2.googleapis.com/revoke";
const DEFAULT_SCOPES: &str = "openid email profile https://www.googleapis.com/auth/youtube";

const KEYRING_SERVICE: &str = "dev.eigen.pear_port";
const KEYRING_ACCOUNT: &str = "google_oauth_session";
const KEYRING_BROWSER_ACCOUNT: &str = "ytm_browser_session";

/// Configuración del cliente OAuth (Aplicación de escritorio en Google Cloud Console).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct OAuthConfig {
    #[zeroize(skip)]
    pub client_id: String,
    pub client_secret: Option<String>,
    #[zeroize(skip)]
    pub scopes: String,
}

impl OAuthConfig {
    pub fn from_env() -> Result<Self, AuthError> {
        Self::from_env_or_client_id("")
    }

    pub fn from_env_or_client_id(override_id: &str) -> Result<Self, AuthError> {
        let client_id = std::env::var("GOOGLE_OAUTH_CLIENT_ID")
            .ok()
            .or_else(|| option_env!("GOOGLE_OAUTH_CLIENT_ID").map(str::to_string))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let t = override_id.trim();
                (!t.is_empty()).then(|| t.to_string())
            })
            .ok_or(AuthError::MissingClientId)?;

        let client_secret = std::env::var("GOOGLE_OAUTH_CLIENT_SECRET")
            .ok()
            .or_else(|| option_env!("GOOGLE_OAUTH_CLIENT_SECRET").map(str::to_string))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        Ok(Self {
            client_id,
            client_secret,
            scopes: DEFAULT_SCOPES.to_string(),
        })
    }
}

/// Sesión de YouTube Music extraída del navegador del usuario (`SAPISIDHASH`).
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct BrowserSession {
    pub cookie_header: String,
    pub sapisid: String,
    #[zeroize(skip)]
    pub account_name: Option<String>,
}

/// Calcula el header `Authorization: SAPISIDHASH <ts>_<sha1>` exigido por InnerTube.
pub fn sapisid_hash(sapisid: &str) -> String {
    sapisid_hash_for_origin(sapisid, "https://music.youtube.com")
}

/// Calcula `SAPISIDHASH` para un `origin` específico (`https://music.youtube.com` o `https://www.youtube.com`).
pub fn sapisid_hash_for_origin(sapisid: &str, origin: &str) -> String {
    use sha1::Digest as _;
    let ts = now_epoch_secs();
    let mut hasher = sha1::Sha1::new();
    hasher.update(format!("{ts} {sapisid} {origin}").as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    format!("SAPISIDHASH {ts}_{hex}")
}

pub fn open_ytmusic_in_browser() -> Result<(), AuthError> {
    open::that("https://music.youtube.com").map_err(|_| AuthError::BrowserLaunchFailed)
}

type CookieLoader = fn(Option<Vec<String>>) -> Option<Vec<rookie::enums::Cookie>>;

/// Escanea navegadores instalados en busca de una sesión activa de YouTube Music.
pub fn scan_ytm_browser_session() -> Option<BrowserSession> {
    let domains = vec!["music.youtube.com".to_string(), "youtube.com".to_string()];
    let loaders: [CookieLoader; 7] = [
        |d| rookie::firefox(d).ok(),
        |d| rookie::chromium(d).ok(),
        |d| rookie::chrome(d).ok(),
        |d| rookie::brave(d).ok(),
        |d| rookie::edge(d).ok(),
        |d| rookie::vivaldi(d).ok(),
        |d| rookie::opera(d).ok(),
    ];

    for loader in loaders {
        let Some(cookies) = loader(Some(domains.clone())) else {
            continue;
        };
        if let Some(session) = browser_session_from_cookies(&cookies) {
            return Some(session);
        }
    }
    None
}

fn browser_session_from_cookies(cookies: &[rookie::enums::Cookie]) -> Option<BrowserSession> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut sapisid: Option<String> = None;

    for c in cookies {
        if c.name.is_empty() || c.value.is_empty() {
            continue;
        }
        if c.name == "SAPISID" || c.name == "__Secure-3PAPISID" {
            sapisid = Some(c.value.clone());
        }
        if !pairs.iter().any(|(k, _)| k == &c.name) {
            pairs.push((c.name.clone(), c.value.clone()));
        }
    }

    let sapisid = sapisid?;
    let cookie_header = pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");

    Some(BrowserSession {
        cookie_header,
        sapisid,
        account_name: None,
    })
}

pub fn save_browser_session(session: &BrowserSession) -> Result<(), AuthError> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_BROWSER_ACCOUNT)
        .map_err(|e| AuthError::Storage(e.to_string()))?;
    let json = serde_json::to_string(session).map_err(|e| AuthError::Storage(e.to_string()))?;
    entry
        .set_password(&json)
        .map_err(|e| AuthError::Storage(e.to_string()))
}

pub fn load_browser_session() -> Result<Option<BrowserSession>, AuthError> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_BROWSER_ACCOUNT)
        .map_err(|e| AuthError::Storage(e.to_string()))?;
    match entry.get_password() {
        Ok(raw) => {
            let parsed =
                serde_json::from_str(&raw).map_err(|e| AuthError::Storage(e.to_string()))?;
            Ok(Some(parsed))
        }
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(AuthError::Storage(e.to_string())),
    }
}

pub fn delete_browser_session() -> Result<(), AuthError> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_BROWSER_ACCOUNT)
        .map_err(|e| AuthError::Storage(e.to_string()))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(AuthError::Storage(e.to_string())),
    }
}

/// Par PKCE (RFC 7636) y parámetro `state` anti-CSRF.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct PkceAndState {
    pub code_verifier: String,
    #[zeroize(skip)]
    pub code_challenge: String,
    pub state: String,
}

impl PkceAndState {
    pub fn generate() -> Self {
        let mut verifier_bytes = [0u8; 64];
        OsRng.fill_bytes(&mut verifier_bytes);
        let code_verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
        verifier_bytes.zeroize();

        let code_challenge = compute_s256_challenge(&code_verifier);

        let mut state_bytes = [0u8; 32];
        OsRng.fill_bytes(&mut state_bytes);
        let state = URL_SAFE_NO_PAD.encode(state_bytes);
        state_bytes.zeroize();

        Self {
            code_verifier,
            code_challenge,
            state,
        }
    }
}

pub fn compute_s256_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

/// Comparación en tiempo constante para evitar ataques de temporización sobre `state`.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct TokenBundle {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    #[zeroize(skip)]
    pub expires_at_epoch: u64,
}

impl TokenBundle {
    pub fn is_expired(&self) -> bool {
        now_epoch_secs() + 60 >= self.expires_at_epoch
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleProfile {
    pub sub: String,
    pub email: Option<String>,
    pub email_verified: Option<bool>,
    pub name: Option<String>,
    pub given_name: Option<String>,
    pub picture: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
    id_token: Option<String>,
}

#[derive(Deserialize)]
struct GoogleErrorPayload {
    error: String,
    error_description: Option<String>,
}

/// Servidor loopback efímero en `127.0.0.1:0` para recibir el callback OAuth.
pub struct LoopbackListener {
    listener: TcpListener,
    pub redirect_uri: String,
}

impl LoopbackListener {
    pub fn bind() -> Result<Self, AuthError> {
        let addr: SocketAddr = "127.0.0.1:0".parse().expect("IP loopback válida");
        let listener = TcpListener::bind(addr)
            .map_err(|e| AuthError::LoopbackBindFailed(e.to_string()))?;
        let port = listener
            .local_addr()
            .map_err(|e| AuthError::LoopbackBindFailed(e.to_string()))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| AuthError::LoopbackBindFailed(e.to_string()))?;

        Ok(Self {
            listener,
            redirect_uri: format!("http://127.0.0.1:{port}/callback"),
        })
    }

    pub fn wait_for_callback(
        self,
        expected_state: &str,
        timeout: Duration,
        is_cancelled: impl Fn() -> bool,
    ) -> Result<String, AuthError> {
        let deadline = Instant::now() + timeout;

        loop {
            if is_cancelled() {
                return Err(AuthError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(AuthError::Timeout);
            }
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    if let Some(res) = handle_connection(&mut stream, expected_state) {
                        return res;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(AuthError::LoopbackBindFailed(e.to_string())),
            }
        }
    }
}

fn handle_connection(
    stream: &mut TcpStream,
    expected_state: &str,
) -> Option<Result<String, AuthError>> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }
    let path = request_line.split_whitespace().nth(1)?;
    if !path.starts_with("/callback") {
        let _ = write_http_response(stream, 404, "Recurso no encontrado.");
        return None;
    }

    let parsed = parse_callback_target(path, expected_state);
    match &parsed {
        Ok(_) => {
            let _ = write_http_response(
                stream,
                200,
                "Autenticación completada. Ya puedes cerrar esta pestaña y volver a Eigen.",
            );
        }
        Err(AuthError::Cancelled) => {
            let _ = write_http_response(
                stream,
                200,
                "Inicio de sesión cancelado. Puedes cerrar esta pestaña.",
            );
        }
        Err(_) => {
            let _ = write_http_response(
                stream,
                400,
                "No se pudo validar la respuesta de autenticación. Revisa Eigen.",
            );
        }
    }
    Some(parsed)
}

pub fn parse_callback_target(target: &str, expected_state: &str) -> Result<String, AuthError> {
    let url = Url::parse(&format!("http://127.0.0.1{target}"))
        .map_err(|e| AuthError::InvalidResponse(e.to_string()))?;

    let mut code = None;
    let mut state = None;
    let mut error = None;
    let mut error_description = None;

    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "error_description" => error_description = Some(v.into_owned()),
            _ => {}
        }
    }

    let received_state = state.ok_or(AuthError::StateMismatch)?;
    if !constant_time_eq(&received_state, expected_state) {
        return Err(AuthError::StateMismatch);
    }

    if let Some(err_code) = error {
        if err_code == "access_denied" {
            return Err(AuthError::Cancelled);
        }
        return Err(AuthError::OAuthProvider {
            code: err_code,
            description: error_description.unwrap_or_else(|| "Sin detalles".into()),
        });
    }

    code.filter(|c| !c.is_empty())
        .ok_or(AuthError::MissingAuthorizationCode)
}

fn write_http_response(stream: &mut TcpStream, status: u16, message: &str) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let body = format!(
        "<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\">\
         <title>Eigen — Acceso con Google</title>\
         <style>body{{font-family:system-ui,sans-serif;background:#030303;color:#f1f5f9;\
         display:grid;place-items:center;min-height:100vh;margin:0}}\
         .card{{background:#181818;border:1px solid #2b2b2b;border-radius:14px;\
         padding:28px 32px;max-width:440px;text-align:center}}</style></head>\
         <body><div class=\"card\"><h2>Eigen</h2><p>{message}</p></div></body></html>"
    );
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()
}

pub fn build_authorization_url(
    config: &OAuthConfig,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> Result<String, AuthError> {
    let mut url = Url::parse(GOOGLE_AUTH_ENDPOINT)
        .map_err(|e| AuthError::InvalidResponse(e.to_string()))?;
    url.query_pairs_mut()
        .append_pair("client_id", &config.client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", &config.scopes)
        .append_pair("state", state)
        .append_pair("code_challenge", code_challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("access_type", "offline")
        .append_pair("prompt", "select_account");
    Ok(url.to_string())
}

pub fn authenticate_interactive(
    config: &OAuthConfig,
    is_cancelled: impl Fn() -> bool,
) -> Result<(TokenBundle, GoogleProfile), AuthError> {
    let pkce = PkceAndState::generate();
    let loopback = LoopbackListener::bind()?;
    let redirect_uri = loopback.redirect_uri.clone();

    let auth_url = build_authorization_url(config, &redirect_uri, &pkce.state, &pkce.code_challenge)?;
    open::that(&auth_url).map_err(|_| AuthError::BrowserLaunchFailed)?;

    let code = loopback.wait_for_callback(&pkce.state, Duration::from_secs(180), is_cancelled)?;
    let tokens = exchange_code(config, &code, &redirect_uri, &pkce.code_verifier)?;
    let profile = fetch_userinfo(&tokens.access_token)?;
    Ok((tokens, profile))
}

/// Asegura un `access_token` vigente, renovándolo automáticamente si expiró.
pub fn ensure_valid_tokens(config: &OAuthConfig) -> Result<Option<TokenBundle>, AuthError> {
    let Some(mut tokens) = load_tokens()? else {
        return Ok(None);
    };
    if tokens.is_expired() {
        let Some(rt) = tokens.refresh_token.clone() else {
            delete_tokens()?;
            return Ok(None);
        };
        tokens = refresh_access_token(config, &rt)?;
        save_tokens(&tokens)?;
    }
    Ok(Some(tokens))
}

fn exchange_code(
    config: &OAuthConfig,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> Result<TokenBundle, AuthError> {
    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", &config.client_id),
        ("code", code),
        ("code_verifier", code_verifier),
        ("grant_type", "authorization_code"),
        ("redirect_uri", redirect_uri),
    ];
    if let Some(secret) = config.client_secret.as_deref() {
        form.push(("client_secret", secret));
    }
    let response = ureq::post(GOOGLE_TOKEN_ENDPOINT).send_form(&form);
    parse_token_response(response, None)
}

pub fn refresh_access_token(
    config: &OAuthConfig,
    refresh_token: &str,
) -> Result<TokenBundle, AuthError> {
    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", &config.client_id),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];
    if let Some(secret) = config.client_secret.as_deref() {
        form.push(("client_secret", secret));
    }
    let response = ureq::post(GOOGLE_TOKEN_ENDPOINT).send_form(&form);
    parse_token_response(response, Some(refresh_token.to_string()))
}

pub fn fetch_userinfo(access_token: &str) -> Result<GoogleProfile, AuthError> {
    let resp = ureq::get(GOOGLE_USERINFO_ENDPOINT)
        .set("Authorization", &format!("Bearer {access_token}"))
        .call();
    match resp {
        Ok(r) => r
            .into_json::<GoogleProfile>()
            .map_err(|e| AuthError::InvalidResponse(e.to_string())),
        Err(ureq::Error::Status(code, r)) => {
            let msg = r.into_string().unwrap_or_default();
            Err(AuthError::Network(format!("HTTP {code} al obtener perfil: {msg}")))
        }
        Err(ureq::Error::Transport(t)) => Err(AuthError::Network(t.to_string())),
    }
}

pub fn revoke_token(token: &str) -> Result<(), AuthError> {
    let resp = ureq::post(GOOGLE_REVOKE_ENDPOINT).send_form(&[("token", token)]);
    match resp {
        Ok(_) => Ok(()),
        Err(ureq::Error::Status(code, _)) => {
            Err(AuthError::Network(format!("No se pudo revocar el token (HTTP {code})")))
        }
        Err(ureq::Error::Transport(t)) => Err(AuthError::Network(t.to_string())),
    }
}

fn parse_token_response(
    result: Result<ureq::Response, ureq::Error>,
    existing_refresh: Option<String>,
) -> Result<TokenBundle, AuthError> {
    match result {
        Ok(resp) => {
            let parsed: TokenResponse = resp
                .into_json()
                .map_err(|e| AuthError::InvalidResponse(e.to_string()))?;
            Ok(TokenBundle {
                access_token: parsed.access_token,
                refresh_token: parsed.refresh_token.or(existing_refresh),
                id_token: parsed.id_token,
                expires_at_epoch: now_epoch_secs() + parsed.expires_in,
            })
        }
        Err(ureq::Error::Status(status, resp)) => {
            if let Ok(err) = resp.into_json::<GoogleErrorPayload>() {
                return Err(AuthError::OAuthProvider {
                    code: err.error,
                    description: err
                        .error_description
                        .unwrap_or_else(|| format!("Error HTTP {status}")),
                });
            }
            Err(AuthError::Network(format!("Error HTTP {status} en intercambio de token")))
        }
        Err(ureq::Error::Transport(t)) => Err(AuthError::Network(t.to_string())),
    }
}

pub fn save_tokens(tokens: &TokenBundle) -> Result<(), AuthError> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|e| AuthError::Storage(e.to_string()))?;
    let serialized =
        serde_json::to_string(tokens).map_err(|e| AuthError::Storage(e.to_string()))?;
    entry
        .set_password(&serialized)
        .map_err(|e| AuthError::Storage(e.to_string()))
}

pub fn load_tokens() -> Result<Option<TokenBundle>, AuthError> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|e| AuthError::Storage(e.to_string()))?;
    match entry.get_password() {
        Ok(raw) => {
            let parsed =
                serde_json::from_str(&raw).map_err(|e| AuthError::Storage(e.to_string()))?;
            Ok(Some(parsed))
        }
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(AuthError::Storage(e.to_string())),
    }
}

pub fn delete_tokens() -> Result<(), AuthError> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
        .map_err(|e| AuthError::Storage(e.to_string()))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(AuthError::Storage(e.to_string())),
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Máquina de estados pura para el ciclo de vida de autenticación en UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthUiState {
    SignedOut,
    LoadingSession,
    AwaitingBrowser,
    Authenticated(GoogleProfile),
    Cancelled,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthUiEvent {
    StartRestore,
    StartLogin,
    CancelRequested,
    Succeeded(GoogleProfile),
    Cancelled,
    Failed(String),
    SignedOut,
}

impl AuthUiState {
    pub fn transition(self, event: AuthUiEvent) -> Self {
        match event {
            AuthUiEvent::StartRestore => Self::LoadingSession,
            AuthUiEvent::StartLogin => Self::AwaitingBrowser,
            AuthUiEvent::CancelRequested => match self {
                Self::AwaitingBrowser | Self::LoadingSession => Self::Cancelled,
                other => other,
            },
            AuthUiEvent::Succeeded(profile) => Self::Authenticated(profile),
            AuthUiEvent::Cancelled => Self::Cancelled,
            AuthUiEvent::Failed(msg) => Self::Error(msg),
            AuthUiEvent::SignedOut => Self::SignedOut,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_profile() -> GoogleProfile {
        GoogleProfile {
            sub: "sub-1".into(),
            email: Some("user@example.com".into()),
            email_verified: Some(true),
            name: Some("Usuario".into()),
            given_name: Some("Usuario".into()),
            picture: None,
        }
    }

    #[test]
    fn pkce_rfc7636_s256_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(compute_s256_challenge(verifier), expected);
    }

    #[test]
    fn callback_validates_state_and_errors() {
        assert_eq!(
            parse_callback_target("/callback?state=s1&code=c1", "s1").unwrap(),
            "c1"
        );
        assert_eq!(
            parse_callback_target("/callback?state=bad&code=c1", "s1"),
            Err(AuthError::StateMismatch)
        );
        assert_eq!(
            parse_callback_target("/callback?state=s1&error=access_denied", "s1"),
            Err(AuthError::Cancelled)
        );
        assert_eq!(
            parse_callback_target("/callback?state=s1", "s1"),
            Err(AuthError::MissingAuthorizationCode)
        );
    }

    #[test]
    fn sapisid_hash_has_expected_format() {
        let h = sapisid_hash("test_sapisid_value");
        assert!(h.starts_with("SAPISIDHASH "));
        let parts: Vec<&str> = h.trim_start_matches("SAPISIDHASH ").split('_').collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1].len(), 40);
    }

    #[test]
    fn auth_ui_state_machine_transitions() {
        let s = AuthUiState::SignedOut
            .transition(AuthUiEvent::StartLogin)
            .transition(AuthUiEvent::Succeeded(sample_profile()));
        assert!(matches!(s, AuthUiState::Authenticated(_)));
        assert_eq!(s.transition(AuthUiEvent::SignedOut), AuthUiState::SignedOut);

        let c = AuthUiState::SignedOut
            .transition(AuthUiEvent::StartLogin)
            .transition(AuthUiEvent::CancelRequested);
        assert_eq!(c, AuthUiState::Cancelled);
    }
}
