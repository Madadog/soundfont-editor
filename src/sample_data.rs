//! Sample storage that is cheap to clone and converts lazily between PCM and
//! Ogg Vorbis.
//!
//! Opening an SF3 keeps the compressed streams as they are and only decodes a
//! sample when it is looked at or played. Saving an SF3 passes untouched streams
//! straight through, so nothing is ever re-encoded (and degraded) needlessly.

use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};

use crate::codec;

/// Decoded mono audio.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pcm {
    /// The upper 16 bits of every frame.
    pub data: Vec<i16>,
    /// The lowest 8 bits of 24 bit audio, if there are any.
    pub lsb: Option<Vec<u8>>,
}

impl Pcm {
    pub fn new(data: Vec<i16>) -> Self {
        Self { data, lsb: None }
    }

    /// Build from samples in 24 bit range. The low byte is only kept if it
    /// carries information.
    pub fn from_24bit(samples: &[i32]) -> Self {
        let data = samples.iter().map(|s| clamp24(*s).0).collect();
        let lsb = if samples.iter().any(|s| s & 0xff != 0) {
            Some(samples.iter().map(|s| clamp24(*s).1).collect())
        } else {
            None
        };
        Self { data, lsb }
    }
}

fn clamp24(sample: i32) -> (i16, u8) {
    let s = sample.clamp(-0x80_0000, 0x7f_ffff);
    ((s >> 8) as i16, (s & 0xff) as u8)
}

struct Inner {
    frames: usize,
    pcm: OnceLock<Pcm>,
    /// The Ogg Vorbis stream this sample was loaded from.
    source_ogg: Option<Arc<Vec<u8>>>,
    /// Our own encoding of `pcm`, with the quality (×10) it was made at.
    encoded: Mutex<Option<(i8, Arc<Vec<u8>>)>>,
}

/// The audio of one sample. Cloning is cheap and clones share their caches.
#[derive(Clone)]
pub struct SampleData(Arc<Inner>);

impl SampleData {
    pub fn from_pcm(pcm: Pcm) -> Self {
        let frames = pcm.data.len();
        let cell = OnceLock::new();
        cell.get_or_init(|| pcm);
        Self(Arc::new(Inner {
            frames,
            pcm: cell,
            source_ogg: None,
            encoded: Mutex::new(None),
        }))
    }

    pub fn from_i16(data: Vec<i16>) -> Self {
        Self::from_pcm(Pcm::new(data))
    }

    /// Wrap an Ogg Vorbis stream without decoding it (if its length can be
    /// told from the stream; otherwise it is decoded right away).
    pub fn from_ogg(ogg: Vec<u8>) -> Result<Self, String> {
        let pcm = OnceLock::new();
        let frames = match codec::ogg_frame_count(&ogg) {
            Some(frames) => frames,
            None => {
                let decoded = codec::decode_vorbis_mono(&ogg, None)?;
                let frames = decoded.len();
                pcm.get_or_init(|| Pcm::new(decoded));
                frames
            }
        };
        Ok(Self(Arc::new(Inner {
            frames,
            pcm,
            source_ogg: Some(Arc::new(ogg)),
            encoded: Mutex::new(None),
        })))
    }

    pub fn empty() -> Self {
        Self::from_i16(Vec::new())
    }

    /// A number that tells this audio apart from any other that is alive.
    /// Never 0.
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    /// Length in frames.
    pub fn frames(&self) -> usize {
        self.0.frames
    }

    /// Whether the PCM is available without decoding.
    pub fn is_decoded(&self) -> bool {
        self.0.pcm.get().is_some()
    }

    /// The compressed stream this sample came from, if it came from one.
    pub fn source_ogg(&self) -> Option<&Arc<Vec<u8>>> {
        self.0.source_ogg.as_ref()
    }

    /// The PCM audio, decoding it first if needed. A stream that fails to
    /// decode yields silence.
    pub fn pcm(&self) -> &Pcm {
        self.0.pcm.get_or_init(|| {
            let decoded = self
                .0
                .source_ogg
                .as_ref()
                .ok_or_else(|| "no audio data".to_owned())
                .and_then(|ogg| codec::decode_vorbis_mono(ogg, Some(self.0.frames)));
            match decoded {
                Ok(data) => Pcm::new(data),
                Err(err) => {
                    log::error!("Failed to decode sample: {err}");
                    Pcm::new(vec![0; self.0.frames])
                }
            }
        })
    }

    /// The audio as an Ogg Vorbis stream. The original stream is used if there
    /// is one, otherwise the PCM is encoded (and the result cached).
    /// `quality` goes from 0.0 to 1.0.
    pub fn ogg(&self, sample_rate: u32, quality: f32) -> Result<Arc<Vec<u8>>, String> {
        if let Some(ogg) = &self.0.source_ogg {
            return Ok(Arc::clone(ogg));
        }
        let key = (quality * 10.0).round() as i8;
        if let Ok(guard) = self.0.encoded.lock()
            && let Some((cached_key, ogg)) = guard.as_ref()
            && *cached_key == key
        {
            return Ok(Arc::clone(ogg));
        }
        let ogg = Arc::new(codec::encode_vorbis_mono(
            &self.pcm().data,
            sample_rate,
            f32::from(key) / 10.0,
        )?);
        if let Ok(mut guard) = self.0.encoded.lock() {
            *guard = Some((key, Arc::clone(&ogg)));
        }
        Ok(ogg)
    }

    /// Whether [`Self::ogg`] would return without encoding anything.
    pub fn has_ogg(&self, quality: f32) -> bool {
        let key = (quality * 10.0).round() as i8;
        self.0.source_ogg.is_some()
            || self
                .0
                .encoded
                .lock()
                .is_ok_and(|guard| guard.as_ref().is_some_and(|(k, _)| *k == key))
    }

    /// Approximate memory used, in bytes.
    pub fn memory(&self) -> usize {
        let pcm = self.0.pcm.get().map_or(0, |pcm| {
            pcm.data.len() * 2 + pcm.lsb.as_ref().map_or(0, Vec::len)
        });
        pcm + self.0.source_ogg.as_ref().map_or(0, |o| o.len())
    }
}

/// Two `SampleData` are equal when they are the same allocation. Sample audio
/// is never mutated in place, so this is what change detection (undo) wants.
impl PartialEq for SampleData {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for SampleData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SampleData")
            .field("frames", &self.0.frames)
            .field("decoded", &self.is_decoded())
            .field("compressed", &self.0.source_ogg.is_some())
            .finish()
    }
}
