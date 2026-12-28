//! Player 2's own window: their highway or tab from edge to edge, and over it what Player 1's full screen has, drawn
//! by the same code (`dock.rs`): a see-through toolbar at the top right, and small panels that fold to pills. The two
//! windows look alike, and nothing takes a strip of the window for itself.
use eframe::egui::{self, Align2, CursorIcon, Rect, Sense, Ui, pos2, vec2};
use qrs_ui::paint;
use qrs_ui::text::{self, Style};
use qrs_ui::theme::{is_dark, t};
use qrs_ui::tip::Tip;
use qrs_ui::units::{px, snap};
use qrs_ui::widgets::{ButtonStyle, button, interact};

use super::super::dock::{self, Card, Dock, PART, Page};
use super::super::highway::{self, HW_SIZE_TIP, Hud, HwOut, LYRICS_KEY, lyrics_tip, word_key, word_key_w};
use super::super::shapes_tile::{self, Shapes};
use super::super::tiles::{Words, hw_lyric_room, keep_left_of};
use super::super::{AppState, Nota, PlayerView, draw_tip, sizepop, txt};
use super::SecondPlayer;

const SCORE: &str = "score";
const SOUND: &str = "sound";

/// The tab's key back to the bar being played.
const FOLLOW: &str = "Follow";

/// The open panels' width.
const SCORE_W: f32 = 330.0;
const SOUND_W: f32 = 410.0;

/// The Audio panel's height, with the room it keeps from the window's edge.
const AUDIO_H: f32 = 256.0;

/// A window lower than this may have no room for the panels clear of the highway or the tab's rows: they go over them.
const SMALL_H: f32 = 450.0;

/// What the window keeps between frames.
pub(super) struct Chrome {
    pub(super) dock: Dock,
    /// The toolbar and the panels as last drawn: the wheel over them doesn't scroll the tab.
    over: Vec<Rect>,
    /// The size card is open, and the key it hangs from (on this window's toolbar or the split view's).
    pub(super) size_open: bool,
    pub(super) size_key: Rect,
    /// Where the window is on the screen.
    pub(super) place: super::place::Place,
    /// Screenshots: the window is drawn over the main one.
    #[cfg(feature = "shots")]
    pub(super) shot: bool,
}

impl Default for Chrome {
    fn default() -> Chrome {
        Chrome {
            dock: Dock::default(),
            over: Vec::new(),
            size_open: false,
            size_key: Rect::NOTHING,
            place: Default::default(),
            #[cfg(feature = "shots")]
            shot: false,
        }
    }
}

impl Chrome {
    pub(super) fn covers(&self, pos: egui::Pos2) -> bool {
        self.over.iter().any(|r| r.contains(pos))
    }
}

/// What Player 1's side knows this frame.
pub(super) struct Shared<'a> {
    pub(super) parts: &'a [String],
    pub(super) now: f64,
    pub(super) playing: bool,
    /// Why the song isn't running ("Paused", the count-in's number); empty while it plays.
    pub(super) status: &'a str,
    pub(super) nota: Nota,
    pub(super) loop_ab: Option<(f64, f64)>,
    pub(super) words: Words<'a>,
}

/// What was clicked that the window or the player must do.
#[derive(Default)]
pub(super) struct Asked {
    pub(super) part: Option<usize>,
    pub(super) full: bool,
}

impl SecondPlayer {
    /// The whole window.
    pub(super) fn surface(&mut self, ui: &mut Ui, st: &mut AppState, area: Rect, on: &Shared) -> Asked {
        let ctx = ui.ctx().clone();
        let mut asked = Asked::default();
        // (on the tab, clear of its scrollbar and the lock over it)
        let page = if self.hw_on {
            area
        } else {
            Rect::from_min_max(area.min, pos2(area.right() - 34.0, area.bottom()))
        };
        let bar = self.toolbar_rect(&ctx, page, !on.words.lines.is_empty());
        let plate = bar.plate;
        self.tab.plate = Some(plate);
        self.draw_view(ui, area, on.now, on.playing, on.nota, on.loop_ab, on.words);
        let streak = self.draw_streak(ui, area);

        self.shapes_pill = self.shapes_view().prepare(&st.config, on.now);
        let cards = self.cards(st, on);
        let mut shapes_tip = None;
        // the Audio panel goes under the pills, so the volume stays in reach
        let audio = self.rig.panel.then(|| {
            let top = (area.top() + px(102.0))
                .min(area.bottom() - AUDIO_H)
                .max(area.top());
            Rect::from_min_max(pos2(area.left(), top), area.max)
        });
        let mut avoid: Vec<Rect> = if let Some(r) = audio {
            vec![Rect::from_center_size(r.center(), vec2(580.0, 252.0))]
        } else if self.hw_on {
            self.highway.lanes.clone()
        } else {
            let (cur, next) = self.tab.cur_rows;
            [cur, next].into_iter().filter(|r| r.is_positive()).collect()
        };
        let (tab, hw);
        let spots: &[(Rect, &[dock::Corner])] = if self.hw_on || audio.is_some() {
            hw = dock::hw_spots(page);
            &hw
        } else {
            tab = dock::tab_spots(page, Some(plate));
            &tab
        };
        let mut docked = std::mem::take(&mut self.chrome.dock);
        // (they stay in reach, over the view: in a small window, and the only one open wherever it has no room, as a
        // click on its pill must open it)
        let open = |c: &&Card| dock::is_open(&st.config, Page::Second, c.id);
        let alone = audio.is_none() && cards.iter().filter(open).count() == 1;
        if (alone || area.height() < px(SMALL_H))
            && !docked.fits(&ctx, &st.config, Page::Second, spots, &avoid, &cards)
        {
            avoid.clear();
        }
        docked.place_or_fold(&ctx, &st.config, Page::Second, spots, &avoid, &cards);
        let pop = if self.chrome.size_open {
            sizepop::card_rect(self.chrome.size_key, sizepop::card_rows(self.hw_on), area)
        } else {
            Rect::NOTHING
        };
        let room = hw_lyric_room(area, self.highway.sky, docked.rects());
        let room = keep_left_of(room, pop.is_positive().then_some(pop));
        self.words_over(ui, on.words, area, room, on.now);
        let mut owner = |id: &'static str, ui: &Ui, r: Rect| match id {
            SCORE => self.score_card(ui, r),
            SOUND => self.sound_card(ui, st, r),
            shapes_tile::KEY => {
                let (h, tip) = self.shapes_view().draw_panel(ui, st, r, on.now, "p2-shapes-src");
                shapes_tip = tip;
                h
            }
            _ => self.part_card(ui, r, on, &mut asked),
        };
        let painted = docked.paint(ui, Page::Second, &cards, pop, &mut owner);
        if let Some((id, open)) = painted.set {
            dock::set_open(&mut st.config, Page::Second, id, open);
            // no room for them all: the one just opened stays
            if open && !docked.fits(&ctx, &st.config, Page::Second, spots, &avoid, &cards) {
                for c in cards.iter().filter(|c| c.id != id) {
                    dock::set_open(&mut st.config, Page::Second, c.id, false);
                }
            }
            st.save_config();
            ctx.request_repaint();
        }
        self.chrome.over = docked.rects().collect();
        self.chrome.over.push(plate);
        self.chrome.dock = docked;

        let tip = self.toolbar(ui, st, &bar, &mut asked);
        let left = streak.map_or(area.left() + px(16.0), |r| r.right() + px(8.0));
        self.notice(ui, pos2(left, area.top() + px(12.0)), plate.left() - px(12.0), on);
        if let Some(r) = audio {
            self.rig.draw(ui, r, st);
        } else if let Some((tip, pos, anchor)) = tip.or(painted.tip).or(shapes_tip) {
            draw_tip(ui.painter(), &tip, pos, anchor, area);
        }
        self.size_card(ui, st, area, true);
        asked
    }

    /// The open size card under its key, as Player 1's. `keys`: the arrows reach Player 2 (in their own window).
    pub(super) fn size_card(&mut self, ui: &Ui, st: &mut AppState, area: Rect, keys: bool) {
        if !self.chrome.size_open {
            return;
        }
        let mut card = sizepop::size_card(self.hw_on, &self.highway, &self.tab);
        if !keys {
            for row in &mut card.rows {
                (row.less.1, row.more.1) = ("", "");
            }
            if let Some((_, key)) = &mut card.strings {
                *key = "";
            }
        }
        let key = self.chrome.size_key;
        let rows = sizepop::card_rows(self.hw_on);
        self.chrome.over.push(sizepop::card_rect(key, rows, area));
        let open = &mut self.chrome.size_open;
        if let Some(act) = sizepop::draw_card(ui, "p2-size-pop", key, area, card, open) {
            self.resize(st, act);
        }
    }

    /// One of the size card's steps or its switch, kept as Player 2's own.
    pub(super) fn resize(&mut self, st: &mut AppState, act: &str) {
        use crate::duet::{
            HW_CAMERA_KEY, HW_INVERT_KEY, HW_SIZE_KEY, HW_SPEED_KEY, TAB_HEIGHT_KEY, TAB_WIDTH_KEY,
        };
        sizepop::resize(act, &mut self.tab, &mut self.highway);
        let (h, cfg) = (&self.highway, &mut st.config);
        match act {
            "hw_slower" | "hw_faster" | "hw_speed_reset" => cfg.set(HW_SPEED_KEY, h.speed as f64),
            "hw_smaller" | "hw_bigger" | "hw_size_reset" => {
                cfg.set(HW_SIZE_KEY, highway::size_pct(h.size) as f64);
            }
            "hw_steadier" | "hw_livelier" | "hw_camera_reset" => cfg.set(HW_CAMERA_KEY, h.camera as f64),
            "hw_invert" => cfg.set(HW_INVERT_KEY, h.invert),
            "tab_wider" | "tab_narrower" | "tab_width_reset" => {
                cfg.set(TAB_WIDTH_KEY, self.tab.width_k as f64);
            }
            "tab_taller" | "tab_shorter" | "tab_height_reset" => {
                cfg.set(TAB_HEIGHT_KEY, self.tab.height_k as f64);
            }
            "tab_shape_reset" => {
                cfg.set(TAB_WIDTH_KEY, 1.0);
                cfg.set(TAB_HEIGHT_KEY, 1.0);
            }
            _ => return, // (the zoom lasts as long as the song is open, as Player 1's)
        }
        st.save_config();
        st.ctx.request_repaint();
    }

    fn shapes_view(&mut self) -> Shapes<'_> {
        Shapes {
            chart: &self.chart,
            tile: &mut self.shapes,
            ear: false,
            second: true,
        }
    }

    fn cards(&self, st: &AppState, on: &Shared) -> Vec<Card> {
        let score = if self.rig.capture.is_none() {
            "no input".into()
        } else if self.scorer.counts().judged() > 0 {
            format!("{}  ·  {:.0}%", self.points(), self.scorer.accuracy() * 100.0)
        } else {
            "–".into()
        };
        let sound = if self.rig.capture.is_none() || self.rig.muted() {
            self.rig.label(&st.config).to_string()
        } else {
            format!(
                "{}  ·  {:.0}%",
                self.rig.label(&st.config),
                crate::duet::volume(&st.config) * 100.0
            )
        };
        let card = |id, title, size, pill| Card {
            id,
            title,
            size,
            pill,
            longest: Vec::new(),
        };
        vec![
            card(SCORE, "Score", vec2(px(SCORE_W), px(74.0)), score),
            card(SOUND, "Sound", vec2(px(SOUND_W), px(80.0)), sound),
            Card {
                longest: self.shapes.longest.clone(),
                ..card(
                    shapes_tile::KEY,
                    "Shapes",
                    shapes_tile::shapes_panel_size(),
                    self.shapes_pill.clone(),
                )
            },
            card(PART, "Part", dock::part_size(on.parts.len()), self.label.clone()),
        ]
    }

    fn points(&self) -> String {
        crate::home::group_digits(self.scorer.score() as usize)
    }

    fn score_card(&self, ui: &Ui, r: Rect) -> f32 {
        let th = t();
        let values = [
            ("POINTS", self.points()),
            ("ACCURACY", format!("{:.0}%", self.scorer.accuracy() * 100.0)),
            ("STREAK", self.scorer.streak.to_string()),
            ("BEST", self.scorer.best_streak.to_string()),
        ];
        let w = r.width() / values.len() as f32;
        for (i, (name, value)) in values.iter().enumerate() {
            let x = r.left() + w * (i as f32 + 0.5);
            for (s, y, size, ink) in [
                (*name, 25.0, 11.0, th.caption),
                (value.as_str(), 48.0, 19.0, th.text),
            ] {
                txt(
                    ui.painter(),
                    s,
                    pos2(x, r.top() + px(y)),
                    size,
                    ink,
                    800,
                    Align2::CENTER_CENTER,
                    Some(w - px(6.0)),
                );
            }
        }
        px(74.0)
    }

    /// The guitar's volume and pan, the input's level, and the key of the Audio panel (input, tone and amp).
    fn sound_card(&mut self, ui: &Ui, st: &mut AppState, r: Rect) -> f32 {
        let th = t();
        let p = ui.painter();
        let cy = r.top() + px(44.0);
        let label = if self.chart.arr.is_bass { "BASS" } else { "GUITAR" };
        let at = pos2(r.right() - px(12.0), cy);
        let (guitar, toggle) = PlayerView::mix_dial(ui, st, at, true, Some((label, self.rig.muted())));
        if toggle {
            self.rig.mute(st);
        }
        let at = pos2(guitar.left() - px(12.0), cy);
        let (pan, _) = PlayerView::mix_dial(ui, st, at, true, None);
        let x = r.left() + px(12.0);
        let key = Rect::from_min_max(
            pos2(x, r.top() + px(20.0)),
            pos2(pan.left() - px(12.0), r.top() + px(52.0)),
        );
        if button(
            ui,
            key,
            "p2_audio",
            "Audio",
            "G",
            ButtonStyle::active(self.rig.panel),
        )
        .clicked()
        {
            self.rig.toggle_panel();
        }
        let meter = Rect::from_min_size(pos2(x, r.top() + px(62.0)), vec2(key.width(), px(6.0)));
        p.rect_filled(meter, px(3.0), th.screen);
        if let Some(capture) = &self.rig.capture {
            let level = (capture.level().max(0.001).log10() / 3.0 + 1.0).clamp(0.0, 1.0);
            if level > 0.0 {
                let lit = Rect::from_min_size(meter.min, vec2(meter.width() * level, meter.height()));
                p.rect_filled(lit, px(3.0), th.accent);
            }
        }
        px(80.0)
    }

    fn part_card(&self, ui: &Ui, r: Rect, on: &Shared, asked: &mut Asked) -> f32 {
        let parts = (on.parts, self.part, 9);
        asked.part = dock::part_keys(ui, r, "p2_part", parts, (&self.tuning, on.now)).or(asked.part);
        dock::part_size(on.parts.len()).y
    }

    /// Player 1's streak plate, on Player 2's streak. Returns its place while it shows.
    fn draw_streak(&mut self, ui: &mut Ui, area: Rect) -> Option<Rect> {
        let clock = ui.ctx().input(|i| i.time);
        let heat = self.streak_fx.update(clock, self.scorer.streak);
        if !self.hw_on || self.rig.capture.is_none() {
            return None;
        }
        self.highway.hud = Hud {
            streak: self.scorer.streak,
            mult: 0,
            heat,
        };
        self.highway.draw_hud(ui, area)
    }

    /// `words`: the song has lyrics, so there's a key for them.
    fn toolbar_rect(&self, ctx: &egui::Context, area: Rect, words: bool) -> Bar {
        let (key, gap, pad) = (px(26.0), px(6.0), px(5.0));
        let lyrics_w = words.then(|| word_key_w(ctx, LYRICS_KEY));
        let rest = 2.0 * pad
            + lyrics_w.map_or(0.0, |w| w + gap)
            + tag_w(ctx)
            + gap
            + PlayerView::rs_highway_w(ctx)
            + gap
            + if self.hw_on {
                0.0
            } else {
                word_key_w(ctx, FOLLOW) + gap
            }
            + key;
        let words = if self.hw_on {
            sizepop::HW_KEY
        } else {
            sizepop::TAB_KEY
        };
        let full = sizepop::key_w(ctx, Some(words));
        // (a small window keeps room for the streak and the notice at the left)
        let (size_label, size_w) = if rest + gap + full <= area.width() - px(230.0) {
            (Some(words), full)
        } else {
            (None, sizepop::key_w(ctx, None))
        };
        let w = snap(rest + gap + size_w);
        let h = snap(key + 2.0 * pad);
        let at = pos2(snap(area.right() - px(16.0) - w), snap(area.top() + px(12.0)));
        Bar {
            plate: Rect::from_min_size(at, vec2(w, h)),
            size_label,
            size_w,
            lyrics_w,
        }
    }

    /// The toolbar, as Player 1's highway has it: whose window it is, Tab or Highway, the size key, back to the bar
    /// being played (the tab's), the lyrics and full screen. Returns the tip to show.
    fn toolbar(
        &mut self,
        ui: &mut Ui,
        st: &mut AppState,
        bar: &Bar,
        asked: &mut Asked,
    ) -> Option<(Tip, egui::Pos2, Align2)> {
        let ctx = ui.ctx().clone();
        let th = t();
        let plate = bar.plate;
        interact(ui, plate, "p2-tools", Sense::click()); // (a click between the keys doesn't reach the tab)
        let over = ctx
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|h| plate.contains(h))
            || self.chrome.size_open;
        let solid = ctx.animate_bool_with_time(egui::Id::new("p2-tools-lit"), over, 0.2);
        let rest = match (is_dark(), self.hw_on) {
            (true, true) if !self.highway.backdrop.is_light() => 0.4,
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
        let mut out = HwOut::default();

        let r = Rect::from_min_size(pos2(plate.left() + pad, top), vec2(tag_w(&ctx), key));
        txt(
            &p,
            TAG,
            r.center(),
            13.0,
            th.accent_ink,
            800,
            Align2::CENTER_CENTER,
            None,
        );

        let r = Rect::from_min_size(
            pos2(r.right() + gap, top),
            vec2(PlayerView::rs_highway_w(&ctx), key),
        );
        let resp = interact(&tu, r, "p2-view", Sense::click());
        PlayerView::draw_rs_highway(&p, r, self.hw_on, resp.hovered());
        if resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
            out.tip = Some((
                Tip::new("Tab or the RS-style highway").keys("V"),
                tip_at(r),
                Align2::RIGHT_TOP,
            ));
        }
        let switch = resp.clicked();

        let r = Rect::from_min_size(pos2(r.right() + gap, top), vec2(bar.size_w, key));
        let resp = sizepop::size_key(&tu, &p, r, "p2", bar.size_label, self.chrome.size_open);
        self.chrome.size_key = r;
        if resp.hovered() && !self.chrome.size_open {
            let tip = if self.hw_on {
                HW_SIZE_TIP
            } else {
                "Tab size: zoom, bar width, string spacing"
            };
            out.tip = Some((Tip::new(tip), tip_at(r), Align2::RIGHT_TOP));
        }
        if resp.clicked() {
            self.chrome.size_open = !self.chrome.size_open;
        }

        let mut x = r.right() + gap;
        if !self.hw_on {
            let r = Rect::from_min_size(pos2(x, top), vec2(word_key_w(&ctx, FOLLOW), key));
            let resp = word_key(&tu, r, ("p2-tool", "aim"), FOLLOW, self.tab.follow);
            if resp.hovered() {
                let tip = Tip::new("Back to the bar being played");
                out.tip = Some((tip, tip_at(r), Align2::RIGHT_TOP));
            }
            if resp.clicked() {
                self.tab.follow = true;
                self.tab.jump = true;
            }
            x = r.right() + gap;
        }
        if let Some(w) = bar.lyrics_w {
            let r = Rect::from_min_size(pos2(x, top), vec2(w, key));
            let resp = word_key(&tu, r, ("p2-tool", "lyrics"), LYRICS_KEY, self.lyrics);
            if resp.hovered() {
                let tip = Tip::new(lyrics_tip(self.lyrics)).keys("Y");
                out.tip = Some((tip, tip_at(r), Align2::RIGHT_TOP));
            }
            if resp.clicked() {
                self.toggle_lyrics(st);
            }
            x = r.right() + gap;
        }

        let r = Rect::from_min_size(pos2(x, top), vec2(key, key));
        out.full_screen_key(&tu, r, "p2-tool", tip_at(r));
        asked.full |= !out.acts.is_empty();
        if switch {
            self.toggle_view(st);
        }
        out.tip
    }

    /// Top left, only when there's something to say: the song isn't running, or something is wrong.
    fn notice(&self, ui: &Ui, at: egui::Pos2, right: f32, on: &Shared) {
        let failed = self
            .error
            .as_ref()
            .filter(|(_, at)| at.elapsed().as_secs() < 4)
            .map(|(e, _)| e.as_str());
        // (view only is a choice, not a fault: the Sound pill says so)
        let input = (self.rig.capture.is_none() && !self.rig.view_only()).then(|| self.rig.message());
        let words: Vec<&str> = [(!on.status.is_empty()).then_some(on.status), failed.or(input)]
            .into_iter()
            .flatten()
            .collect();
        if words.is_empty() {
            return;
        }
        let words = words.join("  ·  ");
        let th = t();
        let style = Style::new(14.0, 700, th.text);
        let w = (text::width(ui.ctx(), &words, style).ceil() + px(28.0)).min(right - at.x);
        if w < px(40.0) {
            return;
        }
        let r = Rect::from_min_size(at, vec2(w, px(36.0)));
        paint::floating(ui.painter(), r, Some(12.0));
        txt(
            ui.painter(),
            &words,
            r.center(),
            14.0,
            th.text,
            700,
            Align2::CENTER_CENTER,
            Some(w - px(20.0)),
        );
    }
}

/// The toolbar's plate, its size key's words (None: its icon alone) and width.
struct Bar {
    plate: Rect,
    size_label: Option<&'static str>,
    size_w: f32,
    /// The Lyrics key's width; None: a song without them.
    lyrics_w: Option<f32>,
}

const TAG: &str = "P2";

fn tag_w(ctx: &egui::Context) -> f32 {
    snap(text::width(ctx, TAG, Style::new(13.0, 800, t().text)).ceil() + px(12.0))
}
