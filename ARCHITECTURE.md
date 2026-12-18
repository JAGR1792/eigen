# Arquitectura del Port de Pear Desktop a Rust (`eigen`)

## 1. Plan y alcance v1 (Paridad con Pear Desktop sin Electron)

Pear Desktop (`pear-devs/pear-desktop`) envuelve `music.youtube.com` en Electron/Chromium. Este port reproduce sus capacidades centrales de forma 100% nativa en Linux, Windows y macOS sin navegador embebido ni WebViews:

1. **Autenticación OAuth 2.0 + persistencia segura (`src/auth/`):**
   - Flujo oficial de Google para aplicaciones instaladas/escritorio (navegador del sistema + callback loopback `http://127.0.0.1:<puerto>/callback` + PKCE `S256` + `state` anti-CSRF).
   - Persistencia en el llavero nativo del sistema operativo (`keyring`: Secret Service en Linux, Credential Manager en Windows, Keychain en macOS) y limpieza en RAM con `zeroize`.
   - Renovación automática (`refresh_token`) antes de expirar y ante respuestas `401`.
2. **Capa de datos InnerTube (`src/ytmusic/`):**
   - Cliente `WEB_REMIX` sobre `reqwest` (`rustls-tls`) para Inicio, Explorar, Búsqueda multi-tipo, Biblioteca (playlists, Me gusta, historial), Detalle de Playlist/Álbum, Artista, Letra y `watch_playlist` (cola de radio).
3. **Resolución de streams y reproducción (`src/player/`):**
   - Diagnóstico y corrección del fallo clásico `"YouTube no dio un archivo reproducible"`:
     - El cliente anterior consultaba únicamente `ANDROID` y exigía `formats` (muxed video+audio), fallando cuando YouTube restringía ese cliente o devolvía solo `adaptiveFormats` de audio o `signatureCipher`.
     - El nuevo resolvedor consulta en cascada `IOS` → `ANDROID_VR` → `ANDROID` → `TVHTML5_SIMPLY_EMBEDDED_PLAYER`, prioriza `adaptiveFormats` de solo audio (`itag` 140/139/251) con fallback a `formats` (`itag` 18), detecta `signatureCipher` explícitamente y reproduce con `GStreamer` (`playbin` con `video-sink=fakesink` para no decodificar vídeo) + caché LRU en disco y prefetch.
4. **Interfaz nativa (`src/ui/`):**
   - `eframe` + `egui` (backend `glow`, sin `wgpu` ni WebViews): estética `#030303` / `#212121` / `#FF0033`, barra superior, rail colapsable, carátulas redondeadas, scrubber superior y panel de cola/letra.

## 2. Justificación de dependencias

- **`eframe` + `egui` (`glow`)**: UI nativa multiplataforma con bajo consumo de RAM/CPU frente a Chromium/WebView2.
- **`tokio` + `reqwest` (`rustls-tls`)**: HTTP/2 asíncrono sin dependencias OpenSSL del sistema para InnerTube y descargas concurrentes de carátulas/audio.
- **`ureq`**: cliente HTTP ligero síncrono para el intercambio OAuth en hilo dedicado.
- **`keyring` + `zeroize`**: almacenamiento seguro por plataforma y borrado de secretos en memoria.
- **`gstreamer`**: decodificación y reproducción fiable de `audio/mp4` (AAC) y `audio/webm` (Opus) en Linux, Windows y macOS.
- **`mpris-server`** *(solo Linux via `cfg(target_os = "linux")`)*: integración con controles multimedia del escritorio.

## 3. Equivalencias de APIs de Electron/Navegador

| Capacidad en Pear (Electron) | Equivalente en Rust | Impacto |
|---|---|---|
| Sesión web / cookies de Chromium | OAuth 2.0 loopback + `keyring` + Bearer token en InnerTube | Cero dependencia de navegador embebido |
| `<audio>` / MSE de Chromium | Resolvedor multi-cliente InnerTube + `GStreamer` + caché LRU | Menor RAM (~40–80 MB vs >400 MB) |
| IPC Electron + React DOM | `eframe` (`egui`) + `mpsc` + `tokio` | Renderizado inmediato nativo |
