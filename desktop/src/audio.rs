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

/// Whisper listens at 16 kHz; recording at that rate keeps two minutes near 4 MB on any microphone.
const RATE: u32 = 16_000;

/// Converts the device rate to `RATE`: averages the inputs of each output slot, or repeats an input below `RATE`.
struct Resampler {
    rate: u32,
    position: u32,
    sum: f32,
    count: u32,
}

impl Resampler {
    fn push(&mut self, sample: f32, out: &mut Vec<f32>) {
        self.sum += sample;
        self.count += 1;
        self.position += RATE;
        if self.position < self.rate {
            return;
        }
        let value = self.sum / self.count as f32;
        while self.position >= self.rate {
            self.position -= self.rate;
            out.push(value);
        }
        (self.sum, self.count) = (0.0, 0);
    }
}

/// Records from the default microphone until `stop` is set or two minutes pass; returns a 16 kHz mono 16-bit WAV.
pub fn record(stop: Arc<AtomicBool>) -> Result<Vec<u8>, String> {
    // The microphone iterator blocks while the device is silent, so it runs on its own thread and
    // this loop keeps checking `stop`. The reader ends at its next send once the receiver is gone.
    let (sender, receiver) = sync_channel::<Result<Vec<f32>, String>>(256);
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
        let mut resampler = Resampler { rate: microphone.sample_rate().get(), position: 0, sum: 0.0, count: 0 };
        let mut frame = Vec::with_capacity(channels);
        let mut chunk = Vec::new();
        for sample in microphone {
            frame.push(sample);
            if frame.len() < channels {
                continue;
            }
            // Mono, then 16 kHz; chunks of 20 ms keep what a Stop click cuts off inaudible.
            resampler.push(frame.drain(..).sum::<f32>() / channels as f32, &mut chunk);
            if chunk.len() >= RATE as usize / 50 && sender.send(Ok(std::mem::take(&mut chunk))).is_err() {
                return;
            }
        }
    });
    let limit = RATE as usize * 120;
    let mut heard = false;
    let mut samples = Vec::new();
    while !stop.load(Ordering::Acquire) && samples.len() < limit {
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok(chunk)) => {
                heard = true;
                samples.extend(chunk);
            }
            Ok(Err(error)) => return Err(error),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // Keep what was already captured when Stop was pressed.
    while let Ok(Ok(chunk)) = receiver.try_recv() {
        heard = true;
        samples.extend(chunk);
    }
    if !heard {
        return Err("No sound reached MacBot from your microphone.".into());
    }
    samples.truncate(limit);
    wav(&samples)
}

fn wav(samples: &[f32]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let spec = hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut writer = hound::WavWriter::new(std::io::Cursor::new(&mut bytes), spec).map_err(|e| e.to_string())?;
    for sample in samples {
        writer.write_sample((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).map_err(|e| e.to_string())?;
    }
    writer.finalize().map_err(|e| e.to_string())?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::{Resampler, RATE};

    fn resample(rate: u32, seconds: usize) -> Vec<f32> {
        let mut resampler = Resampler { rate, position: 0, sum: 0.0, count: 0 };
        let mut out = Vec::new();
        for _ in 0..rate as usize * seconds {
            resampler.push(0.5, &mut out);
        }
        out
    }

    #[test]
    fn any_microphone_rate_becomes_16_khz() {
        for rate in [8_000, 11_025, 16_000, 44_100, 48_000, 96_000, 192_000] {
            assert_eq!(resample(rate, 2).len(), RATE as usize * 2, "{rate} Hz");
        }
        assert!(resample(44_100, 1).iter().all(|value| (value - 0.5).abs() < 1e-6));
    }

    #[test]
    fn two_minutes_of_dictation_fits_the_upload_limit() {
        let bytes = super::wav(&resample(192_000, 120)).unwrap();
        assert!(bytes.len() < 20 * 1024 * 1024);
        let reader = hound::WavReader::new(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!((reader.spec().channels, reader.spec().sample_rate, reader.duration()), (1, RATE, RATE * 120));
    }
}
