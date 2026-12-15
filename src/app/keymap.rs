//! The key map of an instrument or preset: its zones laid out over keys
//! (across) and velocities (up). It shows what is being played, plays what
//! is clicked, and lets zones be resized by their edges.

use egui::{
    Align2, Color32, CursorIcon, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use super::doc::Session;
use crate::model::note_name;

/// What the mouse does on the key map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapMode {
    /// Click to hear a key at a velocity.
    Play,
    /// Drag zones and their edges.
    Resize,
}

/// A zone as drawn on the key map.
pub struct MapZone {
    pub index: usize,
    pub keys: (u8, u8),
    pub vels: (u8, u8),
    pub root: Option<u8>,
    pub label: String,
}

impl MapZone {
    fn contains(&self, key: u8, velocity: u8) -> bool {
        (self.keys.0..=self.keys.1).contains(&key)
            && (self.vels.0..=self.vels.1).contains(&velocity)
    }
}

/// Which edges of a zone are being dragged. None of them moves the zone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Grab {
    low_key: bool,
    high_key: bool,
    low_vel: bool,
    high_vel: bool,
}

impl Grab {
    fn is_move(self) -> bool {
        self == Self::default()
    }

    fn cursor(self) -> CursorIcon {
        let horizontal = self.low_key || self.high_key;
        let vertical = self.low_vel || self.high_vel;
        match (horizontal, vertical) {
            (false, false) => CursorIcon::Grab,
            (true, false) => CursorIcon::ResizeHorizontal,
            (false, true) => CursorIcon::ResizeVertical,
            // Up is a higher velocity, so the top right corner is high/high.
            (true, true) if self.low_key == self.high_vel => CursorIcon::ResizeNwSe,
            (true, true) => CursorIcon::ResizeNeSw,
        }
    }
}

/// A zone and the key and velocity ranges it had when a drag began.
type Start = (usize, (u8, u8), (u8, u8));

/// A resize or move in progress.
pub struct MapDrag {
    /// The key map it happens on.
    map: Id,
    grab: Grab,
    /// Where the drag began.
    origin: Pos2,
    /// The zones taking part, with the ranges they had to begin with.
    zones: Vec<Start>,
}

/// New ranges for a zone.
pub struct MapEdit {
    pub zone: usize,
    pub keys: (u8, u8),
    pub vels: (u8, u8),
}

#[derive(Default)]
pub struct MapOutput {
    /// The zone to select.
    pub clicked: Option<usize>,
    /// The key and velocity being played with the mouse.
    pub held: Option<(u8, u8)>,
    pub edits: Vec<MapEdit>,
}

const LABELS: f32 = 13.0;
const STRIP: f32 = 15.0;
const HEIGHT: f32 = 150.0;
/// How close to an edge the pointer has to be to grab it.
const EDGE: f32 = 5.0;

/// Draw the key map. Held notes are lit when `cx.active`.
pub fn key_map(
    ui: &mut Ui,
    cx: &mut Session,
    zones: &[MapZone],
    selected: Option<usize>,
) -> MapOutput {
    let size = vec2(ui.available_width(), HEIGHT);
    let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
    let rect = response.rect;
    let visuals = ui.visuals().clone();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);

    let map = Rect::from_min_max(
        pos2(rect.left(), rect.top() + LABELS),
        pos2(rect.right(), rect.bottom() - STRIP),
    );
    let key_width = rect.width() / 128.0;
    let x_of = |key: f32| rect.left() + key * key_width;
    let y_of = |velocity: f32| map.bottom() - velocity / 128.0 * map.height();
    let zone_rect = |keys: (u8, u8), vels: (u8, u8)| {
        Rect::from_min_max(
            pos2(x_of(f32::from(keys.0)), y_of(f32::from(vels.1) + 1.0)),
            pos2(x_of(f32::from(keys.1) + 1.0), y_of(f32::from(vels.0))),
        )
    };
    let held: &[super::doc::Held] = if cx.active { &cx.held } else { &[] };
    let accent = visuals.selection.bg_fill;
    let lit = if visuals.dark_mode {
        Color32::from_rgb(255, 196, 64)
    } else {
        Color32::from_rgb(230, 130, 0)
    };

    // Octave lines and names along the top.
    for octave in 0..=10 {
        let key = octave * 12;
        let x = x_of(key as f32);
        painter.vline(
            x,
            rect.y_range(),
            Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.25)),
        );
        if key_width > 3.0 {
            painter.text(
                pos2(x + 2.0, rect.top() + 1.0),
                Align2::LEFT_TOP,
                format!("C{}", octave - 1),
                FontId::proportional(9.0),
                visuals.weak_text_color(),
            );
        }
    }

    // A small keyboard along the bottom, with the held keys lit.
    for key in 0..128u8 {
        let black = matches!(key % 12, 1 | 3 | 6 | 8 | 10);
        let key_rect = Rect::from_min_max(
            pos2(x_of(f32::from(key)), map.bottom()),
            pos2(x_of(f32::from(key) + 1.0), rect.bottom()),
        );
        let fill = if held.iter().any(|h| h.key == key) {
            lit
        } else {
            Color32::from_gray(if black { 40 } else { 215 })
        };
        painter.rect_filled(key_rect, 0.0, fill);
    }

    // The zones.
    for zone in zones {
        let is_selected = selected == Some(zone.index);
        let sounding = held.iter().any(|h| zone.contains(h.key, h.velocity));
        let zone_rect = zone_rect(zone.keys, zone.vels).shrink(0.5);
        let fill = if sounding {
            lit.gamma_multiply(if is_selected { 0.75 } else { 0.5 })
        } else {
            accent.gamma_multiply(if is_selected { 0.9 } else { 0.3 })
        };
        painter.rect_filled(zone_rect, 2.0, fill);
        let stroke = if is_selected {
            Stroke::new(1.5, visuals.strong_text_color())
        } else if sounding {
            Stroke::new(1.0, lit)
        } else {
            Stroke::new(1.0, accent)
        };
        painter.rect_stroke(zone_rect, 2.0, stroke, StrokeKind::Inside);
        if let Some(root) = zone.root {
            painter.circle_filled(
                pos2(x_of(f32::from(root) + 0.5), zone_rect.bottom() - 4.0),
                2.0,
                visuals.strong_text_color(),
            );
        }
    }

    // Their names. Zones that cover the very same area share one label.
    let mut labelled: Vec<((u8, u8), (u8, u8))> = Vec::new();
    let mut placed: Vec<Rect> = Vec::new();
    for zone in zones {
        let area = (zone.keys, zone.vels);
        if labelled.contains(&area) {
            continue;
        }
        labelled.push(area);
        let zone_rect = zone_rect(zone.keys, zone.vels).shrink(3.0);
        if zone_rect.width() < 22.0 || zone_rect.height() < 11.0 {
            continue;
        }
        let same: Vec<&MapZone> = zones
            .iter()
            .filter(|other| (other.keys, other.vels) == area)
            .collect();
        // The selected zone names the stack it is in.
        let named = same
            .iter()
            .find(|z| selected == Some(z.index))
            .unwrap_or(&same[0]);
        let text = if same.len() > 1 {
            format!("{}  +{}", named.label, same.len() - 1)
        } else {
            named.label.clone()
        };
        let strong = same.iter().any(|z| selected == Some(z.index));
        let color = if strong {
            visuals.strong_text_color()
        } else {
            visuals.text_color()
        };
        // Zones that overlap would write over each other: step down a line
        // until the name is clear of those already written.
        let galley = painter.layout_no_wrap(text, FontId::proportional(10.5), color);
        let size = vec2(galley.size().x.min(zone_rect.width()), galley.size().y);
        let mut at = zone_rect.left_top();
        let clear = |at: Pos2, placed: &[Rect]| {
            let wanted = Rect::from_min_size(at, size).shrink(0.5);
            !placed.iter().any(|taken| taken.intersects(wanted))
        };
        while !clear(at, &placed) && at.y + 2.0 * size.y <= zone_rect.bottom() {
            at.y += size.y;
        }
        if !clear(at, &placed) {
            continue;
        }
        placed.push(Rect::from_min_size(at, size));
        painter
            .with_clip_rect(zone_rect.intersect(rect))
            .galley(at, galley, color);
    }
    if zones.is_empty() {
        painter.text(
            map.center(),
            Align2::CENTER_CENTER,
            "No zones yet",
            FontId::proportional(13.0),
            visuals.weak_text_color(),
        );
    }

    // What is being played: a line up from the key and a dot at the velocity.
    for note in held {
        let x = x_of(f32::from(note.key) + 0.5);
        painter.vline(x, map.y_range(), Stroke::new(1.0, lit.gamma_multiply(0.6)));
        let dot = pos2(x, y_of(f32::from(note.velocity) + 0.5));
        painter.circle_filled(dot, 4.0, Color32::from_black_alpha(200));
        painter.circle_filled(dot, 2.8, Color32::WHITE);
    }

    let at = |pos: Pos2| -> (u8, u8) {
        let key = ((pos.x - rect.left()) / key_width).clamp(0.0, 127.0) as u8;
        let velocity = ((map.bottom() - pos.y) / map.height() * 128.0).clamp(1.0, 127.0) as u8;
        (key, velocity)
    };
    let hits = |key: u8, velocity: u8| -> Vec<usize> {
        zones
            .iter()
            .filter(|z| z.contains(key, velocity))
            .map(|z| z.index)
            .collect()
    };
    // Clicking again where zones overlap walks through them.
    let next_hit = |pos: Pos2| -> Option<usize> {
        let (key, velocity) = at(pos);
        let hits = hits(key, velocity);
        let next = selected
            .and_then(|s| hits.iter().position(|h| *h == s))
            .map_or(0, |p| (p + 1) % hits.len().max(1));
        hits.get(next).copied()
    };

    let mut output = MapOutput::default();
    match cx.map_mode {
        MapMode::Play => {
            if let Some(pos) = response.interact_pointer_pos()
                && response.is_pointer_button_down_on()
            {
                output.held = Some(at(pos));
                if ui.input(|i| i.pointer.any_pressed()) {
                    output.clicked = next_hit(pos);
                }
            }
        }
        MapMode::Resize => {
            // The zone and edge under a point: the selected zone if it is
            // there, else the smallest one, so that none is out of reach.
            let grab_at = |pos: Pos2| -> Option<(&MapZone, Grab)> {
                let candidates = zones
                    .iter()
                    .map(|zone| (zone, zone_rect(zone.keys, zone.vels)))
                    .filter(|(_, r)| r.expand(EDGE).contains(pos));
                let (zone, r) = candidates.min_by(|(a, ra), (b, rb)| {
                    let rank = |zone: &MapZone, r: &Rect| (selected != Some(zone.index), r.area());
                    rank(a, ra)
                        .partial_cmp(&rank(b, rb))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })?;
                let near = |edge: f32, value: f32| (edge - value).abs() <= EDGE;
                let mut grab = Grab {
                    low_key: near(r.left(), pos.x),
                    high_key: near(r.right(), pos.x),
                    low_vel: near(r.bottom(), pos.y),
                    high_vel: near(r.top(), pos.y),
                };
                // On a sliver of a zone, take the nearer edge.
                if grab.low_key && grab.high_key {
                    grab.low_key = pos.x - r.left() < r.right() - pos.x;
                    grab.high_key = !grab.low_key;
                }
                if grab.low_vel && grab.high_vel {
                    grab.high_vel = pos.y - r.top() < r.bottom() - pos.y;
                    grab.low_vel = !grab.high_vel;
                }
                Some((zone, grab))
            };

            if response.drag_started()
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
                && let Some((zone, grab)) = grab_at(origin)
            {
                // Zones stacked on the same area (stereo pairs) stay together.
                let alone = ui.input(|i| i.modifiers.alt);
                let area = (zone.keys, zone.vels);
                cx.map_drag = Some(MapDrag {
                    map: response.id,
                    grab,
                    origin,
                    zones: zones
                        .iter()
                        .filter(|z| z.index == zone.index || (!alone && (z.keys, z.vels) == area))
                        .map(|z| (z.index, z.keys, z.vels))
                        .collect(),
                });
                output.clicked = Some(zone.index);
            }

            let dragging = cx.map_drag.as_ref().filter(|drag| drag.map == response.id);
            if let Some(drag) = dragging
                && response.dragged()
                && let Some(pos) = response.interact_pointer_pos()
            {
                let delta_key = ((pos.x - drag.origin.x) / key_width).round() as i32;
                let delta_vel = (-(pos.y - drag.origin.y) / map.height() * 128.0).round() as i32;
                for (index, keys, vels) in &drag.zones {
                    let (keys, vels) = apply(drag.grab, *keys, *vels, delta_key, delta_vel);
                    output.edits.push(MapEdit {
                        zone: *index,
                        keys,
                        vels,
                    });
                }
                ui.ctx().set_cursor_icon(match drag.grab.cursor() {
                    CursorIcon::Grab => CursorIcon::Grabbing,
                    other => other,
                });
                if let Some(edit) = output.edits.first() {
                    let text = format!(
                        "{} – {} · velocity {} – {}",
                        note_name(edit.keys.0),
                        note_name(edit.keys.1),
                        edit.vels.0,
                        edit.vels.1
                    );
                    let anchor = pos2(
                        pos.x.clamp(rect.left() + 80.0, rect.right() - 80.0),
                        rect.top(),
                    );
                    let galley = painter.layout_no_wrap(
                        text,
                        FontId::proportional(11.0),
                        visuals.strong_text_color(),
                    );
                    let text_rect = Align2::CENTER_TOP
                        .anchor_size(anchor, galley.size())
                        .expand(2.0);
                    painter.rect_filled(text_rect, 2.0, visuals.extreme_bg_color);
                    painter.galley(text_rect.min + vec2(2.0, 2.0), galley, visuals.text_color());
                }
            } else if response.clicked()
                && let Some(pos) = response.interact_pointer_pos()
            {
                output.clicked = next_hit(pos);
            } else if let Some(pos) = response.hover_pos()
                && let Some((_, grab)) = grab_at(pos)
            {
                ui.ctx().set_cursor_icon(grab.cursor());
            }
            if !response.dragged() && cx.map_drag.as_ref().is_some_and(|d| d.map == response.id) {
                cx.map_drag = None;
            }
        }
    }

    if !response.dragged()
        && let Some(pos) = response.hover_pos()
    {
        let (key, velocity) = at(pos);
        let mut text = format!("{} ({key}), velocity {velocity}", note_name(key));
        for zone in zones.iter().filter(|z| z.contains(key, velocity)) {
            text.push_str(&format!("\nZone {}: {}", zone.index + 1, zone.label));
        }
        response.on_hover_text_at_pointer(text);
    }
    output
}

/// The ranges of a zone after dragging it, or the grabbed edges of it, by
/// so many keys and velocity steps.
fn apply(
    grab: Grab,
    keys: (u8, u8),
    vels: (u8, u8),
    delta_key: i32,
    delta_vel: i32,
) -> ((u8, u8), (u8, u8)) {
    let axis = |range: (u8, u8), low: bool, high: bool, delta: i32| -> (u8, u8) {
        let (lo, hi) = (i32::from(range.0), i32::from(range.1));
        let (lo, hi) = if grab.is_move() {
            let delta = delta.clamp(-lo, 127 - hi);
            (lo + delta, hi + delta)
        } else {
            (
                if low { (lo + delta).clamp(0, hi) } else { lo },
                if high {
                    (hi + delta).clamp(lo, 127)
                } else {
                    hi
                },
            )
        };
        (lo as u8, hi as u8)
    };
    (
        axis(keys, grab.low_key, grab.high_key, delta_key),
        axis(vels, grab.low_vel, grab.high_vel, delta_vel),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_stop_at_each_other_and_at_the_ends() {
        let low = Grab {
            low_key: true,
            ..Grab::default()
        };
        assert_eq!(apply(low, (40, 60), (0, 127), -5, 9).0, (35, 60));
        assert_eq!(apply(low, (40, 60), (0, 127), 50, 0).0, (60, 60));
        assert_eq!(apply(low, (40, 60), (0, 127), -99, 0).0, (0, 60));
        // Only the grabbed edge moves.
        assert_eq!(apply(low, (40, 60), (10, 90), -5, 9).1, (10, 90));

        let corner = Grab {
            high_key: true,
            high_vel: true,
            ..Grab::default()
        };
        assert_eq!(
            apply(corner, (40, 60), (10, 90), 99, -99),
            ((40, 127), (10, 10))
        );
    }

    #[test]
    fn moving_keeps_the_size() {
        let whole = Grab::default();
        assert_eq!(
            apply(whole, (40, 60), (10, 90), 12, 0),
            ((52, 72), (10, 90))
        );
        assert_eq!(
            apply(whole, (40, 60), (10, 90), 500, -500),
            ((107, 127), (0, 80))
        );
        // A zone over all velocities cannot move up or down.
        assert_eq!(
            apply(whole, (40, 60), (0, 127), -3, 40),
            ((37, 57), (0, 127))
        );
    }
}
