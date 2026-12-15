//! Dragging presets, instruments and samples: onto zones, onto each other
//! and from one SoundFont to another.

use std::sync::Arc;

use egui::{Align2, Color32, FontId, Id, LayerId, Order, Rect, Stroke, StrokeKind, Ui, vec2};

use super::doc::{Action, Document, DragItem, DropHint, Selection, Session};

/// Pick `item` up if the row showing it has just begun to be dragged.
pub fn drag_source(response: &egui::Response, item: impl FnOnce() -> DragItem) {
    if response.drag_started() {
        egui::DragAndDrop::set_payload(&response.ctx, item());
    }
}

pub fn dragged(ctx: &egui::Context) -> Option<Arc<DragItem>> {
    egui::DragAndDrop::payload::<DragItem>(ctx)
}

/// The item being dragged over `rect`, unless a place within it has already
/// claimed it.
pub fn dragged_over(ui: &Ui, cx: &Session, rect: Rect) -> Option<Arc<DragItem>> {
    if cx.drop_handled || cx.drop_hint.is_some() {
        return None;
    }
    let item = dragged(ui.ctx())?;
    let pointer = ui.ctx().pointer_latest_pos()?;
    (rect.contains(pointer) && ui.clip_rect().contains(pointer)).then_some(item)
}

/// Claim the dragged item for `rect`: outline it and say what dropping
/// would do. Returns whether the item was dropped just now.
pub fn claim(ui: &Ui, cx: &mut Session, rect: Rect, hint: DropHint) -> bool {
    let color = if hint.warning {
        ui.visuals().warn_fg_color
    } else {
        ui.visuals().selection.stroke.color
    };
    ui.painter().rect_stroke(
        rect.shrink(1.0),
        4.0,
        Stroke::new(2.0, color),
        StrokeKind::Inside,
    );
    cx.drop_hint = Some(hint);
    let dropped = ui.input(|i| i.pointer.any_released());
    cx.drop_handled |= dropped;
    dropped
}

/// Draw what is being dragged next to the pointer, with what dropping it
/// here would do.
pub fn paint_dragged(ctx: &egui::Context, hint: Option<&DropHint>) {
    let (Some(item), Some(pointer)) = (dragged(ctx), ctx.pointer_latest_pos()) else {
        return;
    };
    let style = ctx.global_style();
    let visuals = &style.visuals;
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("dragged_item")));
    let font = FontId::proportional(13.0);
    let name = painter.layout_no_wrap(
        item.label.clone(),
        font.clone(),
        visuals.strong_text_color(),
    );
    let hint = hint.map(|hint| {
        let color = if hint.warning {
            visuals.warn_fg_color
        } else {
            visuals.text_color()
        };
        painter.layout_no_wrap(hint.text.clone(), font, color)
    });
    let width = name.size().x.max(hint.as_ref().map_or(0.0, |h| h.size().x));
    let height = name.size().y + hint.as_ref().map_or(0.0, |h| h.size().y + 2.0);
    let rect = Align2::LEFT_TOP
        .anchor_size(pointer + vec2(14.0, 16.0), vec2(width, height))
        .expand2(vec2(8.0, 5.0));
    // Stay on screen.
    let screen = ctx.content_rect();
    let shift = vec2(
        (screen.right() - rect.right()).min(0.0),
        (screen.bottom() - rect.bottom()).min(0.0),
    );
    let rect = rect.translate(shift);
    painter.rect_filled(
        rect.translate(vec2(1.0, 2.0)),
        5.0,
        Color32::from_black_alpha(60),
    );
    painter.rect_filled(rect, 5.0, visuals.window_fill);
    painter.rect_stroke(rect, 5.0, visuals.window_stroke, StrokeKind::Inside);
    let origin = rect.min + vec2(8.0, 5.0);
    let name_height = name.size().y;
    painter.galley(origin, name, visuals.strong_text_color());
    if let Some(hint) = hint {
        painter.galley(
            origin + vec2(0.0, name_height + 2.0),
            hint,
            visuals.text_color(),
        );
    }
}

/// What dropping `item` on an instrument or preset would do: add a zone,
/// or nothing that makes sense.
pub enum Fit {
    /// It can be a zone of it.
    Zone,
    /// A sample on a preset: presets are made of instruments.
    SampleOnPreset(usize),
    No,
}

pub fn fit(item: Selection, parent: Selection) -> Fit {
    match (item, parent) {
        (Selection::Sample(_), Selection::Instrument(_))
        | (Selection::Instrument(_), Selection::Preset(_)) => Fit::Zone,
        (Selection::Sample(_), Selection::Preset(preset)) => Fit::SampleOnPreset(preset),
        _ => Fit::No,
    }
}

pub const SAMPLE_ON_PRESET: &str = "Presets play instruments, not samples";

impl Document {
    /// Offer `rect` as the place to drop something on the instrument or
    /// preset `parent`: as a new zone, or for the zone given.
    pub(super) fn zone_drop_zone(
        &self,
        ui: &Ui,
        cx: &mut Session,
        rect: Rect,
        parent: Selection,
        zone: Option<usize>,
    ) {
        let Some(item) = dragged_over(ui, cx, rect) else {
            return;
        };
        let parent_name = self.item_name(parent).unwrap_or_default();
        match fit(item.item, parent) {
            Fit::Zone => {
                let text = match zone {
                    Some(zone) => format!("Use it for zone {}", zone + 1),
                    None if self.selection == parent => "Add it as a zone".to_owned(),
                    None => format!("Add it as a zone of {parent_name}"),
                };
                let hint = DropHint {
                    text,
                    warning: false,
                };
                if claim(ui, cx, rect, hint) {
                    cx.actions.push(Action::DropOnZones {
                        item: (*item).clone(),
                        parent,
                        zone,
                    });
                }
            }
            Fit::SampleOnPreset(preset) => {
                let hint = DropHint {
                    text: format!("⚠ {SAMPLE_ON_PRESET}"),
                    warning: true,
                };
                if claim(ui, cx, rect, hint) {
                    cx.actions.push(Action::SampleOnPreset {
                        item: (*item).clone(),
                        preset,
                    });
                }
            }
            Fit::No => {}
        }
    }

    /// The editor takes samples for the instrument it shows, and
    /// instruments for the preset it shows.
    pub(super) fn editor_drop_zone(&self, ui: &Ui, cx: &mut Session, rect: Rect) {
        self.zone_drop_zone(ui, cx, rect, self.selection, None);
    }

    /// Anything dragged here from another SoundFont is copied.
    pub fn pane_drop_zone(&self, ui: &Ui, cx: &mut Session, rect: Rect) {
        let Some(item) = dragged_over(ui, cx, rect) else {
            return;
        };
        if item.doc == self.id {
            return;
        }
        let hint = DropHint {
            text: format!("Copy the {} to {}", item.item.noun(), self.name),
            warning: false,
        };
        if claim(ui, cx, rect, hint) {
            cx.actions.push(Action::CopyHere((*item).clone()));
        }
    }
}
