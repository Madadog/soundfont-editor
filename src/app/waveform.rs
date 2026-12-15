//! The waveform display of the sample editor, with draggable loop points.

use egui::{Align2, Color32, CursorIcon, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::model::{Sample, SampleData};

/// Frames summarized by one entry of the overview.
const CHUNK: usize = 256;

#[derive(Default)]
pub struct WaveformView {
    /// The sample the cached state below belongs to.
    data: Option<SampleData>,
    /// `(min, max)` of every [`CHUNK`] frames, for drawing zoomed out.
    overview: Vec<(i16, i16)>,
    /// The visible range, in frames.
    view: (f64, f64),
}

fn min_max(samples: &[i16]) -> (i16, i16) {
    samples
        .iter()
        .fold((i16::MAX, i16::MIN), |(lo, hi), s| (lo.min(*s), hi.max(*s)))
}

impl WaveformView {
    fn prepare(&mut self, data: &SampleData) {
        if self.data.as_ref() == Some(data) {
            return;
        }
        self.overview = data.pcm().data.chunks(CHUNK).map(min_max).collect();
        self.view = (0.0, data.frames() as f64);
        self.data = Some(data.clone());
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

    /// Draw the waveform and handle zooming, panning and loop editing.
    /// `playhead` is the frame being played, if the sample is playing.
    pub fn show(&mut self, ui: &mut Ui, sample: &mut Sample, playhead: Option<usize>) {
        self.prepare(&sample.data);
        let frames = sample.data.frames();
        let size = vec2(ui.available_width(), ui.available_height().max(120.0));
        let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
        let rect = response.rect;
        let visuals = ui.visuals();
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
        if let Some(pointer) = response.hover_pos() {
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

        // The loop region.
        let has_loop = sample.has_loop();
        let loop_color = Color32::from_rgb(60, 170, 110);
        if has_loop {
            let loop_rect = Rect::from_x_y_ranges(
                to_x(f64::from(sample.loop_start)).max(rect.left())
                    ..=to_x(f64::from(sample.loop_end)).min(rect.right()),
                rect.y_range(),
            );
            if loop_rect.width() > 0.0 {
                painter.rect_filled(loop_rect, 0.0, loop_color.gamma_multiply(0.15));
            }
        }
        painter.hline(
            rect.x_range(),
            mid,
            Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.4)),
        );

        // The waveform itself.
        let pcm = &sample.data.pcm().data;
        let wave_color = visuals.selection.bg_fill;
        let wave_color = if visuals.dark_mode {
            wave_color.gamma_multiply(1.6)
        } else {
            wave_color
        };
        let per_pixel = span / f64::from(rect.width());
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
            painter.line(points, Stroke::new(1.5, wave_color));
        }

        // Loop markers, which can be dragged by their handles.
        let marker = |frame: &mut u32, min: u32, max: u32, label: &str, id: &str| {
            let x = to_x(f64::from(*frame));
            let handle =
                Rect::from_center_size(pos2(x, rect.center().y), vec2(11.0, rect.height()));
            let response = ui
                .interact(
                    handle.intersect(rect),
                    ui.scope_id().with(id),
                    Sense::drag(),
                )
                .on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal);
            if response.dragged()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                let target = to_frame(pointer.x)
                    .round()
                    .clamp(f64::from(min), f64::from(max));
                *frame = target as u32;
            }
            if rect.x_range().contains(x) {
                let active = response.hovered() || response.dragged();
                let stroke = Stroke::new(if active { 2.5 } else { 1.5 }, loop_color);
                painter.vline(x, rect.y_range(), stroke);
                let flag_left = if label == "◀" { x - 16.0 } else { x };
                let flag = Rect::from_min_size(pos2(flag_left, rect.top()), vec2(16.0, 14.0));
                painter.rect_filled(flag, 2.0, loop_color);
                painter.text(
                    flag.center(),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(9.0),
                    Color32::WHITE,
                );
            }
        };
        if has_loop {
            let (loop_start, loop_end) = (sample.loop_start, sample.loop_end);
            marker(
                &mut sample.loop_start,
                0,
                loop_end.saturating_sub(1),
                "▶",
                "loop_start",
            );
            marker(
                &mut sample.loop_end,
                loop_start + 1,
                frames as u32,
                "◀",
                "loop_end",
            );
        }

        if let Some(playhead) = playhead {
            let x = to_x(playhead as f64);
            if rect.x_range().contains(x) {
                painter.vline(
                    x,
                    rect.y_range(),
                    Stroke::new(1.5, visuals.strong_text_color()),
                );
            }
        }

        // Where the pointer is, and what is visible.
        let seconds = |frame: f64| frame / f64::from(sample.sample_rate.max(1));
        let text_color = visuals.weak_text_color();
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
            painter.text(
                pos2(rect.center().x, rect.bottom() - 3.0),
                Align2::CENTER_BOTTOM,
                format!("frame {} · {:.3} s", frame as u64, seconds(frame)),
                font,
                text_color,
            );
        }
    }
}
