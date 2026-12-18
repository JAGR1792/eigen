# Arquitectura de Eigen (Port nativo en Rust de Pear Desktop)

`eigen` es un cliente de escritorio nativo multiplataforma (Linux, macOS, Windows) para YouTube Music inspirado en [pear-devs/pear-desktop](https://github.com/pear-devs/pear-desktop), sin Electron ni WebView embebido.

## Módulos

- **`src/auth/`**: Autenticación OAuth 2.0 PKCE (`from_env_or_client_id`, sin recompilar en otros PCs) con navegador del sistema y servidor loopback local, más soporte de sesión de navegador (`SAPISIDHASH` por `origin`) almacenado en el llavero seguro del SO (`keyring`: Secret Service en Linux, Keychain en macOS, Credential Manager en Windows).
- **`src/config/`**: Persistencia multiplataforma (`config.json`), retrocompatible vía `#[serde(default)]`, con idioma (`hl`), página inicial (`StartingPage`), tamaño/posición/maximizado de ventana, `video_mode`, proxy HTTP/SOCKS, `oauth_client_id`, dispositivo de salida de audio, `remote_allow_lan`, `tuna_obs_enabled`, `auto_updates`, `recent_searches`, presets de tema (`ThemePreset`), presets de EQ (`EqPreset`) y configuración de plugins.
- **`src/ytmusic/`**: Cliente InnerTube (`WEB_REMIX`) con soporte de proxy para `home_with_mood_chips`, `home_by_mood`, `explore`, `explore_new_releases`, `explore_charts`, `explore_moods_and_genres`, `explore_mood_category`, `library_playlists`, `library_albums`, `library_artists`, `liked_songs_paged`, `history_paged`, `browse_tracks_continuation`, `search_paged`, `search_continuation`, `search_suggestions`, `playlist`, `album` (`AlbumPage`), `artist`, `related_shelves`, `lyrics` (con `timedLyricsData`), `watch_playlist`, `rate_song` (`Like`/`Dislike`/`Indifferent`), `create_playlist` y `add_to_playlist`.
- **`src/lyrics/`**: Ecosistema multi-proveedor estilo `synced-lyrics`:
  - `providers.rs`: `LRCLIB`, `YouTube Captions` (`timedtext` `fmt=json3` — crucial para covers), `Genius`, `Megalobiz`, `NetEase` y `Lyrics.ovh` en paralelo (`tokio::join!`).
  - `romanize.rs`: Romanización pura en Rust para Hiragana/Katakana japonés y Hangul coreano.
  - `mod.rs`: Normalización inteligente de títulos/covers, parser LRC + eLRC (`<mm:ss.xx>`), caché en disco por `video_id` (`~/.cache/eigen/lyrics/`) y `LyricsPicker`.
- **`src/player/`**:
  - `mod.rs`: Motor GStreamer (`playbin`) con cadena DSP opcional (`scaletempo` → `equalizer-10bands` → `audiodynamic` *soft-knee* → `level` → `spectrum` 32 bandas), **modo vídeo RGBA vía `appsink`**, selector de dispositivo de salida (`gst::DeviceMonitor`), detección de errores de dispositivo y diagnóstico temprano (`diagnose_gstreamer()`).
  - `stream.rs`: Cascada multi-cliente con pool HTTP reutilizable y proxy, extracción y caché de `captionTracks`, `preferred_itags` también para streams cifrados (`WEB_REMIX`), caché separada `.audio` / `.video` y recuperación automática ante `403`/`410`.
  - `cipher.rs`: Descifrado nativo de `signatureCipher` y parámetro `n` con QuickJS embebido (`rquickjs`) + invalidación de caché ante cambio de `player_id` y tests sintéticos offline.
- **`src/plugins/`**: `sponsorblock.rs`, `discord.rs`, `scrobbler.rs` (MD5 RFC 1321 + `keyring`), `downloader.rs` y `session.rs` (`session.json`).
- **`src/remote/`**:
  - `mod.rs`: API REST `/api/v1/*`, CORS `OPTIONS`, autenticación Bearer opcional, enlace seguro `127.0.0.1` por defecto (`0.0.0.0` si `remote_allow_lan`), **WebSocket RFC 6455 nativo en `/api/v1/ws`**, stream SSE (`/api/v1/events`), **Web Remote UI** en `GET /`, servidor opcional **OBS Tuna** en `127.0.0.1:1608` y servicio LAN de caché con `Range` (`/api/v1/cast/media/<video_id>`).
  - `cast.rs`: Descubrimiento mDNS + CastV2 (TLS + Protobuf `CastMessage`) con heartbeat `PING` cada 5 s, `set_volume`, `set_paused`, `seek` y sincronización completa desde la UI.
- **`src/platform/`**: MPRIS (Linux), notificaciones nativas (Linux/macOS/Windows), medición de memoria RSS, bloqueo de instancia única (`SingleInstanceGuard`) y log rotativo (`--debug-log`).
- **`src/ui/`**: `app.rs` (con `request_id` contra *race conditions*, colecciones `Arc<...>`, caché LRU de 180 texturas GPU + caché en disco `~/.cache/eigen/covers/`, `queue_drawer` acotado, `LyricsPicker`, dashboards de Explorar/Biblioteca/Álbum, paginación, carruseles con `<`/`>`, colapso automático del sidebar `<900px`, modo vídeo + subtítulos + pantalla completa y `on_exit`), `equalizer_view.rs`, `plugins_view.rs`, `visualizer.rs`, `mini_player.rs`, `theme.rs` e `icons.rs`.

## Distribución, herramientas y empaquetado

- **`crates/egui-devtools/`**: Crate desacoplado e independiente del workspace (única dependencia: `egui = "0.29"`) reutilizable en cualquier app `eframe`/`egui`. Incluye **selector visual tipo Chrome Elements / Nuxt DevTools** (cajas de margin/padding/content + etiqueta `W×H`, clic para fijar), navegación **Parent / Children** con breadcrumbs, botón **Copiar informe**, soporte bilingüe **`ES | EN`** (`DevTools::with_lang`), editor de estilos en vivo (`style_ui`), visor de memoria/texturas y *sparkline* de frame time/FPS (`F12` / `Ctrl+Shift+I`).
- **`assets/`**: `icon.png` (256×256), `icon.ico` y `eigen.desktop`.
- **`build.rs`**: integración opcional de icono en Windows (`windres`).
- **`packaging/aur/`**: recetas `PKGBUILD` para `eigen` y `eigen-bin`.
- **`scripts/`**: `install-linux.sh` y `package-macos.sh`.
- **`.github/workflows/release.yml`**: CI/CD multiplataforma para Linux, macOS y Windows al publicar tags `v*`.
