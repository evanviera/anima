//! Windows and macOS.

use super::microphone::Tape;
use super::Shared;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    Device, ErrorKind, FromSample, InputCallbackInfo, OutputCallbackInfo, Sample, SampleFormat, SizedSample, Stream,
    StreamConfig,
};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

fn open<T: SizedSample + FromSample<f32>>(
    shared: Arc<Shared>,
    device: &Device,
    config: StreamConfig,
    failed: Arc<Mutex<Option<String>>>,
) -> Result<Stream, cpal::Error> {
    let (channels, rate) = (config.channels.max(1) as usize, config.sample_rate);
    let mut buffer = Vec::new();
    let fill = move |data: &mut [T], info: &OutputCallbackInfo| {
        let t = info.timestamp();
        let delay = t.playback.duration_since(t.callback).as_secs_f64();
        buffer.resize(data.len() / channels, [0.0f32; 2]);
        shared.lock().fill(Instant::now(), delay, rate, &mut buffer);
        for (frame, s) in data.chunks_mut(channels).zip(&buffer) {
            match frame {
                [one] => *one = T::from_sample((s[0] + s[1]) * 0.5),
                [left, right, rest @ ..] => {
                    (*left, *right) = (T::from_sample(s[0]), T::from_sample(s[1]));
                    rest.fill(T::from_sample(0.0));
                }
                [] => {}
            }
        }
    };
    let error = move |e: cpal::Error| match e.kind() {
        ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied => log::debug!("sound output: {e}"),
        _ => *failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(e.to_string()),
    };
    device.build_output_stream(config, fill, error, None)
}

pub fn run(shared: &Arc<Shared>) -> Result<(), String> {
    let device = cpal::default_host().default_output_device().ok_or("there is no sound output")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let (format, config) = (config.sample_format(), StreamConfig::from(config));
    let failed = Arc::new(Mutex::new(None));
    let stream = match format {
        SampleFormat::F32 => open::<f32>(shared.clone(), &device, config, failed.clone()),
        SampleFormat::F64 => open::<f64>(shared.clone(), &device, config, failed.clone()),
        SampleFormat::I16 => open::<i16>(shared.clone(), &device, config, failed.clone()),
        SampleFormat::I32 => open::<i32>(shared.clone(), &device, config, failed.clone()),
        SampleFormat::U16 => open::<u16>(shared.clone(), &device, config, failed.clone()),
        SampleFormat::U8 => open::<u8>(shared.clone(), &device, config, failed.clone()),
        other => return Err(format!("the sound output wants {other}, which is not supported")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        if let Some(e) = failed.lock().unwrap_or_else(PoisonError::into_inner).take() {
            return Err(e);
        }
        if shared.lock().idle() {
            return Ok(());
        }
    }
}

fn open_input<T: SizedSample>(
    tape: Arc<Tape>,
    device: &Device,
    config: StreamConfig,
    failed: Arc<Mutex<Option<String>>>,
) -> Result<Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let (channels, rate) = (config.channels.max(1) as usize, config.sample_rate);
    let take = move |data: &[T], info: &InputCallbackInfo| {
        let t = info.timestamp();
        let now = Instant::now();
        let at = now.checked_sub(t.callback.duration_since(t.capture)).unwrap_or(now);
        let two = |f: &[T]| {
            let left = f32::from_sample(f[0]);
            [left, f.get(1).map_or(left, |v| f32::from_sample(*v))]
        };
        tape.add(at, rate, data.chunks_exact(channels).map(two));
    };
    let error = move |e: cpal::Error| match e.kind() {
        ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied => log::debug!("microphone: {e}"),
        _ => *failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(e.to_string()),
    };
    device.build_input_stream(config, take, error, None)
}

/// Records until the tape is done.
pub fn listen(tape: &Arc<Tape>) -> Result<(), String> {
    let device = cpal::default_host().default_input_device().ok_or("there is no microphone")?;
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let (format, config) = (config.sample_format(), StreamConfig::from(config));
    let failed = Arc::new(Mutex::new(None));
    let stream = match format {
        SampleFormat::F32 => open_input::<f32>(tape.clone(), &device, config, failed.clone()),
        SampleFormat::F64 => open_input::<f64>(tape.clone(), &device, config, failed.clone()),
        SampleFormat::I16 => open_input::<i16>(tape.clone(), &device, config, failed.clone()),
        SampleFormat::I32 => open_input::<i32>(tape.clone(), &device, config, failed.clone()),
        SampleFormat::U16 => open_input::<u16>(tape.clone(), &device, config, failed.clone()),
        SampleFormat::U8 => open_input::<u8>(tape.clone(), &device, config, failed.clone()),
        other => return Err(format!("the microphone gives {other}, which is not supported")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    while !tape.done() {
        std::thread::sleep(Duration::from_millis(20));
        if let Some(e) = failed.lock().unwrap_or_else(PoisonError::into_inner).take() {
            return Err(e);
        }
    }
    Ok(())
}
