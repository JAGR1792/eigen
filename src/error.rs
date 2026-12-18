//! Errores de dominio tipados para autenticación, InnerTube y reproducción.

use thiserror::Error;

/// Errores de autenticación OAuth 2.0 y almacenamiento seguro.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AuthError {
    #[error("Falta configurar GOOGLE_OAUTH_CLIENT_ID en el entorno.")]
    MissingClientId,

    #[error("Inicio de sesión cancelado por el usuario.")]
    Cancelled,

    #[error("La respuesta de Google no coincide con el parámetro de seguridad 'state'.")]
    StateMismatch,

    #[error("No se recibió el código de autorización en la redirección.")]
    MissingAuthorizationCode,

    #[error("Tiempo de espera agotado esperando confirmación en el navegador.")]
    Timeout,

    #[error("No se pudo abrir el navegador predeterminado del sistema.")]
    BrowserLaunchFailed,

    #[error("No se pudo iniciar el servidor local de redirección: {0}")]
    LoopbackBindFailed(String),

    #[error("Error de comunicación con Google: {0}")]
    Network(String),

    #[error("Google rechazó la solicitud ({code}): {description}")]
    OAuthProvider { code: String, description: String },

    #[error("No se pudo acceder al llavero seguro del sistema: {0}")]
    Storage(String),

    #[error("Respuesta inesperada del servidor: {0}")]
    InvalidResponse(String),
}

/// Errores de la capa InnerTube de YouTube Music.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ApiError {
    #[error("Sesión expirada o no autorizada.")]
    Unauthorized,

    #[error("Error de red hacia InnerTube: {0}")]
    Network(String),

    #[error("Respuesta InnerTube inválida: {0}")]
    Parse(String),
}

/// Errores de resolución de streams y reproducción GStreamer.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PlayerError {
    #[error("ID de pista inválido.")]
    InvalidVideoId,

    #[error("YouTube no devolvió un stream reproducible ({reason}).")]
    Unplayable { reason: String },

    #[error("Stream protegido con signatureCipher sin URL directa en los clientes disponibles.")]
    SignatureCipherRequired,

    #[error("Error de descarga de audio: {0}")]
    Download(String),

    #[error("Error del motor GStreamer: {0}")]
    Backend(String),
}
