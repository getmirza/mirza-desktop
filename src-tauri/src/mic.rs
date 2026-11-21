//! The microphone: the default input device, converted to 16 kHz mono PCM s16le.
//!
//! The audio stream lives on its own thread (it cannot move between threads on every
//! platform). Dropping [`Mic`] stops the stream and closes the audio channel, which
//! tells the dictation that the user stopped.

use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};
use mirza_desktop_core::audio::{i16_to_f32, u16_to_f32, MonoResampler};
use mirza_desktop_core::protocol::SAMPLE_RATE;
use tokio::sync::mpsc::UnboundedSender;

pub struct Mic {
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
    /// What the device gives, for the log.
    pub device_rate: u32,
    pub device_channels: u16,
}

impl Drop for Mic {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// How long the device may take to start.
const START_TIMEOUT: Duration = Duration::from_secs(5);

impl Mic {
    /// Starts capturing. `audio` gets PCM blocks; `on_error` gets a technical detail
    /// when the device fails later (it is unplugged), after which the capture stops.
    pub fn start(
        audio: UnboundedSender<Vec<u8>>,
        on_error: impl Fn(String) + Send + 'static,
    ) -> Result<Mic, String> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (ready, started) = mpsc::channel::<Result<(u32, u16), String>>();
        let stop_on_error = stop.clone();
        let thread = thread::Builder::new()
            .name("mirza-mic".into())
            .spawn(move || {
                let stream = match open(audio, on_error, stop_on_error) {
                    Ok((stream, rate, channels)) => {
                        let _ = ready.send(Ok((rate, channels)));
                        stream
                    }
                    Err(detail) => {
                        let _ = ready.send(Err(detail));
                        return;
                    }
                };
                // Until the user stops, the device fails, or the Mic is gone.
                let _ = stopped.recv();
                drop(stream);
            })
            .map_err(|e| e.to_string())?;
        match started.recv_timeout(START_TIMEOUT) {
            Ok(Ok((device_rate, device_channels))) => Ok(Mic {
                stop,
                thread: Some(thread),
                device_rate,
                device_channels,
            }),
            Ok(Err(detail)) => Err(detail),
            Err(_) => {
                let _ = stop.send(());
                Err("the microphone did not start in time".to_string())
            }
        }
    }
}

fn open(
    audio: UnboundedSender<Vec<u8>>,
    on_error: impl Fn(String) + Send + 'static,
    stop: mpsc::Sender<()>,
) -> Result<(cpal::Stream, u32, u16), String> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or_else(|| "no input device".to_string())?;
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let rate = supported.sample_rate().0;
    let channels = supported.channels();
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();

    let mut resampler = MonoResampler::new(rate, channels, SAMPLE_RATE);
    let mut send = move |samples: &[f32]| {
        let mut pcm = Vec::with_capacity(samples.len());
        resampler.push(samples, &mut pcm);
        if !pcm.is_empty() {
            let _ = audio.send(pcm);
        }
    };
    let failed = move |error: cpal::StreamError| {
        on_error(error.to_string());
        let _ = stop.send(());
    };
    let stream = match format {
        SampleFormat::F32 => {
            device.build_input_stream(&config, move |data: &[f32], _: &_| send(data), failed, None)
        }
        SampleFormat::I16 => device.build_input_stream(
            &config,
            move |data: &[i16], _: &_| send(&i16_to_f32(data)),
            failed,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            &config,
            move |data: &[u16], _: &_| send(&u16_to_f32(data)),
            failed,
            None,
        ),
        other => return Err(format!("unsupported sample format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, rate, channels))
}
