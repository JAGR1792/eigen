use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use eigen::memory;
use eigen::mpris::{self, Command, Feed};
use eigen::player::Engine;
use eigen::youtube::{self, Track};
use iced::widget::{button, column, container, image, row, scrollable, slider, text, text_input};
use iced::{Alignment, Border, Color, Element, Fill, Subscription, Task, Theme};

fn main() -> iced::Result {
    iced::application(App::new, App::update, App::view)
        .title(App::title)
        .subscription(App::subscription)
        .theme(App::theme)
        .window_size((1100.0, 740.0))
        .run()
}

struct App {
    query: String,
    results: Vec<Track>,
    covers: HashMap<String, image::Handle>,
    queue: Vec<Track>,
    index: Option<usize>,
    searching: bool,
    loading: bool,
    playing: bool,
    position: Duration,
    duration: Duration,
    dragging: bool,
    drag: f32,
    volume: f32,
    status: String,
    error: String,
    generation: u64,
    engine: Option<Engine>,
    mpris: mpris::Handle,
    eigen_kib: u64,
    pear_kib: u64,
    ticks: u32,
}

#[derive(Debug, Clone)]
enum Message {
    QueryChanged(String),
    Search,
    SearchFinished(Result<Vec<Track>, String>),
    Thumb {
        id: String,
        bytes: Option<Vec<u8>>,
    },
    Play(usize),
    Toggle,
    Next,
    Previous,
    Prepared {
        generation: u64,
        result: Result<PathBuf, String>,
    },
    Seek(f32),
    SeekCommit,
    Volume(f32),
    Tick,
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let engine = match Engine::new() {
            Ok(engine) => {
                engine.set_volume(0.9);
                Some(engine)
            }
            Err(error) => {
                eprintln!("{error}");
                None
            }
        };
        let app = Self {
            query: String::new(),
            results: Vec::new(),
            covers: HashMap::new(),
            queue: Vec::new(),
            index: None,
            searching: false,
            loading: false,
            playing: false,
            position: Duration::ZERO,
            duration: Duration::ZERO,
            dragging: false,
            drag: 0.0,
            volume: 0.9,
            status: String::new(),
            error: engine
                .as_ref()
                .map(|_| String::new())
                .unwrap_or_else(|| "GStreamer no arrancó. El audio no va a sonar.".into()),
            generation: 0,
            engine,
            mpris: mpris::Handle::spawn(),
            eigen_kib: memory::self_kib(),
            pear_kib: memory::pear_kib(),
            ticks: 0,
        };
        (app, Task::none())
    }

    fn title(&self) -> String {
        match self.current() {
            Some(track) if self.playing || self.loading => {
                format!("{} — {}", track.title, track.artist)
            }
            _ => "Eigen".into(),
        }
    }

    fn theme(&self) -> Theme {
        Theme::Dark
    }

    fn subscription(&self) -> Subscription<Message> {
        iced::time::every(Duration::from_millis(400)).map(|_| Message::Tick)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::QueryChanged(query) => {
                self.query = query;
                Task::none()
            }
            Message::Search => self.search(),
            Message::SearchFinished(result) => {
                self.searching = false;
                match result {
                    Ok(tracks) => {
                        self.status = if tracks.is_empty() {
                            "Sin resultados.".into()
                        } else {
                            String::new()
                        };
                        let thumbs = tracks
                            .iter()
                            .filter(|track| !track.thumbnail.is_empty())
                            .map(|track| {
                                let id = track.id.clone();
                                let url = track.thumbnail.clone();
                                Task::perform(youtube::thumbnail(url), move |bytes| {
                                    Message::Thumb { id, bytes }
                                })
                            })
                            .collect::<Vec<_>>();
                        self.results = tracks;
                        Task::batch(thumbs)
                    }
                    Err(error) => {
                        self.error = error;
                        self.status.clear();
                        Task::none()
                    }
                }
            }
            Message::Thumb { id, bytes } => {
                if let Some(bytes) = bytes {
                    self.covers.insert(id, image::Handle::from_bytes(bytes));
                }
                Task::none()
            }
            Message::Play(index) => {
                self.queue = self.results.clone();
                self.index = Some(index);
                self.prepare_current()
            }
            Message::Toggle => self.toggle(),
            Message::Next => self.next(),
            Message::Previous => self.previous(),
            Message::Prepared { generation, result } => self.prepared(generation, result),
            Message::Seek(ratio) => {
                self.dragging = true;
                self.drag = ratio;
                Task::none()
            }
            Message::SeekCommit => {
                self.dragging = false;
                self.seek_to_ratio(self.drag);
                Task::none()
            }
            Message::Volume(volume) => {
                self.volume = volume;
                if let Some(engine) = &self.engine {
                    engine.set_volume(f64::from(volume));
                }
                self.mpris.send(Feed::Volume(f64::from(volume)));
                Task::none()
            }
            Message::Tick => self.tick(),
        }
    }

    fn search(&mut self) -> Task<Message> {
        let query = self.query.trim().to_string();
        if query.is_empty() {
            self.error = "Escribe algo para buscar.".into();
            return Task::none();
        }
        self.error.clear();
        self.searching = true;
        self.status = "Buscando…".into();
        Task::perform(youtube::search(query), Message::SearchFinished)
    }

    fn handle_command(&mut self, command: Command) -> Task<Message> {
        match command {
            Command::Toggle => self.toggle(),
            Command::Play => {
                if !self.playing {
                    self.toggle()
                } else {
                    Task::none()
                }
            }
            Command::Pause => {
                self.pause();
                Task::none()
            }
            Command::Next => self.next(),
            Command::Previous => self.previous(),
            Command::Stop => {
                self.stop();
                Task::none()
            }
            Command::SeekBy(offset) => {
                let target = self.position.as_micros() as i64 + offset;
                self.seek_micros(target.max(0) as u64);
                Task::none()
            }
            Command::SeekTo(micros) => {
                self.seek_micros(micros.max(0) as u64);
                Task::none()
            }
            Command::Volume(volume) => {
                let volume = volume.clamp(0.0, 1.0) as f32;
                self.volume = volume;
                if let Some(engine) = &self.engine {
                    engine.set_volume(f64::from(volume));
                }
                Task::none()
            }
        }
    }

    fn toggle(&mut self) -> Task<Message> {
        if self.loading {
            return Task::none();
        }
        if self.playing {
            self.pause();
            return Task::none();
        }
        if self.engine.as_ref().is_some_and(Engine::is_paused) {
            if let Some(engine) = &self.engine {
                engine.resume();
            }
            self.playing = true;
            self.push_status();
            return Task::none();
        }
        if self.index.is_none() {
            if let Some(first) = self.results.first().map(|_| 0) {
                self.queue = self.results.clone();
                self.index = Some(first);
            }
        }
        self.prepare_current()
    }

    fn pause(&mut self) {
        if let Some(engine) = &self.engine {
            engine.pause();
        }
        self.playing = false;
        self.push_status();
    }

    fn stop(&mut self) {
        if let Some(engine) = &self.engine {
            engine.stop();
        }
        self.playing = false;
        self.position = Duration::ZERO;
        self.push_status();
    }

    fn next(&mut self) -> Task<Message> {
        let Some(index) = self.index else {
            return Task::none();
        };
        if index + 1 < self.queue.len() {
            self.index = Some(index + 1);
            self.prepare_current()
        } else {
            self.stop();
            Task::none()
        }
    }

    fn previous(&mut self) -> Task<Message> {
        if self.position.as_secs() >= 3 {
            self.seek_micros(0);
            return Task::none();
        }
        let Some(index) = self.index else {
            return Task::none();
        };
        if index > 0 {
            self.index = Some(index - 1);
            self.prepare_current()
        } else {
            self.seek_micros(0);
            Task::none()
        }
    }

    fn prepare_current(&mut self) -> Task<Message> {
        let Some(track) = self.current().cloned() else {
            return Task::none();
        };
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.loading = true;
        self.playing = false;
        self.position = Duration::ZERO;
        self.duration = track.length;
        self.error.clear();
        self.status = format!("Preparando «{}»…", track.title);
        if let Some(engine) = &self.engine {
            engine.stop();
        }
        self.push_track(&track);
        let id = track.id.clone();
        Task::perform(async move { youtube::prepare(&id).await }, move |result| {
            Message::Prepared { generation, result }
        })
    }

    fn prepared(&mut self, generation: u64, result: Result<PathBuf, String>) -> Task<Message> {
        if generation != self.generation {
            return Task::none();
        }
        self.loading = false;
        match result {
            Ok(path) => match self.engine.as_ref().map(|engine| engine.play_file(&path)) {
                Some(Ok(())) => {
                    self.playing = true;
                    self.status.clear();
                    self.push_status();
                }
                Some(Err(error)) => self.error = error,
                None => self.error = "No hay reproductor.".into(),
            },
            Err(error) => self.error = error,
        }
        Task::none()
    }

    fn tick(&mut self) -> Task<Message> {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks.is_multiple_of(5) {
            self.eigen_kib = memory::self_kib();
            self.pear_kib = memory::pear_kib();
        }

        let commands = self.mpris.poll();
        if !commands.is_empty() {
            let mut task = Task::none();
            for command in commands {
                task = Task::batch([task, self.handle_command(command)]);
            }
            return task;
        }

        let mut ended = false;
        if let Some(engine) = &self.engine {
            if let Some(position) = engine.position() {
                if !self.dragging {
                    self.position = position;
                }
            }
            if let Some(duration) = engine.duration() {
                if duration > Duration::from_secs(0) {
                    self.duration = duration;
                }
            }
            match engine.take_eos() {
                Ok(true) => ended = true,
                Ok(false) => {}
                Err(error) => self.error = error,
            }
        }
        if self.playing {
            self.mpris.send(Feed::Position {
                micros: self.position.as_micros() as i64,
                seeked: false,
            });
        }
        if ended {
            self.next()
        } else {
            Task::none()
        }
    }

    fn seek_to_ratio(&mut self, ratio: f32) {
        let micros = (self.duration.as_micros() as f64 * f64::from(ratio.clamp(0.0, 1.0))) as u64;
        self.seek_micros(micros);
    }

    fn seek_micros(&mut self, micros: u64) {
        let position = Duration::from_micros(micros);
        if let Some(engine) = &self.engine {
            engine.seek(position);
        }
        self.position = position;
        self.mpris.send(Feed::Position {
            micros: micros as i64,
            seeked: true,
        });
    }

    fn current(&self) -> Option<&Track> {
        self.index.and_then(|index| self.queue.get(index))
    }

    fn push_track(&self, track: &Track) {
        self.mpris.send(Feed::Track {
            id: track.id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            art: track.thumbnail.clone(),
            length_micros: track.length.as_micros() as i64,
        });
        self.push_status();
    }

    fn push_status(&self) {
        self.mpris.send(Feed::Status(self.playing));
    }

    fn view(&self) -> Element<'_, Message> {
        let header = row![
            column![
                text("Eigen").size(32),
                text("YouTube Music, sin Chromium").size(14).style(dim),
            ]
            .spacing(2)
            .width(Fill),
            column![
                text(format!("Eigen  {}", memory::format_mb(self.eigen_kib))).size(16),
                text(pear_line(self.pear_kib)).size(13).style(dim),
            ]
            .spacing(2)
            .align_x(Alignment::End),
        ]
        .align_y(Alignment::Center);

        let search = row![
            text_input("Busca una canción o un artista", &self.query)
                .on_input(Message::QueryChanged)
                .on_submit(Message::Search)
                .padding(12)
                .size(18)
                .width(Fill),
            button(if self.searching { "Buscando" } else { "Buscar" })
                .on_press(Message::Search)
                .padding(12),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let notice = if !self.error.is_empty() {
            text(&self.error).style(danger).size(14)
        } else if !self.status.is_empty() {
            text(&self.status).style(dim).size(14)
        } else {
            text(if self.results.is_empty() {
                "Busca algo. El audio se reproduce acá, no dentro de un navegador."
            } else {
                ""
            })
            .style(dim)
            .size(14)
        };

        let results: Element<_> = if self.results.is_empty() {
            container(text("")).height(Fill).into()
        } else {
            scrollable(
                column(
                    self.results
                        .iter()
                        .enumerate()
                        .map(|(index, track)| track_row(self, index, track)),
                )
                .spacing(4),
            )
            .height(Fill)
            .into()
        };

        column![header, search, notice, results, now_playing(self)]
            .spacing(14)
            .padding(18)
            .height(Fill)
            .into()
    }
}

fn track_row<'a>(app: &'a App, index: usize, track: &'a Track) -> Element<'a, Message> {
    let current = app.current().is_some_and(|playing| playing.id == track.id);
    let cover = cover_box(app.covers.get(&track.id), 46.0);
    let meta = meta_line(track);
    button(
        row![
            cover,
            column![text(&track.title).size(16), text(meta).size(13).style(dim)].spacing(2),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .width(Fill)
    .padding(8)
    .style(if current {
        button::primary
    } else {
        button::text
    })
    .on_press(Message::Play(index))
    .into()
}

fn now_playing(app: &App) -> Element<'_, Message> {
    let (title, artist, place) = match app.current() {
        Some(track) => {
            let place = match app.index {
                Some(index) => format!("{} de {}", index + 1, app.queue.len()),
                None => String::new(),
            };
            (track.title.as_str(), track.artist.as_str(), place)
        }
        None => (
            "Nada en reproducción",
            "Elige una canción de la lista",
            String::new(),
        ),
    };
    let cover = app.current().and_then(|track| app.covers.get(&track.id));
    let ratio = if app.duration.as_secs_f32() > 0.0 {
        app.position.as_secs_f32() / app.duration.as_secs_f32()
    } else {
        0.0
    };
    let shown = if app.dragging {
        app.drag
    } else {
        ratio.clamp(0.0, 1.0)
    };
    let play_label = if app.loading {
        "…"
    } else if app.playing {
        "Pausa"
    } else {
        "Play"
    };

    let body = row![
        cover_box(cover, 64.0),
        column![
            text(title).size(18),
            text(if place.is_empty() {
                artist.to_string()
            } else {
                format!("{artist}  ·  {place}")
            })
            .size(13)
            .style(dim),
            row![
                button("Anterior")
                    .on_press(Message::Previous)
                    .style(button::text),
                button(play_label)
                    .on_press(Message::Toggle)
                    .padding([8, 16]),
                button("Siguiente")
                    .on_press(Message::Next)
                    .style(button::text),
                text(format_clock(if app.dragging {
                    Duration::from_secs_f32(app.duration.as_secs_f32() * shown)
                } else {
                    app.position
                }))
                .size(13)
                .style(dim),
                slider(0.0..=1.0, shown, Message::Seek)
                    .step(0.001_f32)
                    .on_release(Message::SeekCommit)
                    .width(Fill),
                text(format_clock(app.duration)).size(13).style(dim),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(6)
        .width(Fill),
        column![
            text("Vol").size(12).style(dim),
            slider(0.0..=1.0, app.volume, Message::Volume)
                .step(0.01_f32)
                .width(90),
        ]
        .spacing(4)
        .align_x(Alignment::End),
    ]
    .spacing(14)
    .align_y(Alignment::Center);

    container(body).padding(14).style(bar).into()
}

fn cover_box(handle: Option<&image::Handle>, size: f32) -> Element<'_, Message> {
    match handle {
        Some(handle) => image(handle.clone()).width(size).height(size).into(),
        None => container(text(""))
            .width(size)
            .height(size)
            .style(cover_style)
            .into(),
    }
}

fn meta_line(track: &Track) -> String {
    let mut parts = Vec::new();
    if !track.artist.is_empty() {
        parts.push(track.artist.as_str());
    }
    if !track.album.is_empty() {
        parts.push(track.album.as_str());
    }
    if !track.duration_label.is_empty() {
        parts.push(track.duration_label.as_str());
    }
    parts.join(" · ")
}

fn pear_line(kib: u64) -> String {
    if kib == 0 {
        "Pear Desktop no está abierto".into()
    } else {
        format!("Pear Desktop  {}", memory::format_mb(kib))
    }
}

fn format_clock(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn dim(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(theme.palette().text.scale_alpha(0.62)),
    }
}

fn danger(_theme: &Theme) -> text::Style {
    text::Style {
        color: Some(Color::from_rgb(0.95, 0.45, 0.42)),
    }
}

fn bar(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(theme.extended_palette().background.weak.color.into()),
        border: Border {
            radius: 16.0.into(),
            width: 1.0,
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.06),
        },
        ..Default::default()
    }
}

fn cover_style(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(theme.extended_palette().background.strong.color.into()),
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}
