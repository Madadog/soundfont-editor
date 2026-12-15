//! A dirt simple SoundFont editor for SF2, SF3 and SFZ.

#![forbid(unsafe_code)]

pub mod audio;
pub mod codec;
pub mod demo;
pub mod model;
pub mod resolve;
pub mod riff;
pub mod sample_data;
pub mod sf2;
pub mod sfz;
pub mod synth;
pub mod import;
pub mod app;

pub use app::App;
