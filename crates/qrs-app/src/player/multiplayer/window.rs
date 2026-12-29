//! Player 2's own window, or their half of a shared one: their highway or tab from edge to edge, and over it what
//! Player 1's full screen has, drawn by the same code (`dock.rs`): a see-through toolbar at the top right, and small
//! panels that fold to pills. The two players' views look alike, and nothing takes a strip of theirs for itself.
use eframe::egui::{self, Align2, Rect, Ui, pos2, vec2};
use qrs_ui::paint;
use qrs_ui::text::{self, Style};
use qrs_ui::theme::{in_art, t};
use qrs_ui::units::{pixels, px, snap};
use qrs_ui::widgets::{ButtonStyle, button};

use super::super::dock::{self, Card, Dock, PART, Page};
use super::super::highway::{self, Hud};
use super::super::shapes_tile::{self, Shapes};
use super::super::tiles::{Words, hw_lyric_room, keep_left_of};
use super::super::{AppState, Nota, PlayerView, caps, draw_tip, sizepop, txt};
use super::SecondPlayer;
use super::tools::{self, Tools};

const SCORE: &str = "score";
const SOUND: &str = "sound";

/// The open panels' width.
const SCORE_W: f32 = 330.0;
const SOUND_W: f32 = 440.0;
const SOUND_H: f32 = 112.0;

/// Lyrics with less room than this beside the panels go under them.
const WORDS_W: f32 = 240.0;
/// The line being sung and the next one, a row each at their largest, with the room round them.
const WORDS_H: f32 = 66.0;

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
    /// The song's parts are open under the toolbar's part key (a shared window's: its own has a panel for them).
    pub(super) part_open: bool,
    part_key: Rect,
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
            part_open: false,
            part_key: Rect::NOTHING,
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
    /// The room their cards may take, the whole of what the two players share. None: this window is theirs alone.
    pub(super) split: Option<Rect>,
    /// What the words of both halves of a shared window keep clear of.
    pub(super) clear: Clear,
}

/// What was clicked that the window or the player must do.
#[derive(Default)]
pub(super) struct Asked {
    pub(super) part: Option<usize>,
    pub(super) full: bool,
    /// The next layout of the duet.
    pub(super) layout: bool,
}

impl SecondPlayer {
    /// Their whole window, or their half of a shared one.
    pub(super) fn surface(&mut self, ui: &mut Ui, st: &mut AppState, area: Rect, on: &Shared) -> Asked {
        // (on the tab, clear of its scrollbar and the lock over it)
        let page = view_room(area, self.hw_on);
        let label = self.label.clone();
        let tools = Tools {
            second: true,
            hw_on: self.hw_on,
            light: self.highway.backdrop.is_light(),
            part: on.split.is_some().then_some(label.as_str()),
            follow: (!self.hw_on).then_some(self.tab.follow),
            lyrics: (!on.words.lines.is_empty()).then_some(self.lyrics),
            window: on.split.is_none(),
            size_open: self.chrome.size_open,
            part_open: self.chrome.part_open,
        };
        let bar = tools.place(ui.ctx(), page);
        self.tab.plate = Some(bar.plate);
        self.draw_view(ui, area, on.now, on.playing, on.nota, on.loop_ab, on.words);
        if on.split.is_some() && self.hw_on {
            highway::round_corners(ui.painter(), area, px(super::ROUND));
        }
        // (over a dark stage the smoked glass in every theme, as Player 1's)
        if self.hw_on && !self.highway.backdrop.is_light() {
            in_art(|| self.over_view(ui, st, (area, page), &tools, &bar, on))
        } else {
            self.over_view(ui, st, (area, page), &tools, &bar, on)
        }
    }

    /// The toolbar, the panels and the words over their view.
    fn over_view(
        &mut self,
        ui: &mut Ui,
        st: &mut AppState,
        (area, page): (Rect, Rect),
        tools: &Tools,
        bar: &tools::Bar,
        on: &Shared,
    ) -> Asked {
        let ctx = ui.ctx().clone();
        let mut asked = Asked::default();
        let plate = bar.plate;
        let bounds = on.split.unwrap_or(area);
        let streak = self.draw_streak(ui, area);

        self.shapes_pill = self.shapes_view().prepare(&st.config, on.now);
        let cards = self.cards(st, on);
        let mut shapes_tip = None;
        // the Audio panel goes under the pills, so the volume stays in reach
        // (in a shared window it's over both halves: `draw_split`)
        let audio = (self.rig.panel && on.split.is_none()).then(|| {
            let top = (area.top() + px(102.0))
                .min(area.bottom() - AUDIO_H)
                .max(area.top());
            Rect::from_min_max(pos2(area.left(), top), area.max)
        });
        let mut avoid: Vec<Rect> = if let Some(r) = audio {
            vec![Rect::from_center_size(r.center(), vec2(580.0, 252.0))]
        } else if self.hw_on {
            Vec::new() // (`still`)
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
        let still = (self.hw_on && audio.is_none()).then(|| self.highway.reach.clone());
        // (they stay in reach, over the view: in a small window, and the only one open wherever it has no room, as a
        // click on its pill must open it)
        let open = |c: &&Card| dock::is_open(&st.config, Page::Second, c.id);
        let alone = audio.is_none() && cards.iter().filter(open).count() == 1;
        if let Some(reach) = &still {
            docked.place_still(&ctx, &st.config, Page::Second, spots, reach, &cards);
        } else {
            if (alone || area.height() < px(SMALL_H))
                && !docked.fits(&ctx, &st.config, Page::Second, spots, &avoid, &cards)
            {
                avoid.clear();
            }
            docked.place_or_fold(&ctx, &st.config, Page::Second, spots, &avoid, &cards);
        }
        let pop = if self.chrome.size_open {
            sizepop::card_rect(self.chrome.size_key, sizepop::card_rows(self.hw_on), bounds)
        } else if self.chrome.part_open {
            tools::part_rect(self.chrome.part_key, on.parts.len(), bounds)
        } else {
            Rect::NOTHING
        };
        let room = if on.split.is_some() {
            let clear = on.clear.and(area, &self.highway, &docked);
            clear.words_room(area, self.highway.sky, &docked)
        } else {
            words_room(area, self.highway.sky, &docked)
        };
        let room = keep_left_of(room, pop.is_positive().then_some(pop));
        self.words_over(ui, on.words, area, room, on.now);
        let mut owner = |id: &'static str, ui: &Ui, r: Rect| match id {
            SCORE => self.score_card(ui, r),
            SOUND => self.sound_card(ui, st, r, on.split.is_none()),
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
            let fits = match &still {
                Some(reach) => docked.fits_still(&ctx, &st.config, Page::Second, spots, reach, &cards),
                None => docked.fits(&ctx, &st.config, Page::Second, spots, &avoid, &cards),
            };
            if open && !fits {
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

        let mut did = tools.draw(ui, bar);
        self.chrome.size_key = did.size_key.unwrap_or(Rect::NOTHING);
        self.chrome.part_key = did.part_key.unwrap_or(Rect::NOTHING);
        self.chrome.size_open ^= did.size;
        self.chrome.part_open = (self.chrome.part_open ^ did.part) && did.part_key.is_some();
        (asked.full, asked.layout) = (did.full, did.layout);
        if did.follow {
            self.tab.follow = true;
            self.tab.jump = true;
        }
        if did.lyrics {
            self.toggle_lyrics(st);
        }
        if did.view {
            self.toggle_view(st);
        }
        let tip = did.tip.take();
        let left = streak.map_or(area.left() + px(16.0), |r| r.right() + px(8.0));
        self.notice(ui, pos2(left, area.top() + px(12.0)), plate.left() - px(12.0), on);
        if let Some(r) = audio {
            self.rig.draw(ui, r, st);
        } else if let Some((tip, pos, anchor)) = tip.or(painted.tip).or(shapes_tip) {
            draw_tip(ui.painter(), &tip, pos, anchor, bounds);
        }
        self.size_card(ui, st, bounds, on.split.is_none());
        if self.chrome.part_open {
            let parts = (on.parts, self.part, 0);
            let (key, open) = (self.chrome.part_key, &mut self.chrome.part_open);
            let about = (self.tuning.as_str(), on.now);
            let picked = tools::part_card(ui, "p2_parts", key, bounds, parts, about, open);
            asked.part = picked.or(asked.part);
        }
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
        let mut cards = vec![
            // (as Player 1's: the row stays put while the score grows)
            Card {
                longest: vec!["888,888  ·  100%".into()],
                ..card(SCORE, "Score", vec2(px(SCORE_W), px(74.0)), score)
            },
            Card {
                longest: self.shapes.longest.clone(),
                ..card(
                    shapes_tile::KEY,
                    "Shapes",
                    shapes_tile::shapes_panel_size(),
                    self.shapes_pill.clone(),
                )
            },
        ];
        // (in a shared window the parts hang from the toolbar)
        if on.split.is_none() {
            cards.push(card(
                PART,
                "Part",
                dock::part_size(on.parts.len()),
                self.label.clone(),
            ));
        }
        // (last, at the row's far end: the ones before it stand where Player 1's do. The Audio panel over a shared
        // window has the volumes at its top)
        if on.split.is_none() || !self.rig.panel {
            cards.push(card(SOUND, "Sound", vec2(px(SOUND_W), px(SOUND_H)), sound));
        }
        cards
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

    /// At the left the input's level and the key of the Audio panel, at the right the pan and the volume as Player 1
    /// has them in the footer.
    fn sound_card(&mut self, ui: &Ui, st: &mut AppState, r: Rect, own: bool) -> f32 {
        let th = t();
        let p = ui.painter();
        let pad = px(12.0);
        let volumes = self.volumes(ui, st, pos2(r.right() - pad, r.top() + px(SOUND_H / 2.0)));
        let (x, right) = (r.left() + pad, volumes.left() - px(16.0));
        caps(
            p,
            "SOUND",
            pos2(x, r.top() + px(8.0)),
            11.0,
            Align2::LEFT_TOP,
            None,
        );
        caps(
            p,
            "INPUT",
            pos2(x, r.top() + px(34.0)),
            11.0,
            Align2::LEFT_TOP,
            None,
        );
        let level = self.rig.capture.as_ref().map_or(0.0, |c| c.level());
        let meter = Rect::from_min_max(pos2(x, r.top() + px(53.0)), pos2(right, r.top() + px(61.0)));
        qrs_ui::knobs::led_meter(p, level, meter, if meter.width() < px(120.0) { 10 } else { 18 });
        let words = "Input, tone, amp";
        let style = Style::new(14.0, 700, th.text);
        let whole = text::width(ui.ctx(), words, style) + px(52.0) <= meter.width();
        let key = Rect::from_min_max(pos2(x, r.top() + px(70.0)), pos2(right, r.top() + px(102.0)));
        let label = if whole { words } else { "Input" };
        let active = ButtonStyle {
            size: 14.0,
            ..ButtonStyle::active(self.rig.panel)
        };
        // (G is a key of their `own` window)
        let hint = if whole && own { "G" } else { "" };
        if button(ui, key, "p2_audio", label, hint, active).clicked() {
            self.rig.toggle_panel();
        }
        px(SOUND_H)
    }

    /// The pan and the volume, ending at `at` (their right middle), on a faint plate of the page's colour: the glass
    /// they lie on shows through. Returns the plate.
    pub(super) fn volumes(&mut self, ui: &Ui, st: &mut AppState, at: egui::Pos2) -> Rect {
        let th = t();
        let p = ui.painter();
        let label = if self.chart.arr.is_bass { "BASS" } else { "GUITAR" };
        let back = p.add(egui::Shape::Noop);
        let (dial, toggle) =
            PlayerView::second_volume(ui, st, pos2(at.x - px(6.0), at.y), label, self.rig.muted());
        if toggle {
            self.rig.mute(st);
        }
        let line = snap(dial.left() - px(8.0));
        let size = vec2(px(46.0), px(56.0));
        let pan = Rect::from_min_size(
            pos2(snap(line - px(8.0) - size.x), snap(at.y - size.y / 2.0)),
            size,
        );
        PlayerView::draw_pan_knob(ui, st, pan, true);
        p.line_segment(
            [pos2(line, at.y - px(20.0)), pos2(line, at.y + px(20.0))],
            egui::Stroke::new(px(1.0).max(pixels(1.0)), th.line.gamma_multiply(0.7)),
        );
        let plate = Rect::from_min_max(
            pos2(pan.left() - px(8.0), at.y - px(40.0)),
            pos2(at.x, at.y + px(40.0)),
        );
        let faint = egui::epaint::RectShape::filled(plate, px(18.0), th.base.gamma_multiply(0.35));
        p.set(back, faint);
        plate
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

/// What of a player's `area` their toolbar and panels lie on: the highway fills it, the tab has its scrollbar at the
/// right.
pub(super) fn view_room(area: Rect, hw_on: bool) -> Rect {
    if hw_on {
        area
    } else {
        Rect::from_min_max(area.min, pos2(area.right() - 34.0, area.bottom()))
    }
}

/// What the words over the highways of a shared window keep clear of in either half, so both players have them in the
/// same place, and there while the cameras move: the folded panels and the far ends, measured from a half's edges.
#[derive(Clone, Copy)]
pub(super) struct Clear {
    /// From a half's top down to the folded panels' foot.
    down: f32,
    /// From its right edge in to their left end.
    side: f32,
    /// From its top down to the highest the highway comes with the hand anywhere on the neck.
    sky: f32,
}

impl Clear {
    pub(super) const NONE: Clear = Clear {
        down: 0.0,
        side: 0.0,
        sky: f32::INFINITY,
    };

    /// This and what one player's highway and panels in `half` take.
    pub(super) fn and(mut self, half: Rect, highway: &highway::Highway, docked: &Dock) -> Clear {
        for (_, r, _) in docked.cards.iter().filter(|c| !c.2) {
            self.down = self.down.max(r.bottom() - half.top());
            self.side = self.side.max(half.right() - r.left());
        }
        let tops = highway.reach.iter().map(|r| r.top() - half.top());
        self.sky = tops.fold(self.sky, f32::min);
        self
    }

    /// Where the words go in `half`: under the panels, on the whole width, where the line sung and the next one have
    /// the height; else beside them. A player's own open panels move only their own words.
    pub(super) fn words_room(self, half: Rect, sky: f32, docked: &Dock) -> Rect {
        let open = || docked.cards.iter().filter(|c| c.2).map(|c| c.1);
        let whole = hw_lyric_room(half, sky, std::iter::empty());
        let top = open()
            .map(|r| r.bottom())
            .fold(whole.top().max(half.top() + self.down), f32::max);
        if half.top() + self.sky.min(sky - half.top()) - px(10.0) - top >= px(WORDS_H) {
            return Rect::from_min_max(pos2(whole.left(), top), whole.max);
        }
        let beside = hw_lyric_room(half, sky, open());
        let right = beside.right().min(half.right() - self.side - px(16.0));
        if right - beside.left() >= px(WORDS_W) {
            return Rect::from_min_max(beside.min, pos2(right, beside.bottom()));
        }
        words_room(half, sky, docked)
    }
}

/// Where the words go over a highway in `area`: beside the panels, or under them where that leaves too little.
pub(super) fn words_room(area: Rect, sky: f32, docked: &Dock) -> Rect {
    let beside = hw_lyric_room(area, sky, docked.rects());
    if beside.width() >= px(WORDS_W) {
        return beside;
    }
    let under = hw_lyric_room(area, sky, std::iter::empty());
    let top = docked.rects().map(|r| r.bottom()).fold(under.top(), f32::max);
    Rect::from_min_max(pos2(under.left(), top.min(under.bottom())), under.max)
}
