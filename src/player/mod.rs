//! Motor de reproducción de audio y vídeo sobre GStreamer (`playbin`)
//! con cadena DSP opcional: `scaletempo` → `equalizer-10bands` → `audiodynamic` → `level` → `spectrum`,
//! modo vídeo RGBA vía `appsink`, selector de dispositivo de salida y diagnóstico temprano.

pub mod cipher;
pub mod stream;

use std::cell::Cell;
use std::path::Path;
use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::error::PlayerError;

pub const EQ_FREQUENCIES: [&str; 10] = [
    "29Hz", "59Hz", "119Hz", "237Hz", "474Hz", "947Hz", "1.9kHz", "3.8kHz", "7.5kHz", "15kHz",
];

#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Default, Clone)]
pub struct BusEvents {
    pub eos: bool,
    pub spectrum: Option<Vec<f32>>,
    pub rms_db: Option<f64>,
    pub device_error: Option<String>,
}

pub fn volume_curve(linear: f64, exponential: bool) -> f64 {
    let v = linear.clamp(0.0, 1.0);
    if exponential {
        v.powf(2.2)
    } else {
        v
    }
}

/// Comprueba los plugins críticos de GStreamer al iniciar para ofrecer mensajes de ayuda claros.
pub fn diagnose_gstreamer() -> Vec<String> {
    if let Err(e) = gst::init() {
        return vec![format!("GStreamer no pudo iniciarse: {e}")];
    }
    let mut missing = Vec::new();
    for (factory, label) in [
        ("playbin", "gst-plugins-base (playbin)"),
        ("audioconvert", "gst-plugins-base (audioconvert)"),
        ("autoaudiosink", "gst-plugins-good (autoaudiosink)"),
    ] {
        if gst::ElementFactory::find(factory).is_none() {
            missing.push(label.to_string());
        }
    }
    let has_aac = gst::ElementFactory::find("avdec_aac").is_some()
        || gst::ElementFactory::find("faad").is_some();
    if !has_aac {
        missing.push("decodificador AAC (gst-libav / gstreamer1.0-libav)".to_string());
    }
    if gst::ElementFactory::find("opusdec").is_none() {
        missing.push("decodificador Opus (gst-plugins-base)".to_string());
    }
    missing
}

/// Enumera los dispositivos de salida de audio disponibles en el SO (`(id, nombre)`).
pub fn list_output_devices() -> Vec<(String, String)> {
    if gst::init().is_err() {
        return Vec::new();
    }
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Audio/Sink"), None);
    let Ok(()) = monitor.start() else {
        return Vec::new();
    };
    let devices: Vec<(String, String)> = monitor
        .devices()
        .into_iter()
        .map(|d| {
            let name = d.display_name().to_string();
            (name.clone(), name)
        })
        .collect();
    monitor.stop();
    devices
}

pub struct AudioEngine {
    playbin: gst::Element,
    equalizer: Option<gst::Element>,
    compressor: Option<gst::Element>,
    has_scaletempo: bool,
    fakesink: gst::Element,
    video_bin: Option<(gst::Bin, gst::Element)>,
    audio_chain: Option<gst::Bin>,
    playback_rate: Cell<f64>,
    video_enabled: Cell<bool>,
}

impl AudioEngine {
    pub fn new() -> Result<Self, PlayerError> {
        gst::init().map_err(|e| PlayerError::Backend(format!("GStreamer no inició: {e}")))?;
        let playbin = gst::ElementFactory::make("playbin")
            .name("eigen")
            .build()
            .map_err(|e| PlayerError::Backend(format!("Falta playbin: {e}")))?;
        let fakesink = gst::ElementFactory::make("fakesink")
            .name("eigen-video-drop")
            .build()
            .map_err(|e| PlayerError::Backend(format!("Falta fakesink: {e}")))?;
        fakesink.set_property("sync", false);
        playbin.set_property("video-sink", &fakesink);

        let video_bin = build_video_appsink_bin().ok();

        let (audio_chain, equalizer, compressor, has_scaletempo) = match build_audio_chain(None) {
            Ok((bin, eq, comp, st)) => {
                playbin.set_property("audio-sink", &bin);
                (Some(bin), eq, comp, st)
            }
            Err(_) => (None, None, None, false),
        };

        set_playbin_flags(&playbin, false);
        Ok(Self {
            playbin,
            equalizer,
            compressor,
            has_scaletempo,
            fakesink,
            video_bin,
            audio_chain,
            playback_rate: Cell::new(1.0),
            video_enabled: Cell::new(false),
        })
    }

    pub fn has_dsp(&self) -> (bool, bool, bool) {
        (
            self.equalizer.is_some(),
            self.compressor.is_some(),
            self.has_scaletempo,
        )
    }

    pub fn has_video_sink(&self) -> bool {
        self.video_bin.is_some()
    }

    pub fn set_video_enabled(&self, enabled: bool) {
        let want = enabled && self.video_bin.is_some();
        if self.video_enabled.get() == want {
            return;
        }
        self.video_enabled.set(want);
        if want {
            if let Some((ref vbin, _)) = self.video_bin {
                self.playbin.set_property("video-sink", vbin);
            }
        } else {
            self.playbin.set_property("video-sink", &self.fakesink);
        }
        set_playbin_flags(&self.playbin, want);
    }

    pub fn pull_video_frame(&self) -> Option<VideoFrame> {
        if !self.video_enabled.get() {
            return None;
        }
        let (_, ref appsink) = self.video_bin.as_ref()?;
        let sample = appsink.emit_by_name::<Option<gst::Sample>>("try-pull-sample", &[&0_u64])?;
        let caps = sample.caps()?;
        let s = caps.structure(0)?;
        let width = s.get::<i32>("width").ok()? as usize;
        let height = s.get::<i32>("height").ok()? as usize;
        if width == 0 || height == 0 {
            return None;
        }
        let buffer = sample.buffer()?;
        let map = buffer.map_readable().ok()?;
        let expected = width.checked_mul(height)?.checked_mul(4)?;
        if map.len() < expected {
            return None;
        }
        Some(VideoFrame {
            width,
            height,
            rgba: map.as_slice()[..expected].to_vec(),
        })
    }

    pub fn set_output_device(&mut self, device_display_name: Option<&str>) {
        let target = device_display_name.map(str::trim).filter(|s| !s.is_empty());
        let pos = self.position();
        let was_playing = self.is_playing();
        let uri: Option<String> = self.playbin.property("uri");

        self.stop();
        if let Ok((bin, eq, comp, st)) = build_audio_chain(target) {
            self.playbin.set_property("audio-sink", &bin);
            self.audio_chain = Some(bin);
            self.equalizer = eq;
            self.compressor = comp;
            self.has_scaletempo = st;
        }
        if let Some(u) = uri {
            if !u.is_empty() {
                self.playbin.set_property("uri", u);
                if was_playing {
                    let _ = self.playbin.set_state(gst::State::Playing);
                    if let Some(p) = pos {
                        let _ = self.seek(p);
                    }
                }
            }
        }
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

    pub fn seek(&self, pos: Duration) -> bool {
        let rate = self.playback_rate.get();
        let target = gst::ClockTime::from_nseconds(pos.as_nanos() as u64);
        if (rate - 1.0).abs() > 0.01 {
            self.playbin
                .seek(
                    rate,
                    gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                    gst::SeekType::Set,
                    target,
                    gst::SeekType::None,
                    gst::ClockTime::NONE,
                )
                .is_ok()
        } else {
            self.playbin
                .seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, target)
                .is_ok()
        }
    }

    pub fn set_playback_rate(&self, rate: f64) {
        let clamped = rate.clamp(0.5, 2.0);
        self.playback_rate.set(clamped);
        let state = self.playbin.current_state();
        if state == gst::State::Playing || state == gst::State::Paused {
            let pos = self.position().unwrap_or(Duration::ZERO);
            let target = gst::ClockTime::from_nseconds(pos.as_nanos() as u64);
            let _ = self.playbin.seek(
                clamped,
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::SeekType::Set,
                target,
                gst::SeekType::None,
                gst::ClockTime::NONE,
            );
        }
    }

    pub fn playback_rate(&self) -> f64 {
        self.playback_rate.get()
    }

    pub fn reapply_playback_rate(&self) {
        let rate = self.playback_rate.get();
        if (rate - 1.0).abs() > 0.01 {
            self.set_playback_rate(rate);
        }
    }

    pub fn apply_equalizer(&self, enabled: bool, bands: &[f64; 10]) {
        let Some(eq) = &self.equalizer else {
            return;
        };
        for (i, &gain) in bands.iter().enumerate() {
            let prop = format!("band{i}");
            let val = if enabled {
                gain.clamp(-12.0, 12.0)
            } else {
                0.0
            };
            eq.set_property(&prop, val);
        }
    }

    pub fn set_compressor(&self, enabled: bool) {
        let Some(comp) = &self.compressor else {
            return;
        };
        if enabled {
            comp.set_property("threshold", 0.45_f32);
            comp.set_property("ratio", 0.35_f32);
        } else {
            comp.set_property("threshold", 1.0_f32);
            comp.set_property("ratio", 1.0_f32);
        }
    }

    pub fn set_volume(&self, vol: f64) {
        self.playbin.set_property("volume", vol.clamp(0.0, 1.0));
    }

    pub fn set_volume_curved(&self, linear: f64, exponential: bool) {
        self.set_volume(volume_curve(linear, exponential));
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
        Ok(self.poll_bus()?.eos)
    }

    pub fn poll_bus(&self) -> Result<BusEvents, PlayerError> {
        let Some(bus) = self.playbin.bus() else {
            return Ok(BusEvents::default());
        };
        let mut out = BusEvents::default();
        while let Some(msg) = bus.pop() {
            match msg.view() {
                gst::MessageView::Eos(..) => out.eos = true,
                gst::MessageView::Error(err) => {
                    let msg_str = err.error().to_string();
                    let lower = msg_str.to_lowercase();
                    if lower.contains("device")
                        || lower.contains("sink")
                        || lower.contains("disconnected")
                        || lower.contains("pulse")
                        || lower.contains("pipewire")
                    {
                        out.device_error = Some(msg_str);
                    } else {
                        return Err(PlayerError::Backend(msg_str));
                    }
                }
                gst::MessageView::Element(elem) => {
                    if let Some(s) = elem.structure() {
                        match s.name().as_str() {
                            "spectrum" => {
                                if let Some(bins) = parse_spectrum_magnitude(s) {
                                    out.spectrum = Some(bins);
                                }
                            }
                            "level" => {
                                if let Some(rms) = parse_level_rms(s) {
                                    out.rms_db = Some(rms);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }
}

fn build_video_appsink_bin() -> Result<(gst::Bin, gst::Element), PlayerError> {
    let bin = gst::Bin::with_name("eigen-video-chain");
    let vconv = gst::ElementFactory::make("videoconvert")
        .name("eigen-vconv")
        .build()
        .map_err(|e| PlayerError::Backend(format!("Falta videoconvert: {e}")))?;
    let appsink = gst::ElementFactory::make("appsink")
        .name("eigen-video-sink")
        .build()
        .map_err(|e| PlayerError::Backend(format!("Falta appsink: {e}")))?;
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "RGBA")
        .build();
    appsink.set_property("caps", &caps);
    appsink.set_property("max-buffers", 1_u32);
    appsink.set_property("sync", true);
    appsink.set_property_from_str("leaky-type", "downstream");

    bin.add_many([&vconv, &appsink])
        .map_err(|e| PlayerError::Backend(format!("video bin add_many: {e}")))?;
    gst::Element::link_many([&vconv, &appsink])
        .map_err(|e| PlayerError::Backend(format!("video bin link: {e}")))?;

    let pad = vconv
        .static_pad("sink")
        .ok_or_else(|| PlayerError::Backend("Sin pad sink en videoconvert".into()))?;
    let ghost = gst::GhostPad::with_target(&pad)
        .map_err(|e| PlayerError::Backend(format!("video GhostPad: {e}")))?;
    let _ = ghost.set_active(true);
    bin.add_pad(&ghost)
        .map_err(|e| PlayerError::Backend(format!("video add_pad: {e}")))?;

    Ok((bin, appsink))
}

fn make_selected_sink(device_name: Option<&str>) -> Option<gst::Element> {
    let name = device_name?.trim();
    if name.is_empty() {
        return None;
    }
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Audio/Sink"), None);
    if monitor.start().is_err() {
        return None;
    }
    let found = monitor
        .devices()
        .into_iter()
        .find(|d| d.display_name().as_str() == name)
        .and_then(|d| d.create_element(Some("eigen-custom-sink")).ok());
    monitor.stop();
    found
}

fn build_audio_chain(
    device_name: Option<&str>,
) -> Result<(gst::Bin, Option<gst::Element>, Option<gst::Element>, bool), PlayerError> {
    let bin = gst::Bin::with_name("eigen-audio-chain");
    let conv_in = gst::ElementFactory::make("audioconvert")
        .name("eigen-conv-in")
        .build()
        .map_err(|e| PlayerError::Backend(format!("Falta audioconvert: {e}")))?;
    let resample = gst::ElementFactory::make("audioresample")
        .name("eigen-resample")
        .build()
        .map_err(|e| PlayerError::Backend(format!("Falta audioresample: {e}")))?;
    let conv_out = gst::ElementFactory::make("audioconvert")
        .name("eigen-conv-out")
        .build()
        .map_err(|e| PlayerError::Backend(format!("Falta audioconvert final: {e}")))?;
    let sink = make_selected_sink(device_name).unwrap_or_else(|| {
        gst::ElementFactory::make("autoaudiosink")
            .name("eigen-audiosink")
            .build()
            .expect("autoaudiosink")
    });

    let scaletempo = gst::ElementFactory::make("scaletempo")
        .name("eigen-scaletempo")
        .build()
        .ok();
    let has_scaletempo = scaletempo.is_some();

    let equalizer = gst::ElementFactory::make("equalizer-10bands")
        .name("eigen-eq")
        .build()
        .ok();

    let compressor = gst::ElementFactory::make("audiodynamic")
        .name("eigen-comp")
        .build()
        .ok();
    if let Some(ref c) = compressor {
        c.set_property_from_str("characteristics", "soft-knee");
        c.set_property_from_str("mode", "compressor");
        c.set_property("threshold", 1.0_f32);
        c.set_property("ratio", 1.0_f32);
    }

    let level = gst::ElementFactory::make("level")
        .name("eigen-level")
        .build()
        .ok();
    if let Some(ref l) = level {
        l.set_property("post-messages", true);
        l.set_property("interval", 200_000_000_u64);
    }

    let spectrum = gst::ElementFactory::make("spectrum")
        .name("eigen-spectrum")
        .build()
        .ok();
    if let Some(ref s) = spectrum {
        s.set_property("bands", 32_u32);
        s.set_property("threshold", -80_i32);
        s.set_property("interval", 50_000_000_u64);
        s.set_property("post-messages", true);
        s.set_property("message-magnitude", true);
    }

    let mut chain: Vec<&gst::Element> = vec![&conv_in, &resample];
    if let Some(ref st) = scaletempo {
        chain.push(st);
    }
    if let Some(ref eq) = equalizer {
        chain.push(eq);
    }
    if let Some(ref c) = compressor {
        chain.push(c);
    }
    if let Some(ref l) = level {
        chain.push(l);
    }
    if let Some(ref s) = spectrum {
        chain.push(s);
    }
    chain.push(&conv_out);
    chain.push(&sink);

    bin.add_many(&chain)
        .map_err(|e| PlayerError::Backend(format!("Error armando bin DSP: {e}")))?;
    gst::Element::link_many(&chain)
        .map_err(|e| PlayerError::Backend(format!("Error enlazando cadena DSP: {e}")))?;

    let pad = conv_in
        .static_pad("sink")
        .ok_or_else(|| PlayerError::Backend("Sin pad sink en audioconvert".into()))?;
    let ghost = gst::GhostPad::with_target(&pad)
        .map_err(|e| PlayerError::Backend(format!("GhostPad falló: {e}")))?;
    ghost.set_active(true).ok();
    bin.add_pad(&ghost)
        .map_err(|e| PlayerError::Backend(format!("add_pad falló: {e}")))?;

    Ok((bin, equalizer, compressor, has_scaletempo))
}

fn parse_spectrum_magnitude(s: &gst::StructureRef) -> Option<Vec<f32>> {
    let list = s.get::<gst::List>("magnitude").ok()?;
    let mut out = Vec::with_capacity(list.len());
    for v in list.iter() {
        let db = v.get::<f32>().ok().unwrap_or(-80.0);
        let norm = ((db + 80.0) / 80.0).clamp(0.0, 1.0);
        out.push(norm);
    }
    Some(out)
}

fn parse_level_rms(s: &gst::StructureRef) -> Option<f64> {
    let arr = s.get::<gst::glib::ValueArray>("rms").ok()?;
    if arr.is_empty() {
        return None;
    }
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    for v in arr.iter() {
        if let Ok(db) = v.get::<f64>() {
            if db.is_finite() {
                sum += db;
                count += 1;
            }
        }
    }
    (count > 0).then(|| sum / count as f64)
}

fn set_playbin_flags(playbin: &gst::Element, video: bool) {
    use gst::glib::translate::ToGlibPtrMut;
    // GST_PLAY_FLAG_VIDEO = 1, AUDIO = 2, SOFT_VOLUME = 16
    let flags: u32 = if video { 1 | 2 | 16 } else { 2 | 16 };
    let Some(spec) = playbin.find_property("flags") else {
        return;
    };
    let mut value = gst::glib::Value::from_type(spec.value_type());
    unsafe {
        gst::glib::gobject_ffi::g_value_set_flags(value.to_glib_none_mut().0, flags);
    }
    playbin.set_property_from_value("flags", &value);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_curve_monotonic_and_bounded() {
        assert_eq!(volume_curve(-0.5, true), 0.0);
        assert_eq!(volume_curve(1.5, true), 1.0);
        assert_eq!(volume_curve(0.5, false), 0.5);
        assert!(volume_curve(0.5, true) < 0.5);
        assert!(volume_curve(0.2, true) < volume_curve(0.7, true));
    }

    #[test]
    fn audio_engine_initializes_and_accepts_dsp_controls() {
        let eng = AudioEngine::new().expect("AudioEngine DSP debe iniciar");
        eng.apply_equalizer(true, &[2.0, 1.0, 0.0, -1.0, 0.0, 1.0, 2.0, 1.5, 0.5, 0.0]);
        eng.set_compressor(true);
        eng.set_compressor(false);
        eng.set_playback_rate(1.25);
        assert!((eng.playback_rate() - 1.25).abs() < 1e-6);
        eng.set_volume_curved(0.7, true);
        eng.set_video_enabled(true);
        assert!(eng.pull_video_frame().is_none());
        eng.set_video_enabled(false);
        let events = eng.poll_bus().expect("poll_bus");
        assert!(!events.eos);
    }

    #[test]
    fn gstreamer_diagnostic_runs_cleanly() {
        let missing = diagnose_gstreamer();
        assert!(missing.is_empty() || !missing[0].is_empty());
    }
}
