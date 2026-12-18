//! Motor de reproducción de audio sobre GStreamer (`playbin` sin decodificación de vídeo).

pub mod cipher;
pub mod stream;

use std::path::Path;
use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::error::PlayerError;

pub struct AudioEngine {
    playbin: gst::Element,
}

impl AudioEngine {
    pub fn new() -> Result<Self, PlayerError> {
        gst::init().map_err(|e| PlayerError::Backend(format!("GStreamer no inició: {e}")))?;
        let playbin = gst::ElementFactory::make("playbin")
            .name("eigen")
            .build()
            .map_err(|e| PlayerError::Backend(format!("Falta playbin: {e}")))?;
        let video_sink = gst::ElementFactory::make("fakesink")
            .name("eigen-video-drop")
            .build()
            .map_err(|e| PlayerError::Backend(format!("Falta fakesink: {e}")))?;
        video_sink.set_property("sync", false);
        playbin.set_property("video-sink", &video_sink);
        audio_only(&playbin);
        Ok(Self { playbin })
    }

    pub fn play_file(&self, path: &Path) -> Result<(), PlayerError> {
        let uri = url::Url::from_file_path(path)
            .map_err(|_| PlayerError::Backend(format!("Ruta inválida: {}", path.display())))?
            .to_string();
        self.stop();
        self.playbin.set_property("uri", uri);
        self.playbin
            .set_state(gst::State::Playing)
            .map_err(|e| PlayerError::Backend(format!("No se pudo reproducir: {e}")))?;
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

    pub fn seek(&self, pos: Duration) {
        let _ = self.playbin.seek_simple(
            gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT,
            gst::ClockTime::from_nseconds(pos.as_nanos() as u64),
        );
    }

    pub fn set_volume(&self, vol: f64) {
        self.playbin.set_property("volume", vol.clamp(0.0, 1.0));
    }

    pub fn position(&self) -> Option<Duration> {
        self.playbin
            .query_position::<gst::ClockTime>()
            .map(|t| Duration::from_nanos(t.nseconds()))
    }

    pub fn duration(&self) -> Option<Duration> {
        self.playbin
            .query_duration::<gst::ClockTime>()
            .map(|t| Duration::from_nanos(t.nseconds()))
    }

    pub fn is_playing(&self) -> bool {
        self.playbin.current_state() == gst::State::Playing
    }

    pub fn is_paused(&self) -> bool {
        self.playbin.current_state() == gst::State::Paused
    }

    pub fn take_eos(&self) -> Result<bool, PlayerError> {
        let Some(bus) = self.playbin.bus() else {
            return Ok(false);
        };
        let mut ended = false;
        while let Some(msg) = bus.pop() {
            match msg.view() {
                gst::MessageView::Eos(..) => ended = true,
                gst::MessageView::Error(err) => {
                    return Err(PlayerError::Backend(err.error().to_string()));
                }
                _ => {}
            }
        }
        Ok(ended)
    }
}

fn audio_only(playbin: &gst::Element) {
    use gst::glib::translate::ToGlibPtrMut;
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
