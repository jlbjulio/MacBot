//! Plays generated audio and records dictation from the default devices.
use rodio::Source;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{sync_channel, RecvTimeoutError},
    Arc,
};
use std::time::Duration;

#[derive(Default)]
pub struct Speaker {
    sink: Option<rodio::MixerDeviceSink>,
    player: Option<(String, rodio::Player)>,
}

impl Speaker {
    pub fn play(&mut self, key: String, bytes: Vec<u8>) -> Result<(), String> {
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
        self.player = Some((key, player));
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some((_, player)) = self.player.take() {
            player.stop();
        }
    }

    /// The key of the sound still playing, if any.
    pub fn playing(&self) -> Option<&str> {
        self.player.as_ref().filter(|(_, player)| !player.empty()).map(|(key, _)| key.as_str())
    }
}

/// Records from the default microphone until `stop` is set or two minutes pass; returns a mono 16-bit WAV.
pub fn record(stop: Arc<AtomicBool>) -> Result<Vec<u8>, String> {
    // The microphone iterator blocks while the device is silent, so it runs on its own thread and
    // this loop keeps checking `stop`. The reader ends at its next send once the receiver is gone.
    let (sender, receiver) = sync_channel::<Result<(u32, Vec<f32>), String>>(64);
    std::thread::spawn(move || {
        let unavailable = |e: &dyn std::fmt::Display| format!("Your microphone is unavailable: {e}");
        let microphone = match rodio::microphone::MicrophoneBuilder::new()
            .default_device()
            .map_err(|e| unavailable(&e))
            .and_then(|builder| builder.default_config().map_err(|e| unavailable(&e)))
            .and_then(|builder| builder.open_stream().map_err(|e| unavailable(&e)))
        {
            Ok(microphone) => microphone,
            Err(error) => {
                sender.send(Err(error)).ok();
                return;
            }
        };
        let channels = microphone.channels().get() as usize;
        let rate = microphone.sample_rate().get();
        let mut frame = Vec::with_capacity(channels);
        let mut chunk = Vec::new();
        for sample in microphone {
            frame.push(sample);
            if frame.len() == channels {
                chunk.push(frame.drain(..).sum::<f32>() / channels as f32);
                if chunk.len() >= rate as usize / 10 && sender.send(Ok((rate, std::mem::take(&mut chunk)))).is_err() {
                    return;
                }
            }
        }
    });
    let mut rate = 0;
    let mut samples = Vec::new();
    while !stop.load(Ordering::Acquire) && (rate == 0 || samples.len() < rate as usize * 120) {
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok((value, chunk))) => {
                rate = value;
                samples.extend(chunk);
            }
            Ok(Err(error)) => return Err(error),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    if rate == 0 {
        return Err("No sound reached MacBot from your microphone.".into());
    }
    samples.truncate(rate as usize * 120);
    wav(rate, &samples)
}

fn wav(rate: u32, samples: &[f32]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut writer = hound::WavWriter::new(std::io::Cursor::new(&mut bytes), spec).map_err(|e| e.to_string())?;
    for sample in samples {
        writer.write_sample((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).map_err(|e| e.to_string())?;
    }
    writer.finalize().map_err(|e| e.to_string())?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn two_minutes_of_48_khz_dictation_fits_the_upload_limit() {
        let bytes = super::wav(48_000, &vec![0.5; 48_000 * 120]).unwrap();
        assert!(bytes.len() < 20 * 1024 * 1024);
        let reader = hound::WavReader::new(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!((reader.spec().channels, reader.duration()), (1, 48_000 * 120));
    }
}
