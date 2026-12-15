//! The sample display of the sample editor: a waveform or a spectrogram
//! with draggable loop points, and a close-up of the loop seam.

use egui::{
    Align2, Color32, CursorIcon, FontId, Rect, Sense, Stroke, TextureHandle, TextureOptions, Ui,
    pos2, vec2,
};

use super::spectrogram;
use crate::model::{Sample, SampleData};

/// Frames summarized by one entry of the overview.
const CHUNK: usize = 256;
const SEAM_HEIGHT: f32 = 92.0;
const LOOP_COLOR: Color32 = Color32::from_rgb(60, 170, 110);

/// How a sample is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleView {
    Wave,
    Spectrogram,
}

/// A rendered spectrogram and what it shows.
struct Spectro {
    texture: TextureHandle,
    data: usize,
    range: (f64, f64),
    size: [usize; 2],
}

#[derive(Default)]
pub struct WaveformView {
    /// The sample the cached state below belongs to.
    data: Option<SampleData>,
    /// `(min, max)` of every [`CHUNK`] frames, for drawing zoomed out.
    overview: Vec<(i16, i16)>,
    /// The visible range, in frames.
    view: (f64, f64),
    /// The visible range as of the frame before.
    last_view: (f64, f64),
    spectro: Option<Spectro>,
    /// Frames shown on either side of the loop seam (0: not chosen yet).
    seam_frames: f32,
}

fn min_max(samples: &[i16]) -> (i16, i16) {
    samples
        .iter()
        .fold((i16::MAX, i16::MIN), |(lo, hi), s| (lo.min(*s), hi.max(*s)))
}

fn wave_color(visuals: &egui::Visuals) -> Color32 {
    let color = visuals.selection.bg_fill;
    if visuals.dark_mode {
        color.gamma_multiply(1.6)
    } else {
        color
    }
}

impl WaveformView {
    fn prepare(&mut self, data: &SampleData) {
        if self.data.as_ref() == Some(data) {
            return;
        }
        self.overview = data.pcm().data.chunks(CHUNK).map(min_max).collect();
        self.view = (0.0, data.frames() as f64);
        self.data = Some(data.clone());
        self.spectro = None;
    }

    /// The extremes of the frames in `from..to`.
    fn extremes(&self, pcm: &[i16], from: usize, to: usize) -> (i16, i16) {
        let to = to.min(pcm.len());
        if from >= to {
            return (0, 0);
        }
        if to - from < CHUNK * 4 {
            return min_max(&pcm[from..to]);
        }
        // Whole chunks from the overview, the ragged ends from the audio.
        let first = from.div_ceil(CHUNK);
        let last = to / CHUNK;
        let mut result = min_max(&pcm[from..(first * CHUNK).min(to)]);
        for (lo, hi) in &self.overview[first.min(last)..last] {
            result = (result.0.min(*lo), result.1.max(*hi));
        }
        let (lo, hi) = min_max(&pcm[(last * CHUNK).max(from)..to]);
        (result.0.min(lo), result.1.max(hi))
    }

    /// Draw the sample and handle zooming, panning and loop editing.
    /// `playheads` are the frames being played right now.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        sample: &mut Sample,
        playheads: &[usize],
        mode: SampleView,
    ) {
        self.prepare(&sample.data);
        let frames = sample.data.frames();
        let has_loop = sample.has_loop() && frames > 0;
        let seam_height = if has_loop {
            SEAM_HEIGHT + ui.spacing().item_spacing.y
        } else {
            0.0
        };
        let size = vec2(
            ui.available_width(),
            (ui.available_height() - seam_height).max(120.0),
        );
        let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
        let rect = response.rect;
        let visuals = ui.visuals().clone();
        painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
        if frames == 0 {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "This sample is empty",
                FontId::proportional(14.0),
                visuals.weak_text_color(),
            );
            return;
        }

        // Zoom with the scroll wheel or a pinch, pan by dragging.
        let total = frames as f64;
        let (mut start, mut end) = self.view;
        // Also over a loop marker and while one is being dragged, which is
        // when a closer look is wanted most.
        let over = ui.ctx().pointer_latest_pos().filter(|&pointer| {
            rect.contains(pointer) && ui.ctx().layer_id_at(pointer) == Some(ui.layer_id())
        });
        if let Some(pointer) = over {
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta()));
            let factor = f64::from(zoom) * (f64::from(scroll.y) * 0.005).exp();
            if factor != 1.0 {
                let anchor =
                    start + (end - start) * f64::from((pointer.x - rect.left()) / rect.width());
                let min_span = f64::from(rect.width()) / 16.0;
                let span = ((end - start) / factor).clamp(min_span.min(total), total);
                let t = (anchor - start) / (end - start);
                start = anchor - span * t;
                end = start + span;
            }
            if scroll.x != 0.0 {
                let shift = -f64::from(scroll.x) * (end - start) / f64::from(rect.width());
                start += shift;
                end += shift;
            }
        }
        if response.dragged() {
            let shift =
                -f64::from(response.drag_delta().x) * (end - start) / f64::from(rect.width());
            start += shift;
            end += shift;
        }
        if response.double_clicked() {
            (start, end) = (0.0, total);
        }
        let span = (end - start).min(total);
        start = start.clamp(0.0, total - span);
        end = start + span;
        self.view = (start, end);

        let to_x = |frame: f64| rect.left() + ((frame - start) / span) as f32 * rect.width();
        let to_frame = |x: f32| start + f64::from((x - rect.left()) / rect.width()) * span;
        let mid = rect.center().y;
        let scale = rect.height() * 0.46 / 32768.0;
        let pcm = &sample.data.pcm().data;
        let wave_color = wave_color(&visuals);
        let per_pixel = span / f64::from(rect.width());
        let clipped = painter.with_clip_rect(rect);

        match mode {
            SampleView::Spectrogram => {
                let pixels = ui.pixels_per_point();
                let size = [
                    ((rect.width() * pixels / 2.0) as usize).clamp(16, 640),
                    ((rect.height() * pixels / 2.0) as usize).clamp(16, 320),
                ];
                let data = sample.data.id();
                let current = self
                    .spectro
                    .as_ref()
                    .is_some_and(|s| s.data == data && s.range == (start, end) && s.size == size);
                if !current {
                    // Wait for zooming and panning to settle, and stretch
                    // the old picture meanwhile.
                    let settled = self.view == self.last_view && !response.dragged();
                    let stale = self.spectro.as_ref().is_some_and(|s| s.data == data);
                    if settled || !stale {
                        let image = spectrogram::render(
                            pcm,
                            sample.sample_rate,
                            start,
                            end,
                            size[0],
                            size[1],
                        );
                        let texture =
                            ui.ctx()
                                .load_texture("spectrogram", image, TextureOptions::LINEAR);
                        self.spectro = Some(Spectro {
                            texture,
                            data,
                            range: (start, end),
                            size,
                        });
                    } else {
                        ui.ctx().request_repaint();
                    }
                }
                if let Some(spectro) = &self.spectro {
                    let image_rect = Rect::from_x_y_ranges(
                        to_x(spectro.range.0)..=to_x(spectro.range.1),
                        rect.y_range(),
                    );
                    clipped.image(
                        spectro.texture.id(),
                        image_rect,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                // The frequency scale.
                for hz in [100.0, 1000.0, 10000.0] {
                    let t = spectrogram::height_of(hz, sample.sample_rate);
                    if !(0.02..0.98).contains(&t) {
                        continue;
                    }
                    let y = rect.bottom() - t * rect.height();
                    painter.hline(
                        rect.x_range(),
                        y,
                        Stroke::new(1.0, Color32::from_white_alpha(40)),
                    );
                    painter.text(
                        pos2(rect.left() + 4.0, y - 1.0),
                        Align2::LEFT_BOTTOM,
                        if hz >= 1000.0 {
                            format!("{} kHz", hz / 1000.0)
                        } else {
                            format!("{hz} Hz")
                        },
                        FontId::monospace(10.0),
                        Color32::from_white_alpha(170),
                    );
                }
            }
            SampleView::Wave => {
                if has_loop {
                    let loop_rect = Rect::from_x_y_ranges(
                        to_x(f64::from(sample.loop_start)).max(rect.left())
                            ..=to_x(f64::from(sample.loop_end)).min(rect.right()),
                        rect.y_range(),
                    );
                    if loop_rect.width() > 0.0 {
                        painter.rect_filled(loop_rect, 0.0, LOOP_COLOR.gamma_multiply(0.15));
                    }
                }
                painter.hline(
                    rect.x_range(),
                    mid,
                    Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.4)),
                );
                if per_pixel > 2.0 {
                    let pixels = ui.pixels_per_point();
                    let columns = (rect.width() * pixels).ceil() as usize;
                    let column_width = 1.0 / pixels;
                    let mut previous: Option<(f32, f32)> = None;
                    for column in 0..columns {
                        let x = rect.left() + column as f32 * column_width;
                        let from = to_frame(x).max(0.0) as usize;
                        let to = (to_frame(x + column_width).max(0.0) as usize).max(from + 1);
                        let (lo, hi) = self.extremes(pcm, from, to);
                        let (mut top, mut bottom) =
                            (mid - f32::from(hi) * scale, mid - f32::from(lo) * scale);
                        // Keep neighbouring columns connected.
                        if let Some((prev_top, prev_bottom)) = previous {
                            top = top.min(prev_bottom);
                            bottom = bottom.max(prev_top);
                        }
                        previous = Some((mid - f32::from(hi) * scale, mid - f32::from(lo) * scale));
                        painter.vline(
                            x + column_width / 2.0,
                            top..=bottom.max(top + column_width),
                            Stroke::new(column_width, wave_color),
                        );
                    }
                } else {
                    // Zoomed in far enough to draw the actual frames.
                    let first = start.floor().max(0.0) as usize;
                    let last = (end.ceil() as usize + 1).min(pcm.len());
                    let points: Vec<_> = (first..last)
                        .map(|i| pos2(to_x(i as f64), mid - f32::from(pcm[i]) * scale))
                        .collect();
                    if per_pixel < 0.25 {
                        for point in &points {
                            painter.circle_filled(*point, 2.0, wave_color);
                        }
                    }
                    clipped.line(points, Stroke::new(1.5, wave_color));
                }

                // Close up, show what the loop makes of the audio: past the
                // loop end comes what follows the loop start, and before the
                // loop start what leads up to the loop end.
                if has_loop && per_pixel <= 4.0 {
                    let (loop_start, loop_end) =
                        (i64::from(sample.loop_start), i64::from(sample.loop_end));
                    let ghost = Stroke::new(1.0, LOOP_COLOR);
                    let y_of = |frame: i64| {
                        usize::try_from(frame)
                            .ok()
                            .and_then(|f| pcm.get(f))
                            .map(|v| mid - f32::from(*v) * scale)
                    };
                    let first = start.floor() as i64 - 1;
                    let last = end.ceil() as i64 + 1;
                    // From the last frame of the loop on to the right.
                    let after: Vec<_> = ((loop_end - 1).max(first)..=last)
                        .filter_map(|shown| {
                            let source = if shown < loop_end {
                                shown
                            } else {
                                shown - loop_end + loop_start
                            };
                            Some(pos2(to_x(shown as f64), y_of(source)?))
                        })
                        .collect();
                    clipped.line(after, ghost);
                    // From the first frame of the loop on to the left.
                    let before: Vec<_> = (first..=loop_start.min(last))
                        .filter_map(|shown| {
                            let source = if shown >= loop_start {
                                shown
                            } else {
                                shown - loop_start + loop_end
                            };
                            Some(pos2(to_x(shown as f64), y_of(source)?))
                        })
                        .collect();
                    clipped.line(before, ghost);
                }
            }
        }

        // Loop markers, which can be dragged by their handles.
        let marker = |frame: &mut u32, min: u32, max: u32, label: &str, id: &str| {
            let x = to_x(f64::from(*frame));
            let handle =
                Rect::from_center_size(pos2(x, rect.center().y), vec2(11.0, rect.height()));
            let flag_left = if label == "◀" { x - 16.0 } else { x };
            let flag = Rect::from_min_size(pos2(flag_left, rect.top()), vec2(16.0, 14.0));
            // The line and its flag are both handles.
            let grab = |area: Rect, part: &str| {
                ui.interact(
                    area.intersect(rect),
                    ui.scope_id().with((id, part)),
                    Sense::drag(),
                )
                .on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal)
            };
            let response = grab(handle, "line").union(grab(flag, "flag"));
            if response.dragged()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                let target = to_frame(pointer.x)
                    .round()
                    .clamp(f64::from(min), f64::from(max));
                *frame = target as u32;
            }
            let active = response.hovered() || response.dragged();
            if rect.x_range().contains(x) {
                let stroke = Stroke::new(if active { 2.5 } else { 1.5 }, LOOP_COLOR);
                painter.vline(x, rect.y_range(), stroke);
                painter.rect_filled(flag, 2.0, LOOP_COLOR);
                painter.text(
                    flag.center(),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(9.0),
                    Color32::WHITE,
                );
            }
            active
        };
        let mut editing_loop = false;
        if has_loop {
            let (loop_start, loop_end) = (sample.loop_start, sample.loop_end);
            editing_loop |= marker(
                &mut sample.loop_start,
                0,
                loop_end.saturating_sub(1),
                "▶",
                "loop_start",
            );
            editing_loop |= marker(
                &mut sample.loop_end,
                loop_start + 1,
                frames as u32,
                "◀",
                "loop_end",
            );
        }

        let cursor_color = match mode {
            SampleView::Wave => visuals.strong_text_color(),
            SampleView::Spectrogram => Color32::WHITE,
        };
        for playhead in playheads {
            let x = to_x(*playhead as f64);
            if rect.x_range().contains(x) {
                painter.vline(x, rect.y_range(), Stroke::new(1.5, cursor_color));
            }
        }

        // Where the pointer is, and what is visible.
        let seconds = |frame: f64| frame / f64::from(sample.sample_rate.max(1));
        let text_color = match mode {
            SampleView::Wave => visuals.weak_text_color(),
            SampleView::Spectrogram => Color32::from_white_alpha(170),
        };
        let font = FontId::monospace(10.0);
        painter.text(
            rect.left_bottom() + vec2(4.0, -3.0),
            Align2::LEFT_BOTTOM,
            format!("{:.3} s", seconds(start)),
            font.clone(),
            text_color,
        );
        painter.text(
            rect.right_bottom() + vec2(-4.0, -3.0),
            Align2::RIGHT_BOTTOM,
            format!("{:.3} s", seconds(end)),
            font.clone(),
            text_color,
        );
        if let Some(pointer) = response.hover_pos() {
            let frame = to_frame(pointer.x).clamp(0.0, total);
            let mut text = format!("frame {} · {:.3} s", frame as u64, seconds(frame));
            if mode == SampleView::Spectrogram {
                let t = (rect.bottom() - pointer.y) / rect.height();
                let hz = spectrogram::frequency_at(t, sample.sample_rate);
                text.push_str(&format!(" · {hz:.0} Hz"));
            }
            painter.text(
                pos2(rect.center().x, rect.bottom() - 3.0),
                Align2::CENTER_BOTTOM,
                text,
                font,
                text_color,
            );
        }
        self.last_view = self.view;

        if has_loop {
            self.seam(ui, sample, editing_loop);
        }
    }

    /// A close-up of what plays across the loop: the audio leading up to
    /// the loop end, followed by the audio from the loop start on. If the
    /// line runs through smoothly the loop will not click.
    fn seam(&mut self, ui: &mut Ui, sample: &Sample, editing: bool) {
        let size = vec2(ui.available_width(), SEAM_HEIGHT);
        let (response, painter) = ui.allocate_painter(size, Sense::hover());
        let rect = response.rect;
        let visuals = ui.visuals().clone();
        painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
        if editing {
            painter.rect_stroke(
                rect,
                4.0,
                Stroke::new(1.0, LOOP_COLOR),
                egui::StrokeKind::Inside,
            );
        }

        // Scroll to zoom.
        let most = (rect.width() / 2.0).max(8.0);
        if self.seam_frames <= 0.0 {
            self.seam_frames = 48.0;
        }
        if response.hovered() {
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta()));
            self.seam_frames /= zoom * (scroll.y * 0.005).exp();
        }
        self.seam_frames = self.seam_frames.clamp(4.0, most);
        let count = self.seam_frames.round() as i64;

        let pcm = &sample.data.pcm().data;
        let (loop_start, loop_end) = (i64::from(sample.loop_start), i64::from(sample.loop_end));
        // The audio as the loop plays it: before 0 it comes from the end
        // of the loop, from 0 on from its start.
        let stitched = |i: i64| -> Option<f32> {
            let frame = if i < 0 { loop_end + i } else { loop_start + i };
            usize::try_from(frame)
                .ok()
                .and_then(|f| pcm.get(f))
                .map(|v| f32::from(*v))
        };

        let peak = (-count..count)
            .filter_map(stitched)
            .fold(256.0f32, |peak, v| peak.max(v.abs()));
        let center = rect.center();
        let step = rect.width() / (2.0 * count as f32);
        let scale = (rect.height() * 0.5 - 16.0) / peak;
        let point = |i: i64| -> Option<egui::Pos2> {
            Some(pos2(
                center.x + (i as f32 + 0.5) * step,
                center.y + 6.0 - stitched(i)? * scale,
            ))
        };
        painter.hline(
            rect.x_range(),
            center.y + 6.0,
            Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.4)),
        );
        painter.vline(
            center.x,
            rect.y_range(),
            Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.6)),
        );

        let before: Vec<_> = (-count..0).filter_map(point).collect();
        let after: Vec<_> = (0..count).filter_map(point).collect();
        let wave_color = wave_color(&visuals);

        let (verdict, verdict_color) = match seam_quality(&stitched) {
            Seam::Smooth => ("the seam is smooth".to_owned(), LOOP_COLOR),
            Seam::Step(percent) => (
                format!("a small step at the seam ({percent:.1} %)"),
                visuals.warn_fg_color,
            ),
            Seam::Jump(percent) => (
                format!("a jump at the seam ({percent:.1} %): this may click"),
                visuals.error_fg_color,
            ),
        };

        // The join itself, in the colour of the verdict.
        if let (Some(a), Some(b)) = (before.last(), after.first()) {
            painter.line_segment([*a, *b], Stroke::new(1.5, verdict_color));
        }
        if step >= 4.0 {
            for (points, color) in [(&before, wave_color), (&after, LOOP_COLOR)] {
                for point in points {
                    painter.circle_filled(*point, 2.0, color);
                }
            }
        }
        painter.line(before, Stroke::new(1.5, wave_color));
        painter.line(after, Stroke::new(1.5, LOOP_COLOR));

        let font = FontId::proportional(10.5);
        painter.text(
            rect.left_top() + vec2(6.0, 4.0),
            Align2::LEFT_TOP,
            "… up to the loop end",
            font.clone(),
            visuals.weak_text_color(),
        );
        painter.text(
            rect.right_top() + vec2(-6.0, 4.0),
            Align2::RIGHT_TOP,
            "from the loop start on …",
            font.clone(),
            visuals.weak_text_color(),
        );
        // The verdict sits on the centre line; give it a backdrop.
        let galley = painter.layout_no_wrap(verdict, font, verdict_color);
        let text_rect = Align2::CENTER_TOP
            .anchor_size(pos2(center.x, rect.top() + 4.0), galley.size())
            .expand2(vec2(4.0, 1.0));
        painter.rect_filled(text_rect, 2.0, visuals.extreme_bg_color);
        painter.galley(text_rect.min + vec2(4.0, 1.0), galley, verdict_color);

        response.on_hover_text(
            "The loop seam, close up: the audio just before the loop end, followed by what \
             plays next, the audio from the loop start on.\n\
             A line that runs through the middle without a kink loops without a click.\n\
             Scroll to zoom.",
        );
    }
}

/// How well the two sides of a loop meet.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Seam {
    Smooth,
    /// A step of this many percent of full scale.
    Step(f64),
    Jump(f64),
}

/// Judge a loop seam by comparing the bend in the line where the audio
/// jumps with the bends around it. `stitched(i)` is the audio as the loop
/// plays it: the end of the loop before 0, its start from 0 on.
fn seam_quality(stitched: &dyn Fn(i64) -> Option<f32>) -> Seam {
    let bend = |i: i64| Some((stitched(i + 1)? - 2.0 * stitched(i)? + stitched(i - 1)?).abs());
    let at_seam = bend(-1).unwrap_or(0.0).max(bend(0).unwrap_or(0.0));
    let around: Vec<f32> = (-12..-2).chain(2..12).filter_map(bend).collect();
    let usual = around.iter().sum::<f32>() / around.len().max(1) as f32;
    let percent = f64::from(at_seam) / 655.36;
    if at_seam <= usual * 3.0 + 96.0 {
        Seam::Smooth
    } else if at_seam <= usual * 8.0 + 512.0 {
        Seam::Step(percent)
    } else {
        Seam::Jump(percent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loop_over_whole_cycles_is_smooth_and_a_cut_one_is_not() {
        // A sine with a period of 100 frames.
        let pcm: Vec<f32> = (0..1000)
            .map(|i| (std::f32::consts::TAU * i as f32 / 100.0).sin() * 20000.0)
            .collect();
        let quality = |loop_start: i64, loop_end: i64| {
            seam_quality(&|i| {
                let frame = if i < 0 { loop_end + i } else { loop_start + i };
                usize::try_from(frame)
                    .ok()
                    .and_then(|f| pcm.get(f))
                    .copied()
            })
        };
        assert_eq!(quality(200, 700), Seam::Smooth);
        assert!(matches!(quality(200, 725), Seam::Jump(_)));
    }
}
