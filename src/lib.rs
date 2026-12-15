//! A dirt simple SoundFont editor for SF2, SF3 and SFZ.

#![forbid(unsafe_code)]

pub mod app;
pub mod audio;
pub mod codec;
pub mod demo;
pub mod import;
pub mod model;
pub mod resolve;
pub mod riff;
pub mod sample_data;
pub mod sf2;
pub mod sfz;
pub mod synth;

pub use app::App;
