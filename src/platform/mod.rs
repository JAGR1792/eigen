//! Integraciones específicas de plataforma (MPRIS en Linux, métricas de memoria).

#[derive(Debug, Clone)]
pub enum MediaCommand {
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
    Stop,
    SeekToMicros(i64),
    SeekByMicros(i64),
    Volume(f64),
}

pub enum MediaFeed {
    Track {
        id: String,
        title: String,
        artist: String,
        album: String,
        art: String,
        length_micros: i64,
    },
    Status(bool),
    PositionMicros(i64),
}

#[cfg(target_os = "linux")]
pub mod os_media {
    use std::sync::mpsc::{self, Receiver, Sender};

    use mpris_server::{Metadata, PlaybackStatus, Player, Time, TrackId};
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

    use super::{MediaCommand, MediaFeed};

    pub struct MediaHandle {
        feed: UnboundedSender<MediaFeed>,
        commands: Receiver<MediaCommand>,
    }

    impl MediaHandle {
        pub fn spawn() -> Self {
            let (cmd_tx, commands) = mpsc::channel();
            let (feed, feed_rx) = unbounded_channel();
            std::thread::spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let local = tokio::task::LocalSet::new();
                rt.block_on(local.run_until(async move {
                    let _ = run_mpris(cmd_tx, feed_rx).await;
                }));
            });
            Self { feed, commands }
        }

        pub fn send(&self, f: MediaFeed) {
            let _ = self.feed.send(f);
        }

        pub fn poll(&self) -> Vec<MediaCommand> {
            let mut out = Vec::new();
            while let Ok(c) = self.commands.try_recv() {
                out.push(c);
            }
            out
        }
    }

    async fn run_mpris(
        cmds: Sender<MediaCommand>,
        mut feed: UnboundedReceiver<MediaFeed>,
    ) -> Result<(), String> {
        let player = Player::builder("eigen")
            .identity("Eigen")
            .desktop_entry("eigen")
            .can_play(true)
            .can_pause(true)
            .can_go_next(true)
            .can_go_previous(true)
            .can_seek(true)
            .can_control(true)
            .build()
            .await
            .map_err(|e| e.to_string())?;

        let c = cmds.clone();
        player.connect_play_pause(move |_| {
            let _ = c.send(MediaCommand::Toggle);
        });
        let c = cmds.clone();
        player.connect_play(move |_| {
            let _ = c.send(MediaCommand::Play);
        });
        let c = cmds.clone();
        player.connect_pause(move |_| {
            let _ = c.send(MediaCommand::Pause);
        });
        let c = cmds.clone();
        player.connect_next(move |_| {
            let _ = c.send(MediaCommand::Next);
        });
        let c = cmds.clone();
        player.connect_previous(move |_| {
            let _ = c.send(MediaCommand::Previous);
        });
        let c = cmds.clone();
        player.connect_stop(move |_| {
            let _ = c.send(MediaCommand::Stop);
        });
        let c = cmds.clone();
        player.connect_seek(move |_, off| {
            let _ = c.send(MediaCommand::SeekByMicros(off.as_micros()));
        });
        let c = cmds.clone();
        player.connect_set_position(move |_, _, pos| {
            let _ = c.send(MediaCommand::SeekToMicros(pos.as_micros()));
        });
        let c = cmds;
        player.connect_set_volume(move |_, vol| {
            let _ = c.send(MediaCommand::Volume(vol));
        });

        tokio::task::spawn_local(player.run());

        while let Some(item) = feed.recv().await {
            match item {
                MediaFeed::Track {
                    id,
                    title,
                    artist,
                    album,
                    art,
                    length_micros,
                } => {
                    let mut meta = Metadata::builder()
                        .title(title)
                        .artist([artist])
                        .album(album)
                        .build();
                    if let Ok(tid) = TrackId::try_from(format!("/org/mpris/MediaPlayer2/Track/{id}")) {
                        meta.set_trackid(Some(tid));
                    }
                    if !art.is_empty() {
                        meta.set_art_url(Some(art));
                    }
                    if length_micros > 0 {
                        meta.set_length(Some(Time::from_micros(length_micros)));
                    }
                    let _ = player.set_metadata(meta).await;
                }
                MediaFeed::Status(playing) => {
                    let _ = player
                        .set_playback_status(if playing {
                            PlaybackStatus::Playing
                        } else {
                            PlaybackStatus::Paused
                        })
                        .await;
                }
                MediaFeed::PositionMicros(m) => {
                    player.set_position(Time::from_micros(m.max(0)));
                }
            }
        }
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
pub mod os_media {
    use super::{MediaCommand, MediaFeed};

    pub struct MediaHandle;

    impl MediaHandle {
        pub fn spawn() -> Self {
            Self
        }
        pub fn send(&self, _f: MediaFeed) {}
        pub fn poll(&self) -> Vec<MediaCommand> {
            Vec::new()
        }
    }
}

pub fn process_ram_mb() -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let kib: u64 = status
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:")?.split_whitespace().next()?.parse().ok())?;
        Some(kib as f64 / 1024.0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

pub fn send_desktop_notification(title: &str, body: &str) {
    let title = title.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        {
            let _ = std::process::Command::new("notify-send")
                .args(["-a", "Eigen", "-i", "audio-x-generic", &title, &body])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
        #[cfg(target_os = "macos")]
        {
            let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let script = format!(
                "display notification \"{}\" with title \"{}\"",
                esc(&body),
                esc(&title)
            );
            let _ = std::process::Command::new("osascript")
                .args(["-e", &script])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
        #[cfg(target_os = "windows")]
        {
            let esc = |s: &str| s.replace('\'', "''");
            let ps = format!(
                "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
                $t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
                $n = $t.GetElementsByTagName('text'); $n[0].AppendChild($t.CreateTextNode('{}')) > $null; $n[1].AppendChild($t.CreateTextNode('{}')) > $null; \
                [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Eigen').Show([Windows.UI.Notifications.ToastNotification]::new($t))",
                esc(&title),
                esc(&body)
            );
            let _ = std::process::Command::new("powershell")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            let _ = (title, body);
        }
    });
}

/// Bloqueo de instancia única ligero basado en puerto loopback local reservado (`127.0.0.1:47291`).
pub struct SingleInstanceGuard {
    _listener: std::net::TcpListener,
}

pub fn acquire_single_instance_lock() -> Option<SingleInstanceGuard> {
    std::net::TcpListener::bind("127.0.0.1:47291")
        .ok()
        .map(|l| SingleInstanceGuard { _listener: l })
}

static DEBUG_LOG_PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

pub fn init_debug_log() {
    let dir = std::env::var("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            std::path::PathBuf::from(home).join(".local/state")
        })
        .join("eigen");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("eigen.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 2 * 1024 * 1024 {
            let _ = std::fs::rename(&path, dir.join("eigen.log.1"));
        }
    }
    let _ = DEBUG_LOG_PATH.set(path);
    log_debug("eigen debug log iniciado");
}

pub fn log_debug(msg: &str) {
    let Some(path) = DEBUG_LOG_PATH.get() else {
        return;
    };
    use std::io::Write;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "[{ts}] {msg}");
    }
}
