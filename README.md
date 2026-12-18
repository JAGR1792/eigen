# Eigen — Port nativo de Pear Desktop en Rust

Cliente de escritorio nativo para YouTube Music escrito en Rust puro (`eframe` / `egui` + `GStreamer` + `reqwest`), sin Electron, Chromium ni WebViews. Compila y ejecuta en **Linux, Windows y macOS**.

Documentación técnica detallada en [ARCHITECTURE.md](ARCHITECTURE.md).

## Configuración OAuth 2.0 (Google Cloud Console)

1. Crea un cliente OAuth de tipo **Aplicación de escritorio** en Google Cloud Console.
2. Habilita los scopes `openid`, `email`, `profile` y `https://www.googleapis.com/auth/youtube`.
3. Exporta las credenciales en el entorno:

```bash
export GOOGLE_OAUTH_CLIENT_ID="tu-client-id.apps.googleusercontent.com"
export GOOGLE_OAUTH_CLIENT_SECRET="tu-client-secret" # opcional según configuración del cliente
```

Los tokens se guardan automáticamente en el llavero seguro del sistema operativo (`libsecret` en Linux, Credential Manager en Windows, Keychain en macOS) y se renuevan de forma transparente antes de expirar.

## Compilación y pruebas

```bash
cargo test
cargo run --release
```
