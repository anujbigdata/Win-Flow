//! WASAPI microphone capture wrapper using Rune's `AudioInputStream`.

use std::fmt;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use rune::{AudioInputConfig, AudioInputDevice, AudioInputError, AudioInputFeeder, AudioInputStream};
use serde::{Deserialize, Serialize};

use crate::meter::AudioMeter;
use crate::resample::to_16k_mono;

/// Snapshot of an available Windows audio input device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub channels: u16,
    pub sample_rate: u32,
}

impl From<&AudioInputDevice> for AudioDeviceInfo {
    fn from(dev: &AudioInputDevice) -> Self {
        Self {
            id: dev.id().to_owned(),
            name: dev.name().to_owned(),
            is_default: dev.is_default(),
            channels: dev.channels(),
            sample_rate: dev.sample_rate(),
        }
    }
}

/// Errors emitted while opening or managing microphone capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioCaptureError {
    NoDevice,
    PermissionDenied(String),
    OpenFailed(String),
}

impl fmt::Display for AudioCaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDevice => f.write_str("No audio input device found"),
            Self::PermissionDenied(msg) => write!(f, "Microphone permission denied: {msg}"),
            Self::OpenFailed(msg) => write!(f, "Could not open microphone: {msg}"),
        }
    }
}

impl std::error::Error for AudioCaptureError {}

impl From<AudioInputError> for AudioCaptureError {
    fn from(err: AudioInputError) -> Self {
        match err {
            AudioInputError::DeviceNotFound(_) => Self::NoDevice,
            AudioInputError::PermissionDenied(msg) => Self::PermissionDenied(msg),
            other => Self::OpenFailed(other.to_string()),
        }
    }
}

/// Lists active Windows microphone devices via Rune's WASAPI enumerator.
pub fn list_capture_devices() -> Vec<AudioDeviceInfo> {
    rune::list_audio_input_devices()
        .iter()
        .map(AudioDeviceInfo::from)
        .collect()
}

/// Live microphone capture session streaming 16 kHz mono PCM chunks to TinyASR and updating
/// a lock-free [`AudioMeter`] for the HUD waveform.
pub struct CaptureSession {
    stream: AudioInputStream,
    meter: Arc<AudioMeter>,
}

impl CaptureSession {
    /// Opens the requested (or system default) microphone, preferring native 16 kHz mono via
    /// WASAPI and transparently falling back to the device's mix format + software resampling.
    pub fn start(
        device_id: Option<&str>,
        chunk_tx: Sender<Vec<f32>>,
        meter: Arc<AudioMeter>,
    ) -> Result<Self, AudioCaptureError> {
        let primary_cfg = build_config(
            device_id,
            tinyasr::SAMPLE_RATE,
            1,
            chunk_tx.clone(),
            Arc::clone(&meter),
        );
        match AudioInputStream::open(primary_cfg) {
            Ok(stream) => Ok(Self { stream, meter }),
            Err(AudioInputError::OpenFailed(_) | AudioInputError::DeviceNotFound(_)) => {
                // Retry at the endpoint's native mix rate & channels, falling back to the
                // system default microphone if a previously selected device is disconnected.
                let devices = list_capture_devices();
                let target = device_id
                    .and_then(|id| devices.iter().find(|d| d.id == id))
                    .or_else(|| devices.iter().find(|d| d.is_default))
                    .or_else(|| devices.first())
                    .ok_or(AudioCaptureError::NoDevice)?;
                let fallback_rate = target.sample_rate.max(8_000);
                let fallback_channels = target.channels.clamp(1, 8);
                let fallback_cfg = build_config(
                    Some(&target.id),
                    fallback_rate,
                    fallback_channels,
                    chunk_tx,
                    Arc::clone(&meter),
                );
                let stream = AudioInputStream::open(fallback_cfg)?;
                Ok(Self { stream, meter })
            }
            Err(err) => Err(err.into()),
        }
    }

    /// Starts a deterministic synthetic stream for automated testing without hardware mics.
    pub fn start_synthetic(
        sample_rate: u32,
        channels: u16,
        chunk_tx: Sender<Vec<f32>>,
        meter: Arc<AudioMeter>,
    ) -> Result<(Self, AudioInputFeeder), AudioCaptureError> {
        let cfg = build_config(None, sample_rate, channels, chunk_tx, Arc::clone(&meter));
        let (stream, feeder) = AudioInputStream::open_synthetic(cfg)?;
        Ok((Self { stream, meter }, feeder))
    }

    pub fn is_running(&self) -> bool {
        self.stream.is_running()
    }

    /// Stops capture and resets meter levels cleanly.
    pub fn stop(self) {
        self.stream.stop();
        self.meter.reset();
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        self.stream.stop();
        self.meter.reset();
    }
}

fn build_config(
    device_id: Option<&str>,
    sample_rate: u32,
    channels: u16,
    chunk_tx: Sender<Vec<f32>>,
    meter: Arc<AudioMeter>,
) -> AudioInputConfig {
    let mut cfg = AudioInputConfig::new(sample_rate, channels)
        .buffer_duration(Duration::from_millis(500))
        .on_samples(move |interleaved| {
            let mono_16k = to_16k_mono(interleaved, sample_rate, channels);
            if mono_16k.is_empty() {
                return;
            }
            meter.update_from_mono(&mono_16k);
            let _ = chunk_tx.send(mono_16k);
        });
    if let Some(id) = device_id
        && !id.trim().is_empty()
    {
        cfg = cfg.device_id(id);
    }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn synthetic_capture_resamples_updates_meter_and_forwards_chunks() {
        let (tx, rx) = mpsc::channel();
        let meter = Arc::new(AudioMeter::new());
        let (session, feeder) =
            CaptureSession::start_synthetic(48_000, 2, tx, Arc::clone(&meter)).expect("open synthetic");

        // Feed 20 ms @ 48 kHz stereo (960 frames * 2 channels).
        let stereo: Vec<f32> = (0..960)
            .flat_map(|i| {
                let v = (i as f32 * 0.08).sin() * 0.35;
                [v, v]
            })
            .collect();
        assert_eq!(feeder.push_samples(&stereo), stereo.len());

        let chunk = rx.recv_timeout(Duration::from_secs(1)).expect("receive chunk");
        assert_eq!(chunk.len(), 320); // 20 ms @ 16 kHz mono
        assert!(meter.rms() > 0.05);

        session.stop();
        assert_eq!(meter.rms(), 0.0);
    }
}
