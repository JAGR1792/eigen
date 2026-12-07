//! Reproductor de un archivo local. GStreamer elige el decodificador.

use std::path::Path;
use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;

pub struct Engine {
    playbin: gst::Element,
}

impl Engine {
    pub fn new() -> Result<Self, String> {
        Self::build(false)
    }

    pub fn fakesink() -> Result<Self, String> {
        Self::build(true)
    }

    fn build(fake: bool) -> Result<Self, String> {
        gst::init().map_err(|error| format!("GStreamer no arrancó: {error}"))?;
        let playbin = gst::ElementFactory::make("playbin")
            .name("eigen")
            .build()
            .map_err(|error| format!("no hay playbin: {error}"))?;
        // El archivo también trae video. Esos frames se tiran para que no se abra otra ventana.
        let video = gst::ElementFactory::make("fakesink")
            .name("eigen-video")
            .build()
            .map_err(|error| format!("no hay fakesink: {error}"))?;
        video.set_property("sync", false);
        playbin.set_property("video-sink", &video);
        audio_only(&playbin);
        if fake {
            let sink = gst::ElementFactory::make("fakesink")
                .name("eigen-silent")
                .build()
                .map_err(|error| format!("no hay fakesink: {error}"))?;
            sink.set_property("sync", true);
            playbin.set_property("audio-sink", &sink);
        }
        Ok(Self { playbin })
    }

    pub fn play_file(&self, path: &Path) -> Result<(), String> {
        let uri = url::Url::from_file_path(path)
            .map_err(|_| format!("ruta inválida: {}", path.display()))?
            .to_string();
        self.stop();
        self.playbin.set_property("uri", uri);
        self.playbin
            .set_state(gst::State::Playing)
            .map_err(|error| format!("no se pudo reproducir: {error}"))?;
        Ok(())
    }

    pub fn pause(&self) {
        let _ = self.playbin.set_state(gst::State::Paused);
    }

    pub fn resume(&self) {
        let _ = self.playbin.set_state(gst::State::Playing);
    }

    pub fn stop(&self) {
        let _ = self.playbin.set_state(gst::State::Null);
    }

    pub fn seek(&self, position: Duration) {
        let _ = self.playbin.seek_simple(
            gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT,
            gst::ClockTime::from_nseconds(position.as_nanos() as u64),
        );
    }

    pub fn set_volume(&self, volume: f64) {
        self.playbin.set_property("volume", volume.clamp(0.0, 1.0));
    }

    pub fn position(&self) -> Option<Duration> {
        self.playbin
            .query_position::<gst::ClockTime>()
            .map(clock_to_duration)
    }

    pub fn duration(&self) -> Option<Duration> {
        self.playbin
            .query_duration::<gst::ClockTime>()
            .map(clock_to_duration)
    }

    pub fn is_playing(&self) -> bool {
        self.playbin.current_state() == gst::State::Playing
    }

    pub fn is_paused(&self) -> bool {
        self.playbin.current_state() == gst::State::Paused
    }

    /// `true` cuando el archivo llegó al final.
    pub fn take_eos(&self) -> Result<bool, String> {
        let Some(bus) = self.playbin.bus() else {
            return Ok(false);
        };
        let mut ended = false;
        while let Some(message) = bus.pop() {
            match message.view() {
                gst::MessageView::Eos(..) => ended = true,
                gst::MessageView::Error(error) => {
                    return Err(error.error().to_string());
                }
                _ => {}
            }
        }
        Ok(ended)
    }
}

fn audio_only(playbin: &gst::Element) {
    use gst::glib::translate::ToGlibPtrMut;

    // GstPlayFlags: audio (1 << 1) y soft-volume (1 << 4). Sin el flag de video
    // no se decodifica la imagen, que es lo que infla la RAM.
    const AUDIO_AND_VOLUME: u32 = 2 | 16;
    let Some(spec) = playbin.find_property("flags") else {
        return;
    };
    let mut value = gst::glib::Value::from_type(spec.value_type());
    unsafe {
        gst::glib::gobject_ffi::g_value_set_flags(value.to_glib_none_mut().0, AUDIO_AND_VOLUME);
    }
    playbin.set_property_from_value("flags", &value);
}

fn clock_to_duration(time: gst::ClockTime) -> Duration {
    Duration::from_nanos(time.nseconds())
}
