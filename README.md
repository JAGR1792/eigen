# Eigen — Port nativo de Pear Desktop en Rust

Cliente de escritorio nativo para YouTube Music escrito en Rust puro (`eframe` / `egui` + `GStreamer` + `reqwest` + `rquickjs`), sin Electron, Chromium ni WebViews. Compila y ejecuta en **Linux, Windows y macOS**.

Documentación técnica y matriz de paridad completa en [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Funcionalidades destacadas

- **Catálogo y cuenta:** Inicio con filtros reales por estado de ánimo, Explorar, Biblioteca (playlists, Me gusta, historial), Búsqueda con autocompletado y filtros, creación de playlists y adición de pistas, vista de Artista y Playlist en 2 columnas.
- **Audio DSP nativo (GStreamer):** Ecualizador de 10 bandas con presets, compresor dinámico (*soft-knee*), velocidad de reproducción (`0.5x–2.0x`), curva de volumen exponencial, salto de silencios, fade suave/crossfade y visualizador de espectro FFT de 32 bandas.
- **Plugins nativos integrados (`Plugins`):**
  - **SponsorBlock** con marcas visuales en la barra de progreso.
  - **Discord Rich Presence** vía IPC local.
  - **Scrobbler** para ListenBrainz y Last.fm (secretos en `keyring`).
  - **Descargador offline** por pista o playlist completa.
  - **Control Remoto API v1 + Web UI móvil + SSE** en `http://<tu-ip-lan>:<puerto>/` (con token Bearer opcional).
  - **Chromecast** nativo por mDNS + CastV2.
  - **Notificaciones de escritorio**, **auto-radio**, **restauración de sesión**, **temporizador de apagado** y **mini-reproductor** (`Ctrl+Shift+M`).
- **Temas y apariencia:** 6 temas oscuros (`YouTubeDark`, `AmoledBlack`, `MidnightSlate`, `CatppuccinMocha`, `Nord`, `RosePine`), acento personalizable y color dinámico según carátula.

## Atajos de teclado

| Atajo | Acción |
|---|---|
| `Espacio` / `K` | Reproducir / Pausar |
| `J` / `←` · `L` / `→` | Retroceder / Adelantar 10 s |
| `N` / `P` | Siguiente / Anterior pista |
| `↑` / `↓` | Volumen ±5 % |
| `M` | Silenciar / Activar sonido |
| `S` / `R` | Aleatorio / Repetir |
| `F` | Reproductor expandido |
| `Q` | Panel de cola y letra |
| `Ctrl+Shift+M` | Mini-reproductor |
| `Ctrl+K` / `/` | Enfocar búsqueda |
| `F12` / `Ctrl+Shift+I` | Abrir/cerrar `egui DevTools` |
| `Esc` | Cerrar vista expandida o modales |

## Configuración OAuth 2.0 (opcional)

Si no configuras credenciales OAuth, Eigen puede detectar automáticamente tu sesión activa de `music.youtube.com` en el navegador y guardarla en el llavero seguro del sistema.

1. Crea un cliente OAuth de tipo **Aplicación de escritorio** en Google Cloud Console.
2. Habilita los scopes `openid`, `email`, `profile` y `https://www.googleapis.com/auth/youtube`.
3. Exporta las credenciales en el entorno:

```bash
export GOOGLE_OAUTH_CLIENT_ID="tu-client-id.apps.googleusercontent.com"
export GOOGLE_OAUTH_CLIENT_SECRET="tu-client-secret" # opcional según configuración del cliente
```

## Instalación en otros PCs

### Dependencias de runtime (GStreamer)

- **Arch Linux:** `sudo pacman -S gstreamer gst-plugins-base gst-plugins-good gst-libav dbus`
- **Debian / Ubuntu:** `sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav libdbus-1-3`
- **macOS:** `brew install gstreamer`
- **Windows:** GStreamer runtime (MSVC x64) con plugins `base`, `good` y `libav`

### Paquetes e instaladores

- **AUR (Arch):** recetas listas en `packaging/aur/eigen/PKGBUILD` y `packaging/aur/eigen-bin/PKGBUILD`.
- **Linux local (`~/.local/bin`):** `./scripts/install-linux.sh`
- **Debian/Ubuntu (`.deb`):** `cargo deb` (metadatos `[package.metadata.deb]` en `Cargo.toml`).
- **macOS (`.app` / `.dmg`):** `./scripts/package-macos.sh`
- **GitHub Releases (CI/CD):** `.github/workflows/release.yml` compila para Linux, macOS y Windows al publicar tags `v*`.

## Compilación y pruebas

```bash
RUSTC_WRAPPER="" cargo clippy --all-targets -- -D warnings
cargo test
cargo run --release
```
