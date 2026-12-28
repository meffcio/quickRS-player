//! A guitar's place between the speakers, set with the mouse: the gestures the pan knobs and Settings' sliders share.
//! Ctrl goes finely, the right button sets the other player's as a mirror of it, and while it does a card by the
//! pointer shows both, as the other's knob is often in another window or on another page.

use eframe::egui;
use egui::{Align2, LayerId, Order, Rect, Ui, pos2, vec2};
use qrs_ui::paint;
use qrs_ui::text::{self, Style};
use qrs_ui::theme::t;
use qrs_ui::units::{px, snap};

use crate::duet;

/// How far a pan moves with Ctrl held, of what it does without.
pub const FINE_RATE: f32 = 0.2;

/// Ctrl is held.
pub fn fine(ui: &Ui) -> bool {
    ui.input(|i| i.modifiers.ctrl || i.modifiers.command)
}

/// The right button is held.
pub fn mirrors(ui: &Ui) -> bool {
    ui.input(|i| i.pointer.secondary_down())
}

/// Both pans while they're set as mirrors, over everything by the control at `by`: whose is where, and the two on one
/// line from the left speaker to the right. The one held (`second`: Player 2's) is lit, the other follows in a ring.
pub fn mirror_card(ctx: &egui::Context, by: Rect, second: bool, pans: [f32; 2]) -> Rect {
    let _steady = text::steady();
    let th = t();
    let screen = ctx.content_rect().shrink(px(8.0));
    let size = vec2(snap(px(212.0)), snap(px(66.0)));
    let y = if by.min.y - px(8.0) - size.y >= screen.min.y {
        by.min.y - px(8.0) - size.y
    } else {
        by.max.y + px(8.0)
    };
    let x = (by.center().x - size.x / 2.0).clamp(screen.min.x, (screen.max.x - size.x).max(screen.min.x));
    let card = Rect::from_min_size(pos2(snap(x), snap(y)), size);
    let p = ctx.layer_painter(LayerId::new(Order::Tooltip, egui::Id::new("pan-mirror")));
    paint::floating_opaque(&p, card, Some(14.0));
    let (left, right) = (card.min.x + px(18.0), card.max.x - px(18.0));
    let line = card.max.y - px(20.0);
    let ink = |i: usize| {
        if (i == 1) == second {
            th.accent_ink
        } else {
            th.text
        }
    };
    for (i, (x, anchor)) in [(left, Align2::LEFT_CENTER), (right, Align2::RIGHT_CENTER)]
        .into_iter()
        .enumerate()
    {
        text::draw(
            &p,
            &format!("P{}  {}", i + 1, duet::pan_label(pans[i])),
            pos2(x, card.min.y + px(19.0)),
            anchor,
            Style::new(14.0, 800, ink(i)),
            None,
        );
    }
    let stroke = |w: f32, c| egui::Stroke::new(px(w), c);
    p.line_segment([pos2(left, line), pos2(right, line)], stroke(3.0, th.tick));
    let mid = (left + right) / 2.0;
    p.line_segment(
        [pos2(mid, line - px(6.0)), pos2(mid, line + px(6.0))],
        stroke(1.5, th.caption),
    );
    // (the one held last, over the other where they meet)
    for i in [usize::from(!second), usize::from(second)] {
        let at = pos2(mid + pans[i] * (right - left) / 2.0, line);
        if (i == 1) == second {
            p.circle_filled(at, px(6.0), ink(i));
        } else {
            p.circle(at, px(6.0), th.base, stroke(2.0, ink(i)));
        }
    }
    card
}
