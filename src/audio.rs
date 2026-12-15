//! Audio output: a [`Synth`] running in a cpal stream.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};

use crate::synth::{Command, Shared, Synth};

/// The output stream is opened on first use, since browsers only allow audio
/// after the user has interacted with the page.
pub struct AudioOut {
    stream: Option<cpal::Stream>,
    sender: Option<Sender<Command>>,
    pub shared: Arc<Shared>,
    /// Why there is no sound, if opening the output failed.
    pub error: Option<String>,
}

impl Default for AudioOut {
    fn default() -> Self {
        Self {
            stream: None,
            sender: None,
            shared: Arc::new(Shared::default()),
            error: None,
        }
    }
}

impl AudioOut {
    pub fn send(&mut self, command: Command) {
        if self.stream.is_none() && self.error.is_none() {
            match open(Arc::clone(&self.shared)) {
                Ok((stream, sender)) => {
                    self.stream = Some(stream);
                    self.sender = Some(sender);
                }
                Err(err) => {
                    log::error!("No audio output: {err}");
                    self.error = Some(err);
                }
            }
        }
        if let Some(sender) = &self.sender {
            // The stream is gone if this fails; nothing useful to do about it.
            let _ignored = sender.send(command);
        }
    }

    pub fn is_playing(&self) -> bool {
        self.shared
            .active_voices
            .load(std::sync::atomic::Ordering::Relaxed)
            > 0
    }
}

fn open(shared: Arc<Shared>) -> Result<(cpal::Stream, Sender<Command>), String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| "no audio output device found".to_owned())?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let (sender, receiver) = channel();
    let synth = Synth::new(config.sample_rate as f32, shared);
    let channels = usize::from(config.channels);

    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, config, channels, synth, receiver),
        cpal::SampleFormat::I16 => build::<i16>(&device, config, channels, synth, receiver),
        cpal::SampleFormat::U16 => build::<u16>(&device, config, channels, synth, receiver),
        cpal::SampleFormat::I32 => build::<i32>(&device, config, channels, synth, receiver),
        cpal::SampleFormat::U8 => build::<u8>(&device, config, channels, synth, receiver),
        other => Err(format!("unsupported output sample format {other}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, sender))
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    mut synth: Synth,
    receiver: Receiver<Command>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let mut buffer: Vec<f32> = Vec::new();
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                while let Ok(command) = receiver.try_recv() {
                    synth.handle(command);
                }
                buffer.resize(out.len(), 0.0);
                synth.render(&mut buffer, channels);
                for (o, value) in out.iter_mut().zip(&buffer) {
                    *o = T::from_sample(*value);
                }
            },
            |err| log::warn!("Audio stream error: {err}"),
            None,
        )
        .map_err(|e| e.to_string())
}
