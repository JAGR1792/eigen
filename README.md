# Eigen

Cliente de YouTube Music en Rust. Hace la parte que usamos de Pear Desktop — buscar, poner play, siguiente, anterior, volumen y los controles del escritorio — sin empaquetar Chromium.

Pear Desktop es Electron: cada ventana trae un navegador entero, y por eso el proceso se queda en cientos de MB aunque solo esté sonando una canción. Eigen pide el audio, lo decodifica con GStreamer y dibuja la interfaz con [Iced](https://iced.rs). El contador de arriba a la derecha compara la memoria de este proceso con la de Pear Desktop si también está abierto.

## Qué hace

- Buscar canciones en YouTube Music
- Reproducir, pausar, buscar en la pista, volumen
- Cola con la lista de resultados
- MPRIS, para los controles del shell y las teclas multimedia
- Caché en `~/.cache/eigen`

No inicia sesión, no abre tu biblioteca ni baja canciones para guardarlas. Si YouTube pide confirmar que no eres un bot, esa pista falla y el error queda escrito en la ventana.

## Correrlo

Hace falta Rust y los plugins de GStreamer (`gst-plugins-good`, `gst-plugins-bad`, `gst-plugins-ugly`, `gst-libav`).

```bash
cargo run --release
```

La comparación de RAM tiene sentido con `--release`.
