//! Spectrograms of samples: frequency (up, logarithmic) over time (across).

use egui::{Color32, ColorImage};

/// The transform length. Windows shorter than this are padded with silence,
/// which makes the frequency axis smoother.
const FFT_SIZE: usize = 2048;
/// The quietest level shown, in decibels below full scale.
const FLOOR_DB: f32 = 96.0;
/// The lowest frequency shown.
pub const MIN_HZ: f32 = 30.0;

/// An in-place radix-2 FFT. The length must be a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    // Bit reversal.
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -std::f32::consts::TAU / len as f32;
        let (step_re, step_im) = (angle.cos(), angle.sin());
        for start in (0..n).step_by(len) {
            let (mut w_re, mut w_im) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let t_re = re[b] * w_re - im[b] * w_im;
                let t_im = re[b] * w_im + im[b] * w_re;
                re[b] = re[a] - t_re;
                im[b] = im[a] - t_im;
                re[a] += t_re;
                im[a] += t_im;
                (w_re, w_im) = (
                    w_re * step_re - w_im * step_im,
                    w_re * step_im + w_im * step_re,
                );
            }
        }
        len <<= 1;
    }
}

/// Black through purple, red and orange to pale yellow, for `t` in 0..=1.
fn heat(t: f32) -> Color32 {
    const STOPS: [[f32; 3]; 6] = [
        [0.0, 0.0, 4.0],
        [40.0, 11.0, 84.0],
        [120.0, 28.0, 109.0],
        [202.0, 62.0, 80.0],
        [249.0, 142.0, 9.0],
        [252.0, 255.0, 164.0],
    ];
    let t = t.clamp(0.0, 1.0) * (STOPS.len() - 1) as f32;
    let index = (t as usize).min(STOPS.len() - 2);
    let mix = t - index as f32;
    let channel =
        |c: usize| (STOPS[index][c] + (STOPS[index + 1][c] - STOPS[index][c]) * mix) as u8;
    Color32::from_rgb(channel(0), channel(1), channel(2))
}

/// The frequency shown at height `t` (0 at the bottom, 1 at the top).
pub fn frequency_at(t: f32, sample_rate: u32) -> f32 {
    let top = (sample_rate as f32 / 2.0).max(MIN_HZ * 2.0);
    MIN_HZ * (top / MIN_HZ).powf(t.clamp(0.0, 1.0))
}

/// Where a frequency is shown: 0 at the bottom, 1 at the top.
pub fn height_of(hz: f32, sample_rate: u32) -> f32 {
    let top = (sample_rate as f32 / 2.0).max(MIN_HZ * 2.0);
    (hz.max(1.0) / MIN_HZ).ln() / (top / MIN_HZ).ln()
}

/// Render frames `from..to` of `pcm` as an image of `columns` by `rows`.
pub fn render(
    pcm: &[i16],
    sample_rate: u32,
    from: f64,
    to: f64,
    columns: usize,
    rows: usize,
) -> ColorImage {
    let (columns, rows) = (columns.max(1), rows.max(1));
    let mut pixels = vec![heat(0.0); columns * rows];
    let span = (to - from).max(1.0);

    // A short window when zoomed in, for detail in time; a long one when
    // zoomed out, for detail in frequency.
    let window_len = ((span / 12.0) as usize)
        .next_power_of_two()
        .clamp(128, FFT_SIZE);
    let window: Vec<f32> = (0..window_len)
        .map(|i| {
            let phase = std::f32::consts::TAU * i as f32 / window_len as f32;
            0.5 - 0.5 * phase.cos()
        })
        .collect();
    // Scales a full-scale sine to 1.
    let scale = 2.0 / (window.iter().sum::<f32>() * 32768.0);

    // The (fractional) bin each row reads, and how many bins it spans.
    let bins = FFT_SIZE / 2;
    let bin_of = |row: f32| {
        let t = 1.0 - row / rows as f32;
        frequency_at(t, sample_rate) / sample_rate as f32 * FFT_SIZE as f32
    };
    let row_bins: Vec<(f32, f32)> = (0..rows)
        .map(|row| (bin_of(row as f32 + 1.0), bin_of(row as f32)))
        .collect();

    let mut re = vec![0.0f32; FFT_SIZE];
    let mut im = vec![0.0f32; FFT_SIZE];
    let mut magnitude = vec![0.0f32; bins + 1];
    for column in 0..columns {
        let center = from + (column as f64 + 0.5) / columns as f64 * span;
        let first = center as i64 - (window_len / 2) as i64;
        re.fill(0.0);
        im.fill(0.0);
        let mut silent = true;
        for (i, weight) in window.iter().enumerate() {
            let frame = first + i as i64;
            if let Some(value) = usize::try_from(frame).ok().and_then(|f| pcm.get(f)) {
                re[i] = f32::from(*value) * weight;
                silent &= *value == 0;
            }
        }
        if silent {
            continue;
        }
        fft(&mut re, &mut im);
        for (bin, value) in magnitude.iter_mut().enumerate().take(bins) {
            *value = (re[bin] * re[bin] + im[bin] * im[bin]).sqrt() * scale;
        }
        magnitude[bins] = magnitude[bins - 1];

        for (row, (low, high)) in row_bins.iter().enumerate() {
            let level = if high - low <= 1.0 {
                // Low down a row is less than a bin: interpolate.
                let position = ((low + high) / 2.0).min(bins as f32 - 1.0);
                let index = position as usize;
                let mix = position - index as f32;
                magnitude[index] + (magnitude[index + 1] - magnitude[index]) * mix
            } else {
                // Higher up a row covers several bins: show the loudest.
                let first = (*low as usize).min(bins - 1);
                let last = (high.ceil() as usize).clamp(first + 1, bins);
                magnitude[first..last].iter().copied().fold(0.0, f32::max)
            };
            let db = 20.0 * level.max(1e-9).log10();
            pixels[row * columns + column] = heat(1.0 + db / FLOOR_DB);
        }
    }
    ColorImage::new([columns, rows], pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_finds_a_sine() {
        let n = 256;
        let mut re: Vec<f32> = (0..n)
            .map(|i| (std::f32::consts::TAU * 10.0 * i as f32 / n as f32).sin())
            .collect();
        let mut im = vec![0.0; n];
        fft(&mut re, &mut im);
        let magnitude: Vec<f32> = re
            .iter()
            .zip(&im)
            .map(|(r, i)| (r * r + i * i).sqrt())
            .collect();
        assert!((magnitude[10] - n as f32 / 2.0).abs() < 0.01);
        assert!((magnitude[n - 10] - n as f32 / 2.0).abs() < 0.01);
        for (bin, value) in magnitude.iter().enumerate() {
            assert!(bin == 10 || bin == n - 10 || *value < 0.01, "bin {bin}");
        }
    }

    #[test]
    fn a_tone_shows_as_a_line_at_its_frequency() {
        let rate = 44100;
        let pcm: Vec<i16> = (0..22050)
            .map(|i| {
                ((std::f64::consts::TAU * 1000.0 * f64::from(i) / f64::from(rate)).sin() * 30000.0)
                    as i16
            })
            .collect();
        let rows = 200;
        let image = render(&pcm, rate, 0.0, pcm.len() as f64, 16, rows);
        let column: Vec<u32> = (0..rows)
            .map(|row| {
                let pixel = image.pixels()[row * 16 + 8];
                u32::from(pixel.r()) + u32::from(pixel.g()) + u32::from(pixel.b())
            })
            .collect();
        let brightest = (0..rows).max_by_key(|row| column[*row]).expect("rows");
        let expected = (1.0 - height_of(1000.0, rate)) * rows as f32;
        assert!(
            (brightest as f32 - expected).abs() <= 2.0,
            "brightest row {brightest}, expected about {expected}"
        );
        // Far from the tone it is dark.
        assert!(column[5] < column[brightest] / 4);
        // The two ends of the frequency axis are where they should be.
        assert!((frequency_at(0.0, rate) - MIN_HZ).abs() < 0.01);
        assert!((frequency_at(1.0, rate) - 22050.0).abs() < 1.0);
    }
}
