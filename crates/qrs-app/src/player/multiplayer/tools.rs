//! The see-through toolbar over a player's highway or tab in a duet: on Player 2's own window, and on each half of a
//! window the two share. Player 1's in a window of their own is the solo one (`Highway::tools`, `draw_tab_tools`),
//! which this one looks like.
use eframe::egui::{self, Align2, CursorIcon, Rect, Sense, Ui, pos2, vec2};
use qrs_ui::icons::{self, Icon};
use qrs_ui::paint::{self, Fill};
use qrs_ui::text::{self, Style};
use qrs_ui::theme::{is_dark, t};
use qrs_ui::tip::Tip;
use qrs_ui::units::{px, snap};
use qrs_ui::widgets::interact;

use super::super::highway::{
    HW_SIZE_TIP, HwOut, LAYOUT_KEY, LAYOUT_TIP, LYRICS_KEY, lyrics_tip, word_key, word_key_w,
};
use super::super::{PlayerView, dock, sizepop, txt};

/// The tab's key back to the bar being played.
const FOLLOW: &str = "Follow";

/// The part's key: its words' most and least width.
const PART_W: (f32, f32) = (120.0, 34.0);

/// What a toolbar shows this frame.
pub(super) struct Tools<'a> {
    pub(super) second: bool,
    pub(super) hw_on: bool,
    /// Over a light highway.
    pub(super) light: bool,
    /// The part's name, on a key that opens the song's parts. None: no key.
    pub(super) part: Option<&'a str>,
    /// Whether the tab follows the song. None: no key.
    pub(super) follow: Option<bool>,
    /// Whether the lyrics show. None: a song without them.
    pub(super) lyrics: Option<bool>,
    /// On a window of its own: the duet's layouts, and that window's full screen.
    pub(super) window: bool,
    pub(super) size_open: bool,
    pub(super) part_open: bool,
}

/// Where a toolbar's keys go: what has no room is left out (its keyboard key still works).
pub(super) struct Bar {
    pub(super) plate: Rect,
    size_label: Option<&'static str>,
    size_w: f32,
    part_w: Option<f32>,
    lyrics_w: Option<f32>,
}

/// What was clicked, the tip to show, and the keys the two cards hang from.
#[derive(Default)]
pub(super) struct Did {
    pub(super) view: bool,
    pub(super) size: bool,
    pub(super) part: bool,
    pub(super) follow: bool,
    pub(super) lyrics: bool,
    pub(super) layout: bool,
    pub(super) full: bool,
    pub(super) tip: Option<(Tip, egui::Pos2, Align2)>,
    pub(super) size_key: Option<Rect>,
    pub(super) part_key: Option<Rect>,
}

fn part_style() -> Style {
    Style::new(12.0, 700, t().text)
}

/// The part's key round `words` this wide: its margins, and the chevron after them.
fn part_key_w(words: f32) -> f32 {
    snap(px(10.0) + words + px(6.0 + 10.0 + 9.0))
}

impl Tools<'_> {
    fn tag(&self) -> &'static str {
        if self.second { "P2" } else { "P1" }
    }

    fn id(&self) -> &'static str {
        if self.second { "p2-tool" } else { "p1-tool" }
    }

    /// At the top right of `area`.
    pub(super) fn place(&self, ctx: &egui::Context, area: Rect) -> Bar {
        let (key, gap, pad) = (px(26.0), px(6.0), px(5.0));
        let word = |on: bool, w: &str| if on { word_key_w(ctx, w) + gap } else { 0.0 };
        let window = word(self.window, LAYOUT_KEY) + if self.window { key + gap } else { 0.0 };
        let fixed = 2.0 * pad
            + tag_w(ctx)
            + gap
            + PlayerView::rs_highway_w(ctx)
            + gap
            + word(self.follow.is_some(), FOLLOW)
            + window
            - gap;
        let room = area.width() - px(32.0);
        let words = if self.hw_on {
            sizepop::HW_KEY
        } else {
            sizepop::TAB_KEY
        };
        let mut size_label = Some(words);
        let mut size_w = sizepop::key_w(ctx, size_label);
        let mut lyrics_w = self.lyrics.map(|_| word_key_w(ctx, LYRICS_KEY));
        let named = |w: f32| part_key_w(w.min(px(PART_W.0)));
        let mut part_w = self
            .part
            .map(|name| named(text::width(ctx, name, part_style()).ceil()));
        let width = |size: f32, lyrics: Option<f32>, part: Option<f32>| {
            fixed + size + gap + [lyrics, part].into_iter().flatten().map(|w| w + gap).sum::<f32>()
        };
        // (a small window keeps room for the streak and the notice at the left)
        if width(size_w, lyrics_w, part_w) > room - px(198.0) {
            size_label = None;
            size_w = sizepop::key_w(ctx, None);
        }
        // then the part's name is cut, the Lyrics key goes, and the part's
        let over = width(size_w, lyrics_w, part_w) - room;
        if over > 0.0 {
            part_w = part_w.map(|w| (w - over).max(part_key_w(px(PART_W.1))).min(w));
        }
        if width(size_w, lyrics_w, part_w) > room + 0.5 {
            lyrics_w = None;
        }
        if width(size_w, lyrics_w, part_w) > room + 0.5 {
            part_w = None;
        }
        let w = snap(width(size_w, lyrics_w, part_w));
        let h = snap(key + 2.0 * pad);
        let at = pos2(snap(area.right() - px(16.0) - w), snap(area.top() + px(12.0)));
        Bar {
            plate: Rect::from_min_size(at, vec2(w, h)),
            size_label,
            size_w,
            part_w,
            lyrics_w,
        }
    }

    /// Whose it is, their part, Tab or Highway, the size key, back to the bar being played (the tab's), the lyrics,
    /// and a window's own keys.
    pub(super) fn draw(&self, ui: &mut Ui, bar: &Bar) -> Did {
        let ctx = ui.ctx().clone();
        let th = t();
        let plate = bar.plate;
        let id = self.id();
        interact(ui, plate, (id, "plate"), Sense::click()); // (a click between the keys doesn't reach the tab)
        let over = ctx
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|h| plate.contains(h))
            || self.size_open
            || self.part_open;
        let solid = ctx.animate_bool_with_time(egui::Id::new((id, "lit")), over, 0.2);
        let rest = match (is_dark(), self.hw_on) {
            (true, true) if !self.light => 0.4,
            (true, false) => 0.6,
            _ => 0.85,
        };
        let mut tu = ui.new_child(egui::UiBuilder::new().max_rect(plate));
        tu.multiply_opacity(rest + (1.0 - rest) * solid);
        let p = tu.painter().clone();
        paint::floating(&p, plate, Some(12.0));
        let (key, gap, pad) = (px(26.0), px(6.0), px(5.0));
        let top = plate.top() + pad;
        let tip_at = |r: Rect| pos2(r.right(), plate.bottom() + px(8.0));
        let mut x = plate.left() + pad;
        let mut next = |w: f32| {
            let r = Rect::from_min_size(pos2(x, top), vec2(w, key));
            x += w + gap;
            r
        };
        let mut did = Did::default();
        let mut tip = |r: Rect, tip: Tip| did.tip = Some((tip, tip_at(r), Align2::RIGHT_TOP));
        // (in a shared window Player 2's keys are Player 1's with Shift)
        let shift = |k: &str| {
            if self.second && !self.window {
                format!("Shift {k}")
            } else {
                k.to_owned()
            }
        };

        txt(
            &p,
            self.tag(),
            next(tag_w(&ctx)).center(),
            13.0,
            th.accent_ink,
            800,
            Align2::CENTER_CENTER,
            None,
        );

        if let Some((name, w)) = self.part.zip(bar.part_w) {
            let r = next(w);
            let resp = part_key(&tu, r, (id, "part"), name, self.part_open);
            if resp.hovered() && !self.part_open {
                tip(r, Tip::new(format!("Part: {name}")));
            }
            did.part = resp.clicked();
            did.part_key = Some(r);
        }

        let r = next(PlayerView::rs_highway_w(&ctx));
        let resp = interact(&tu, r, (id, "view"), Sense::click());
        PlayerView::draw_rs_highway(&p, r, self.hw_on, resp.hovered());
        if resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
            tip(r, Tip::new("Tab or the RS-style highway").keys(shift("V")));
        }
        did.view = resp.clicked();

        let r = next(bar.size_w);
        let resp = sizepop::size_key(&tu, &p, r, id, bar.size_label, self.size_open);
        if resp.hovered() && !self.size_open {
            let words = if self.hw_on {
                HW_SIZE_TIP
            } else {
                "Tab size: zoom, bar width, string spacing"
            };
            tip(r, Tip::new(words));
        }
        did.size = resp.clicked();
        did.size_key = Some(r);

        if let Some(on) = self.follow {
            let r = next(word_key_w(&ctx, FOLLOW));
            let resp = word_key(&tu, r, (id, "aim"), FOLLOW, on);
            if resp.hovered() {
                tip(r, Tip::new("Back to the bar being played"));
            }
            did.follow = resp.clicked();
        }
        if let Some((on, w)) = self.lyrics.zip(bar.lyrics_w) {
            let r = next(w);
            let resp = word_key(&tu, r, (id, "lyrics"), LYRICS_KEY, on);
            if resp.hovered() {
                tip(r, Tip::new(lyrics_tip(on)).keys(shift("Y")));
            }
            did.lyrics = resp.clicked();
        }
        if self.window {
            let r = next(word_key_w(&ctx, LAYOUT_KEY));
            let resp = word_key(&tu, r, (id, "duet_layout"), LAYOUT_KEY, false);
            if resp.hovered() {
                tip(r, Tip::new(LAYOUT_TIP).keys("F6"));
            }
            did.layout = resp.clicked();
            let r = next(key);
            let mut out = HwOut::default();
            out.full_screen_key(&tu, r, id, None, tip_at(r));
            did.full = !out.acts.is_empty();
            did.tip = out.tip.or(did.tip.take());
        }
        did
    }
}

/// The part's key: a recessed plate as the others', its name and a chevron.
fn part_key(ui: &Ui, r: Rect, id: (&str, &str), name: &str, open: bool) -> egui::Response {
    let th = t();
    let p = ui.painter();
    let resp = interact(ui, r, id, Sense::click());
    paint::inset(p, r, None, if open { 4.0 } else { 3.0 }, Fill::Base);
    if open {
        paint::ring(p, r, None, 1.5, th.accent, true);
    }
    let ink = if open { th.accent_ink } else { th.text };
    let chevron = r.right() - px(14.0);
    text::draw(
        p,
        name,
        pos2(r.left() + px(10.0), r.center().y),
        Align2::LEFT_CENTER,
        Style {
            color: ink,
            ..part_style()
        },
        Some(chevron - px(11.0) - r.left() - px(9.0)),
    );
    let icon = if open { Icon::Up } else { Icon::Down };
    icons::icon(p, icon, pos2(chevron, r.center().y), 10.0, ink);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// Where the parts' card goes under its key.
pub(super) fn part_rect(key: Rect, parts: usize, bounds: Rect) -> Rect {
    let size = dock::part_size(parts);
    let x = key.left().min(bounds.right() - size.x).max(bounds.left());
    let y = (key.bottom() + px(12.0))
        .min(bounds.bottom() - size.y)
        .max(bounds.top());
    Rect::from_min_size(pos2(snap(x), snap(y)), size)
}

/// The song's parts under a toolbar's part key, while `open`: a press outside them closes them. `keys`: how many have
/// a number key. Returns the one clicked.
pub(super) fn part_card(
    ui: &Ui,
    who: &'static str,
    key: Rect,
    bounds: Rect,
    (parts, picked, keys): (&[String], usize, usize),
    about: (&str, f64),
    open: &mut bool,
) -> Option<usize> {
    let card = part_rect(key, parts.len(), bounds);
    let outside = ui.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .press_origin()
                .is_some_and(|at| !card.contains(at) && !key.contains(at))
    });
    if outside {
        *open = false;
        return None;
    }
    interact(ui, card, (who, "parts-card"), Sense::click());
    paint::floating_opaque(ui.painter(), card, Some(16.0));
    let picked = dock::part_keys(ui, card, who, (parts, picked, keys), about);
    *open &= picked.is_none();
    picked
}

fn tag_w(ctx: &egui::Context) -> f32 {
    snap(text::width(ctx, "P2", Style::new(13.0, 800, t().text)).ceil() + px(12.0))
}
