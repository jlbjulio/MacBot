//! Plays generated audio and records dictation from the default devices.
use rodio::Source;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Default)]
pub struct Speaker {
    sink: Option<rodio::MixerDeviceSink>,
    player: Option<rodio::Player>,
}

impl Speaker {
    pub fn play(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        if self.sink.is_none() {
            let mut sink = rodio::DeviceSinkBuilder::open_default_sink()
                .map_err(|e| format!("Your speakers are unavailable: {e}"))?;
            sink.log_on_drop(false);
            self.sink = Some(sink);
        }
        self.stop();
        let source = rodio::Decoder::try_from(std::io::Cursor::new(bytes))
            .map_err(|e| format!("This audio could not be played: {e}"))?;
        let player = rodio::Player::connect_new(self.sink.as_ref().unwrap().mixer());
        player.append(source);
        self.player = Some(player);
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(player) = self.player.take() {
            player.stop();
        }
    }

    pub fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(|player| !player.empty())
    }
}

/// Records from the default microphone until `stop` is set or two minutes pass; returns a 16-bit WAV.
pub fn record(stop: Arc<AtomicBool>) -> Result<Vec<u8>, String> {
    let unavailable = |e: &dyn std::fmt::Display| format!("Your microphone is unavailable: {e}");
    let microphone = rodio::microphone::MicrophoneBuilder::new()
        .default_device()
        .map_err(|e| unavailable(&e))?
        .default_config()
        .map_err(|e| unavailable(&e))?
        .open_stream()
        .map_err(|e| unavailable(&e))?;
    let channels = microphone.channels().get();
    let rate = microphone.sample_rate().get();
    let limit = rate as usize * channels as usize * 120;
    let mut samples = Vec::with_capacity(rate as usize * channels as usize * 10);
    for sample in microphone {
        if stop.load(Ordering::Acquire) || samples.len() >= limit {
            break;
        }
        samples.push(sample);
    }
    let mut bytes = Vec::new();
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer =
        hound::WavWriter::new(std::io::Cursor::new(&mut bytes), spec).map_err(|e| e.to_string())?;
    for sample in samples {
        writer
            .write_sample((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
            .map_err(|e| e.to_string())?;
    }
    writer.finalize().map_err(|e| e.to_string())?;
    Ok(bytes)
}
