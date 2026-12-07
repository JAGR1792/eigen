//! Controles del escritorio: play, pausa, siguiente y la carátula en el shell.

use std::sync::mpsc::{self, Receiver, Sender};

use mpris_server::{Metadata, PlaybackStatus, Player, Time, TrackId};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

#[derive(Debug)]
pub enum Command {
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
    Stop,
    SeekBy(i64),
    SeekTo(i64),
    Volume(f64),
}

pub enum Feed {
    Track {
        id: String,
        title: String,
        artist: String,
        album: String,
        art: String,
        length_micros: i64,
    },
    Status(bool),
    Position {
        micros: i64,
        seeked: bool,
    },
    Volume(f64),
}

pub struct Handle {
    feed: UnboundedSender<Feed>,
    commands: Receiver<Command>,
}

impl Handle {
    pub fn spawn() -> Self {
        let (command_tx, commands) = mpsc::channel();
        let (feed, feed_rx) = unbounded_channel();
        std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("mpris: {error}");
                    return;
                }
            };
            let local = tokio::task::LocalSet::new();
            runtime.block_on(local.run_until(async move {
                if let Err(error) = run(command_tx, feed_rx).await {
                    eprintln!("mpris: {error}");
                }
            }));
        });
        Self { feed, commands }
    }

    pub fn send(&self, feed: Feed) {
        let _ = self.feed.send(feed);
    }

    pub fn poll(&self) -> Vec<Command> {
        let mut commands = Vec::new();
        while let Ok(command) = self.commands.try_recv() {
            commands.push(command);
        }
        commands
    }
}

async fn run(commands: Sender<Command>, mut feed: UnboundedReceiver<Feed>) -> Result<(), String> {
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
        .map_err(|error| error.to_string())?;

    connect(&player, &commands);
    let mut running = std::pin::pin!(player.run());

    loop {
        tokio::select! {
            _ = &mut running => break,
            message = feed.recv() => {
                let Some(message) = message else { break };
                apply(&player, message).await;
            }
        }
    }
    Ok(())
}

fn connect(player: &Player, commands: &Sender<Command>) {
    player.connect_play({
        let commands = commands.clone();
        move |_: &Player| {
            let _ = commands.send(Command::Play);
        }
    });
    player.connect_pause({
        let commands = commands.clone();
        move |_: &Player| {
            let _ = commands.send(Command::Pause);
        }
    });
    player.connect_play_pause({
        let commands = commands.clone();
        move |_: &Player| {
            let _ = commands.send(Command::Toggle);
        }
    });
    player.connect_next({
        let commands = commands.clone();
        move |_: &Player| {
            let _ = commands.send(Command::Next);
        }
    });
    player.connect_previous({
        let commands = commands.clone();
        move |_: &Player| {
            let _ = commands.send(Command::Previous);
        }
    });
    player.connect_stop({
        let commands = commands.clone();
        move |_: &Player| {
            let _ = commands.send(Command::Stop);
        }
    });
    player.connect_seek({
        let commands = commands.clone();
        move |_: &Player, offset: Time| {
            let _ = commands.send(Command::SeekBy(offset.as_micros()));
        }
    });
    player.connect_set_position({
        let commands = commands.clone();
        move |_: &Player, _: &TrackId, position: Time| {
            let _ = commands.send(Command::SeekTo(position.as_micros()));
        }
    });
    player.connect_set_volume({
        let commands = commands.clone();
        move |_: &Player, volume: f64| {
            let _ = commands.send(Command::Volume(volume));
        }
    });
}

async fn apply(player: &Player, feed: Feed) {
    match feed {
        Feed::Track {
            id,
            title,
            artist,
            album,
            art,
            length_micros,
        } => {
            let track_id = track_id(&id);
            let mut metadata = Metadata::builder()
                .trackid(track_id)
                .title(title)
                .artist([artist]);
            if length_micros > 0 {
                metadata = metadata.length(Time::from_micros(length_micros));
            }
            if !album.is_empty() {
                metadata = metadata.album(album);
            }
            if !art.is_empty() {
                metadata = metadata.art_url(art);
            }
            let _ = player.set_metadata(metadata.build()).await;
        }
        Feed::Status(playing) => {
            let status = if playing {
                PlaybackStatus::Playing
            } else {
                PlaybackStatus::Paused
            };
            let _ = player.set_playback_status(status).await;
        }
        Feed::Position { micros, seeked } => {
            let time = Time::from_micros(micros.max(0));
            player.set_position(time);
            if seeked {
                let _ = player.seeked(time).await;
            }
        }
        Feed::Volume(volume) => {
            let _ = player.set_volume(volume.clamp(0.0, 1.0)).await;
        }
    }
}

fn track_id(id: &str) -> TrackId {
    let safe: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = format!("/org/mpris/MediaPlayer2/Track/{safe}");
    TrackId::try_from(path).unwrap_or_else(|_| {
        TrackId::try_from("/org/mpris/MediaPlayer2/Track/unknown").expect("track id fijo")
    })
}
