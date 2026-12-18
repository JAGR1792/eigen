//! Ecosistema de plugins nativos en Rust (equivalente al directorio `src/plugins/` de Pear Desktop).

pub mod discord;
pub mod downloader;
pub mod scrobbler;
pub mod session;
pub mod sponsorblock;

#[derive(Debug, Clone, Copy)]
pub struct PluginInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
}

pub const BUILTIN_PLUGINS: &[PluginInfo] = &[
    PluginInfo {
        id: "sponsorblock",
        name: "SponsorBlock",
        category: "Reproducción",
        description: "Salta automáticamente intros, outros, pausas no musicales y segmentos patrocinados.",
    },
    PluginInfo {
        id: "discord",
        name: "Discord Rich Presence",
        category: "Social",
        description: "Muestra la canción que escuchas en tu estado de Discord vía IPC nativo.",
    },
    PluginInfo {
        id: "scrobbler",
        name: "Scrobbler (ListenBrainz / Last.fm)",
        category: "Social",
        description: "Registra tu historial de escucha y estado en directo con credenciales en el llavero seguro.",
    },
    PluginInfo {
        id: "downloader",
        name: "Descargador offline",
        category: "Biblioteca",
        description: "Exporta pistas y playlists desde la caché de audio con nombres limpios y extensión real.",
    },
    PluginInfo {
        id: "equalizer",
        name: "Ecualizador y DSP GStreamer",
        category: "Audio",
        description: "Ecualizador de 10 bandas, compresor dinámico, velocidad, salto de silencios y espectro FFT.",
    },
    PluginInfo {
        id: "remote-api",
        name: "Control Remoto API v1 y Web UI",
        category: "Integración",
        description: "Servidor HTTP compatible con Pear Desktop, eventos SSE y mando móvil en red local.",
    },
    PluginInfo {
        id: "notifications",
        name: "Notificaciones de escritorio",
        category: "Sistema",
        description: "Aviso nativo al cambiar de pista.",
    },
];
