use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};

const TARGET_SAMPLE_RATE: u32 = 16_000;

/// The loudness of the latest audio, as the bits of an `f32`.
static LEVEL: AtomicU32 = AtomicU32::new(0);

/// How loud the microphone is right now, from 0 to 1.
pub fn level() -> f32 {
    f32::from_bits(LEVEL.load(Ordering::Relaxed))
}

/// Speech is far quieter than full scale, so quiet sounds are lifted.
fn loudness(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let power = samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32;
    ((power.sqrt() - 0.002).max(0.0) * 8.0).sqrt().min(1.0)
}

struct RecordingSession {
    _stream: Stream,
    samples: Arc<Mutex<Vec<f32>>>,
    sample_rate: u32,
}

thread_local! {
    static SESSION: RefCell<Option<RecordingSession>> = const { RefCell::new(None) };
}

pub fn start_recording() -> Result<(), String> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| "No microphone was found.".to_string())?;
    let supported = device
        .default_input_config()
        .map_err(|error| format!("Could not read the microphone settings: {error}"))?;
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let sample_rate = config.sample_rate;
    let channels = usize::from(config.channels);
    let samples = Arc::new(Mutex::new(Vec::with_capacity(sample_rate as usize * 30)));
    let captured = Arc::clone(&samples);
    // Drivers differ in the format they prefer, so accept every PCM format.
    let stream = match sample_format {
        SampleFormat::F32 => open_stream::<f32>(&device, config, captured, channels),
        SampleFormat::F64 => open_stream::<f64>(&device, config, captured, channels),
        SampleFormat::I8 => open_stream::<i8>(&device, config, captured, channels),
        SampleFormat::I16 => open_stream::<i16>(&device, config, captured, channels),
        SampleFormat::I24 => open_stream::<cpal::I24>(&device, config, captured, channels),
        SampleFormat::I32 => open_stream::<i32>(&device, config, captured, channels),
        SampleFormat::U8 => open_stream::<u8>(&device, config, captured, channels),
        SampleFormat::U16 => open_stream::<u16>(&device, config, captured, channels),
        SampleFormat::U32 => open_stream::<u32>(&device, config, captured, channels),
        other => {
            return Err(format!(
                "The microphone sample format {other:?} is not supported."
            ));
        }
    }
    .map_err(|error| format!("Could not open the microphone: {error}"))?;

    stream
        .play()
        .map_err(|error| format!("Could not start the microphone: {error}"))?;
    SESSION.with(|slot| {
        *slot.borrow_mut() = Some(RecordingSession {
            _stream: stream,
            samples,
            sample_rate,
        });
    });
    Ok(())
}

pub fn stop_recording() -> Result<Vec<f32>, String> {
    let session = SESSION
        .with(|slot| slot.borrow_mut().take())
        .ok_or_else(|| "No recording is active.".to_string())?;
    let RecordingSession {
        _stream,
        samples,
        sample_rate,
    } = session;
    drop(_stream);
    LEVEL.store(0, Ordering::Relaxed);
    // Some drivers release the callback a moment after the stream is dropped.
    // Take the samples instead of requiring sole ownership, which would lose
    // the whole recording.
    let samples = std::mem::take(
        &mut *samples
            .lock()
            .map_err(|_| "The recorded audio could not be read.".to_string())?,
    );
    Ok(resample_linear(&samples, sample_rate, TARGET_SAMPLE_RATE))
}

fn open_stream<T>(
    device: &Device,
    config: StreamConfig,
    output: Arc<Mutex<Vec<f32>>>,
    channels: usize,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    device.build_input_stream(
        config,
        move |data: &[T], _| append_mono(&output, data, channels),
        |error| eprintln!("microphone stream error: {error}"),
        None,
    )
}

/// Averages interleaved frames into one normalized channel.
fn append_mono<T>(output: &Mutex<Vec<f32>>, input: &[T], channels: usize)
where
    T: Copy,
    f32: FromSample<T>,
{
    if let Ok(mut output) = output.lock() {
        let start = output.len();
        output.extend(input.chunks(channels).map(|frame| {
            let sum: f32 = frame.iter().map(|&sample| f32::from_sample_(sample)).sum();
            sum / channels as f32
        }));
        LEVEL.store(loudness(&output[start..]).to_bits(), Ordering::Relaxed);
    }
}

fn resample_linear(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if input.is_empty() || from_rate == to_rate {
        return input.to_vec();
    }
    let output_len = input.len() * to_rate as usize / from_rate as usize;
    let ratio = from_rate as f64 / to_rate as f64;
    (0..output_len)
        .map(|index| {
            let position = index as f64 * ratio;
            let left = position.floor() as usize;
            let right = (left + 1).min(input.len() - 1);
            let fraction = (position - left as f64) as f32;
            input[left] + (input[right] - input[left]) * fraction
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sample_format_is_normalized_and_mixed_to_mono() {
        fn mono<T: Copy>(input: &[T]) -> Vec<f32>
        where
            f32: FromSample<T>,
        {
            let output = Mutex::new(Vec::new());
            append_mono(&output, input, 2);
            output.into_inner().unwrap()
        }
        let expected = [0.5, 0.0];
        assert_eq!(mono(&[1.0_f32, 0.0, -0.5, 0.5]), expected);
        assert_eq!(mono(&[0_i16, i16::MIN, 0, 0]), [-0.5, 0.0]);
        assert_eq!(mono(&[0_i32, i32::MIN, 0, 0]), [-0.5, 0.0]);
        assert_eq!(mono(&[1_u16 << 15, 0, 1 << 15, 1 << 15]), [-0.5, 0.0]);
        assert_eq!(mono(&[128_u8, 0, 128, 128]), [-0.5, 0.0]);
    }

    #[test]
    fn resampling_preserves_duration() {
        let input = vec![0.25; 48_000];
        let output = resample_linear(&input, 48_000, 16_000);
        assert_eq!(output.len(), 16_000);
        assert!(
            output
                .iter()
                .all(|sample| (*sample - 0.25).abs() < f32::EPSILON)
        );
    }
}
