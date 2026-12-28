//! Local duet. Only the main player owns the transport, playback and practice rules.
//! The second chart, camera, input, amp and score survive changes of layout.
use eframe::egui::{self, Align2, Event, Key, Rect, Ui, ViewportBuilder, ViewportCommand, pos2, vec2};
use qrs_analysis::detect::Live;
use qrs_analysis::instrument::Instrument;
use qrs_analysis::{Judgement, Pluck, Scorer};
mod audio;
mod place;
mod results;
mod scale;
mod window;
use crate::duet::Layout;
pub use audio::MenuGuitar;
use audio::Rig;
use qrs_ui::theme::t;
use qrs_ui::tip::Tip;
use qrs_ui::units;
use qrs_ui::widgets::{ButtonStyle, Segmented, button, segmented};
pub(super) use results::SecondResult;

use super::{
    AppState, Chart, Nota, PlayerView, TabCtx, TabView, highway, highway::Highway, sizepop, tab::Score,
    tiles, txt,
};

pub(super) struct SecondPlayer {
    part: usize,
    label: String,
    tuning: String,
    chart: Chart,
    highway: Highway,
    hw_on: bool,
    /// The song's words over their highway or under their tab.
    lyrics: bool,
    tab: TabView,
    /// The toolbar and panels over the view in Player 2's own window.
    chrome: window::Chrome,
    streak_fx: qrs_ui::streak::StreakFx,
    shapes: super::shapes_tile::ShapesTile,
    shapes_pill: String,
    scorer: Scorer,
    states: Vec<Option<Judgement>>,
    rig: Rig,
    error: Option<(String, std::time::Instant)>,
    /// The run is whole so far, as `PlayerView::run_scored` is for Player 1.
    pub(super) whole: bool,
    /// The run was kept (or found not to count) when the song ended.
    pub(super) recorded: bool,
    /// What was heard of their guitar: a run it wasn't heard in isn't kept, as Player 1's isn't.
    pub(super) heard: super::heard::Heard,
}

impl PlayerView {
    fn second_part(&self, st: &AppState, part: usize) -> anyhow::Result<SecondPlayer> {
        let info = &self.entry.arrangements[part];
        // Always start with the whole arrangement, without changing P1's levels or progress.
        let arr = if info.key == self.part_key {
            self.dd
                .as_ref()
                .map_or_else(|| self.chart.arr.clone(), |d| (*d.base).clone())
        } else {
            let sk = (!self.entry.song_key.is_empty()).then_some(self.entry.song_key.as_str());
            qrs_formats::Package::open(&self.entry.path, &st.keys, sk)?.load(Some(&info.key), 1.0)?
        };
        Ok(self.build_second(st, part, arr))
    }

    pub(super) fn build_second(
        &self,
        st: &AppState,
        part: usize,
        mut arr: qrs_formats::Arrangement,
    ) -> SecondPlayer {
        let info = &self.entry.arrangements[part];
        if self.no_capo {
            arr.drop_capo();
        }
        let tuning = super::tuning_words(&arr);
        let mut chart = Chart::new(arr, self.transport.duration(), &self.nota);
        chart.key = self.song_key.or(chart.key);
        let mut scorer = Scorer::new(&chart.arr);
        let instrument = match (chart.arr.is_bass, chart.n_strings) {
            (false, _) => Instrument::Guitar,
            (true, 5) => Instrument::Bass5,
            _ => Instrument::Bass,
        };
        scorer.set_instrument(instrument);
        scorer.transpose(self.mixer.pitch);
        scorer.reset_from(self.now());
        Self::link_groups(&mut chart, &scorer);
        let h = &self.highway;
        let whole = at_start(&chart, self.now());
        let cfg = &st.config;
        let shape = |key, first: f32, (lo, hi)| (cfg.f64(key, first as f64) as f32).clamp(lo, hi);
        let width = shape(crate::duet::TAB_WIDTH_KEY, self.tab.width_k, super::WIDTH_K);
        let height = shape(crate::duet::TAB_HEIGHT_KEY, self.tab.height_k, super::HEIGHT_K);
        // (set once, not each frame as the sizes are: Player 1's I never turns Player 2's strings over as they play)
        let invert = cfg.bool(crate::duet::HW_INVERT_KEY, h.invert);
        let mut highway = Highway::new(invert, h.speed, h.camera, h.backdrop);
        highway_sizes(&mut highway, cfg, h);
        SecondPlayer {
            part,
            label: self.part_label(&info.key),
            tuning,
            rig: Rig::new(st, &chart.arr),
            chart,
            hw_on: st.config.bool(crate::duet::VIEW_KEY, true),
            lyrics: st.config.bool(crate::duet::LYRICS_KEY, true),
            tab: TabView::shaped(width, height, self.tab.compact).with_even(self.tab.even),
            highway,
            chrome: Default::default(),
            streak_fx: Default::default(),
            shapes: Default::default(),
            shapes_pill: String::new(),
            scorer,
            states: Vec::new(),
            error: None,
            whole,
            recorded: false,
            heard: Default::default(),
        }
    }

    /// Screenshots and tests: Player 2 in the open song, on its next part, as the picker's Play together starts them.
    #[cfg(any(test, feature = "shots"))]
    pub(super) fn join_second(&mut self, st: &mut AppState) {
        st.config.set(crate::duet::ON_KEY, true);
        let parts = &self.entry.arrangements;
        let first = parts.iter().position(|a| a.key == self.part_key).unwrap_or(0);
        let other = parts
            .iter()
            .position(|a| !a.bonus && a.key != self.part_key)
            .unwrap_or(first);
        self.second = self.second_part(st, other).ok();
    }

    /// Player 2 stops (their cable failed, or they've had enough): Player 1 plays on. A new start brings them back, so
    /// that a result is always of a whole song.
    fn second_leaves(&mut self) {
        self.second = None;
        self.say_for(
            "Player 2 has left",
            "  \u{b7}  back in with a new start, in Pick a part",
            4.0,
        );
    }

    /// Screenshots: both parts in one window, Player 2's Audio panel open.
    #[cfg(feature = "shots")]
    pub(super) fn stage_duet_audio(&mut self, st: &mut AppState) {
        self.transport.pause();
        st.config.set(crate::duet::LAYOUT_KEY, "stacked");
        self.join_second(st);
        if let Some(second) = &mut self.second {
            second.rig.stage();
        }
    }

    /// Screenshots: both parts in one window, a size card open: Player 2's stacked, Player 1's side by side.
    #[cfg(feature = "shots")]
    pub(super) fn stage_duet_split(&mut self, st: &mut AppState, what: &str) {
        self.transport.pause();
        let stacked = what == "duet_stacked";
        let layout = if stacked { "stacked" } else { "side" };
        st.config.set(crate::duet::LAYOUT_KEY, layout);
        self.hw_on = true;
        self.second = None;
        self.join_second(st);
        self.size_pop = !stacked;
        if let Some(second) = &mut self.second {
            second.chrome.size_open = stacked;
        }
        self.stage_sung();
    }

    /// Screenshots: the song stopped in its first line of words.
    #[cfg(feature = "shots")]
    fn stage_sung(&mut self) {
        if let Some(at) = self.lyric_starts.first() {
            self.transport.seek(at + 0.4);
        }
    }

    /// Screenshots: Player 2's own window, drawn over the main one: its panels as pills ("duet_window"), open
    /// ("..._open"), on the tab ("..._tab"), with the Audio panel ("..._audio") or the size card ("..._size").
    #[cfg(feature = "shots")]
    pub(super) fn stage_duet_window(&mut self, st: &mut AppState, what: &str) {
        self.transport.pause();
        st.config.remove(crate::duet::LAYOUT_KEY);
        st.config.set(crate::duet::VIEW_KEY, !what.contains("_tab"));
        for id in ["score", "sound", "shapes", "part"] {
            super::dock::set_open(
                &mut st.config,
                super::dock::Page::Second,
                id,
                what.ends_with("_open"),
            );
        }
        self.second = None;
        self.join_second(st);
        if let Some(second) = &mut self.second {
            if what.ends_with("_audio") {
                second.rig.stage();
            }
            second.chrome.size_open = what.ends_with("_size");
            second.chrome.shot = true;
        }
        if what.contains("_lyrics") {
            self.stage_sung();
        }
    }

    /// Screenshots: true when Player 2's window was drawn over `area`.
    #[cfg(feature = "shots")]
    pub(super) fn shot_window(&mut self, ui: &mut Ui, st: &mut AppState, area: Rect, now: f64) -> bool {
        let parts = self.part_labels();
        let words = tiles::Words {
            lines: &self.lyrics,
            starts: &self.lyric_starts,
        };
        let Some(second) = self.second.as_mut().filter(|s| s.chrome.shot) else {
            return false;
        };
        let on = window::Shared {
            parts: &parts,
            now,
            playing: false,
            status: "Paused",
            nota: self.nota,
            loop_ab: None,
            words,
        };
        second.surface(ui, st, area, &on);
        true
    }

    pub(super) fn refresh_rhythm(&mut self) {
        self.chart.build_rhythm(&self.nota);
        if let Some(second) = &mut self.second {
            second.chart.build_rhythm(&self.nota);
        }
    }

    pub(super) fn toggle_second_view(&mut self, st: &mut AppState) {
        if let Some(second) = &mut self.second {
            second.toggle_view(st);
        }
    }

    /// Shift+Y in the main window: the words on Player 2's side.
    pub(super) fn toggle_second_lyrics(&mut self, st: &mut AppState) {
        let none = self.lyrics.is_empty();
        let Some(second) = &mut self.second else { return };
        if !none {
            second.toggle_lyrics(st);
        }
        let state = super::lyrics_state(none, second.lyrics);
        self.say(format!("Player 2's lyrics: {state}"), "Shift Y");
    }

    pub(super) fn split_wheel(&mut self, layout: Layout, pos: egui::Pos2, notches: f32) {
        let Some(second) = &mut self.second else { return };
        if second.rig.panel {
            return;
        }
        let [one, two] = split_stages(self.well, layout);
        if !self.hw_on && one.contains(pos) {
            self.tab.wheel(notches);
        } else if !second.hw_on && two.contains(pos) {
            second.tab.wheel(notches);
        }
    }

    pub(crate) fn second_level(&self) -> Option<f32> {
        self.second.as_ref()?.rig.capture.as_ref().map(|c| c.level())
    }

    /// The amp room over this song: what it plays for Player 2 (None: it isn't theirs), and their input for it.
    pub(crate) fn second_room(
        &mut self,
        st: &AppState,
        tone: Option<qrs_audio::tone::ToneSpec>,
    ) -> Option<crate::duet::Heard> {
        self.second.as_mut()?.rig.set_room(tone);
        self.update_second(st);
        self.second.as_ref()?.rig.heard()
    }

    pub(crate) fn has_second(&self) -> bool {
        self.second.is_some()
    }

    pub(super) fn update_second(&mut self, st: &AppState) {
        if !crate::duet::enabled(&st.config) {
            self.second = None;
        }
        if self.second.as_ref().is_some_and(|s| s.rig.leaves) {
            self.second_leaves();
        }
        if self.second.is_none() {
            return;
        }
        let now = self.now();
        let playing = self.transport.playing();
        let engine = self.engine().cloned();
        let at = self.transport.position(); // (P1's tones follow the same clock)
        let second = self.second.as_mut().unwrap();
        second.rig.follow(at);
        second.scorer.transpose(self.mixer.pitch);
        let Some(engine) = engine else { return };
        if second.rig.update(st, &engine, second.chart.arr.is_bass) {
            // Old pluck indices refer to another ring. Don't count notes before joining.
            second.scorer.reset_from(now);
            second.refresh_states();
        }
        let Some(capture) = &mut second.rig.capture else {
            return;
        };
        if !playing {
            capture.onsets().for_each(drop);
            return;
        }
        let (offset, input_offset) = (self.offset, self.input_offset);
        let at = |t: f64| crate::timing_cal::chart_pluck(t, offset, input_offset);
        let onsets: Vec<_> = capture.onsets().collect();
        let found = onsets.iter().map(|o| (o.index, o.song_time.map_or(now, at)));
        second.heard.listen(capture.capture(), found);
        second.scorer.feed(onsets.iter().filter_map(|o| {
            o.song_time.map(|time| Pluck {
                index: o.index,
                song_time: at(time),
            })
        }));
        let live = Live {
            source: capture.capture(),
            level: capture.level(),
            latency: capture.latency - self.input_offset,
        };
        second
            .scorer
            .update(now, Some(&live), qrs_audio::clock::now_ns() as f64 / 1e9);
        second.refresh_states();
    }

    pub(crate) fn second_window(&mut self, ctx: &egui::Context, st: &mut AppState, now: f64, input: bool) {
        if self.second.is_none() {
            return;
        }
        let parts = self.part_labels();
        let status = if let Some(until) = self.countdown_until {
            match until
                .saturating_duration_since(std::time::Instant::now())
                .as_secs()
            {
                0 => "1",
                1 => "2",
                _ => "3",
            }
        } else if self.transport.finished() {
            "Finished"
        } else if self.transport.playing() {
            ""
        } else if self.waiting.is_some() {
            "Waiting for P1"
        } else {
            "Paused"
        };
        let second = self.second.as_mut().unwrap();
        second.hw_on = st.config.bool(crate::duet::VIEW_KEY, true);
        second.lyrics = st.config.bool(crate::duet::LYRICS_KEY, true);
        let h = &mut second.highway;
        h.numerals = second.chart.key.filter(|_| self.chord_numerals);
        h.backdrop = self.highway.backdrop;
        h.tune = self.highway.tune;
        h.stage = self.highway.stage;
        h.colours = self.highway.colours;
        h.gem = self.highway.gem;
        highway_sizes(h, &st.config, &self.highway);

        #[cfg(feature = "shots")]
        if second.chrome.shot {
            return;
        }
        if Layout::load(&st.config) != Layout::Windows {
            second.chrome.place = Default::default(); // (found again when it opens)
            return;
        }
        let id = scale::window_id();
        scale::OwnScale::install(ctx);
        let builder = ViewportBuilder::default()
            .with_title(format!(
                "quickRS  ·  Player 2  ·  {}  —  {}",
                second.label, self.entry.title
            ))
            .with_min_inner_size([640.0, 360.0])
            .with_resizable(true);
        let builder = second.chrome.place.open(ctx, st, builder);
        #[cfg(feature = "shots")]
        let builder = if crate::drive::on() && std::env::var("QUICKRS_DRIVE_SHOW").is_err() {
            builder
                .with_position([-30000.0, -30000.0])
                .with_active(false)
                .with_taskbar(false)
        } else {
            builder
        };
        let mut close = false;
        let mut change_layout = false;
        let mut play = false;
        let mut toggle_view = false;
        let mut toggle_lyrics = false;
        let mut size = None;
        let mut part = second.part;
        ctx.show_viewport_immediate(id, builder, |ui, _| {
            let ctx = ui.ctx().clone();
            let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            close = ctx.input(|i| i.viewport().close_requested());
            second.chrome.place.track(&ctx, st);
            let mut toggle_full = false;
            ctx.input(|i| {
                for event in &i.events {
                    if input
                        && !second.hw_on
                        && !second.rig.panel
                        && let Event::MouseWheel { unit, delta, .. } = event
                        && i.pointer.hover_pos().is_some_and(|p| !second.chrome.covers(p))
                    {
                        second.tab.wheel(crate::library::wheel_notches(*unit, delta.y));
                    }
                    let Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } = event
                    else {
                        continue;
                    };
                    match key {
                        Key::F6 if input => change_layout = true,
                        Key::F11 => toggle_full = true,
                        Key::G => second.rig.toggle_panel(),
                        Key::M => second.rig.mute(st),
                        Key::Escape if second.chrome.size_open => second.chrome.size_open = false,
                        Key::Escape if second.rig.panel => second.rig.toggle_panel(),
                        Key::Escape if full => toggle_full = true,
                        Key::Space => play = true,
                        Key::V if input && !modifiers.command => toggle_view = true,
                        Key::Y if input && !modifiers.command => toggle_lyrics = !self.lyrics.is_empty(),
                        _ if !second.hw_on && tab_size_key(*key, *modifiers).is_some() => {
                            size = tab_size_key(*key, *modifiers);
                        }
                        Key::I if second.hw_on => size = Some("hw_invert"),
                        Key::A => {
                            part = (part + if modifiers.shift { parts.len() - 1 } else { 1 }) % parts.len()
                        }
                        _ => {
                            if let Some(n) = crate::library::digit(*key)
                                && (1..=parts.len()).contains(&n)
                            {
                                part = n - 1;
                            }
                        }
                    }
                }
            });
            if toggle_view {
                second.toggle_view(st);
            }
            if toggle_lyrics {
                second.toggle_lyrics(st);
            }
            if let Some(act) = size {
                second.resize(st, act);
            }
            let area = ctx.content_rect();
            if close || area.width() < 300.0 || area.height() < 150.0 {
                return;
            }
            units::with_scale(ctx.pixels_per_point() as f64, || {
                let on = window::Shared {
                    parts: &parts,
                    now,
                    playing: self.transport.playing(),
                    status,
                    nota: self.nota,
                    loop_ab: self.loop_a.zip(self.loop_b),
                    words: tiles::Words {
                        lines: &self.lyrics,
                        starts: &self.lyric_starts,
                    },
                };
                let asked = second.surface(ui, st, area, &on);
                part = asked.part.unwrap_or(part);
                toggle_full |= asked.full;
            });
            if toggle_full {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!full));
            }
        });
        if close {
            self.second_leaves();
            ctx.request_repaint();
            return;
        }
        self.change_second_part(st, part);
        if change_layout {
            self.act(st, "duet_layout");
        }
        if play && input && !self.review_open() {
            self.act(st, "play");
        }
    }

    fn change_second_part(&mut self, st: &AppState, part: usize) {
        let Some(second) = self.second.as_ref() else {
            return;
        };
        if part != second.part {
            let invert = second.highway.invert;
            let panel = second.rig.panel;
            let zoom = second.tab.zoom;
            match self.second_part(st, part) {
                Ok(mut new) => {
                    new.highway.invert = invert;
                    new.rig.panel = panel;
                    new.tab.zoom = zoom;
                    new.chrome = std::mem::take(&mut self.second.as_mut().unwrap().chrome);
                    self.second = Some(new);
                }
                Err(e) => {
                    self.second.as_mut().unwrap().error =
                        Some((format!("Couldn't load part: {e}"), std::time::Instant::now()));
                }
            }
        }
    }

    pub(super) fn split_layout(&self, st: &AppState) -> Option<Layout> {
        self.second.as_ref()?;
        let layout = Layout::load(&st.config);
        (layout != Layout::Windows).then_some(layout)
    }

    /// Esc in a split view: Player 2's size card, then their Audio panel. False: neither was open.
    pub(super) fn dismiss_second_panel(&mut self) -> bool {
        if let Some(second) = &mut self.second
            && std::mem::take(&mut second.chrome.size_open)
        {
            return true;
        }
        if let Some(second) = &mut self.second
            && second.rig.panel
        {
            second.rig.toggle_panel();
            return true;
        }
        false
    }

    /// The two scenes share only the frame time. Each projection and its clipping rectangle
    /// are computed for the space actually available to that player.
    pub(super) fn draw_split(
        &mut self,
        ui: &mut Ui,
        st: &mut AppState,
        layout: Layout,
        well: Rect,
        now: f64,
    ) {
        let name = self.part_label(&self.part_key);
        let covered = self.overlay_up();
        let Some(second) = self.second.as_mut() else {
            return;
        };
        second.chrome.size_open &= !covered;
        let [one, two] = split_rects(well, layout);
        let height = header_height(one.width());
        second.tab.plate = None; // (its own window's toolbar)
        let words = tiles::Words {
            lines: &self.lyrics,
            starts: &self.lyric_starts,
        };
        let stages = split_stages(well, layout);
        second.draw_view(
            ui,
            stages[1],
            now,
            self.transport.playing(),
            self.nota,
            self.loop_a.zip(self.loop_b),
            words,
        );
        // (each highway's words under its own header, clear of its open size card)
        let room = |stage: Rect, sky: f32, open: bool, key: Rect, hw_on: bool| {
            let top = stage.min + vec2(16.0, 6.0);
            let room = Rect::from_min_max(top, pos2(stage.max.x - 16.0, (sky - 10.0).max(top.y)));
            tiles::keep_left_of(
                room,
                open.then(|| sizepop::card_rect(key, sizepop::card_rows(hw_on), well)),
            )
        };
        if self.hw_on && self.hw_lyrics {
            let r = room(stages[0], self.highway.sky, self.size_pop, self.size_key, true);
            words.over_highway(ui, self.highway.sky_ground(), stages[0], r, now);
        }
        let r = room(
            stages[1],
            second.highway.sky,
            second.chrome.size_open,
            second.chrome.size_key,
            second.hw_on,
        );
        second.words_over(ui, words, stages[1], r, now);
        let p = ui.painter();
        let th = t();
        let mut next = second.part;
        let width = one.width();
        let slim = width < SLIM;
        let wide = width >= 800.0;
        let mut audio = false;
        for (i, r) in [one, two].into_iter().enumerate() {
            let first = i == 0;
            let row = Rect::from_min_size(r.min, vec2(width, height));
            p.rect_filled(row, 0.0, th.base);
            let cy = row.top() + if slim { 18.0 } else { 21.0 };
            let x = row.left() + 8.0;
            let part_width = (width * 0.25).clamp(72.0, 180.0);
            let key = |x, w| Rect::from_min_size(pos2(x, cy - 14.0), vec2(w, 28.0));
            let press = |r, id, label: &str, hint: &str, active| {
                button(
                    ui,
                    r,
                    ("duet", i, id),
                    label,
                    hint,
                    ButtonStyle {
                        size: 13.0,
                        active,
                        ..Default::default()
                    },
                )
                .clicked()
            };
            let btn = |x, w, id, label: &str, hint: &str, active| press(key(x, w), id, label, hint, active);
            let label = if first { &name } else { &second.label };
            let part = format!("P{}  ·  {}", i + 1, label);
            if btn(x, part_width, 0, &part, "", false) {
                if first {
                    self.acts.push("part".into());
                } else {
                    next = (next + 1) % self.entry.arrangements.len();
                }
            }
            let w = if wide {
                108.0
            } else if slim {
                64.0
            } else {
                76.0
            };
            let last = row.right() - 8.0 - if first { 62.0 } else { w };
            let prev = last - w - 6.0;
            let view_x = x + part_width + 6.0;
            let space = prev - view_x - 6.0;
            let view = if space < 120.0 {
                Rect::from_min_size(pos2(x, row.bottom() - 28.0), vec2(120.0, 26.0))
            } else {
                key(view_x, space.min(146.0))
            };
            let hw_on = if first { self.hw_on } else { second.hw_on };
            if view_switch(ui, view, first, hw_on) {
                self.acts.push(if first { "view" } else { "second_view" }.into());
            }
            if first {
                if btn(prev, w, 1, "Layout", if wide { "F6" } else { "" }, false) {
                    self.acts.push("duet_layout".into());
                }
                let mut out = super::highway::HwOut::default();
                let full_key = key(last, 28.0);
                let tip_at = |r: Rect| pos2(r.right(), row.bottom() + 6.0);
                out.full_view_key(ui, full_key, self.tab_full, tip_at(full_key));
                let screen_key = key(last + 34.0, 28.0);
                out.full_screen_key(ui, screen_key, "hw-tool", tip_at(screen_key));
                if out.tip.is_some() {
                    self.tip = out.tip;
                }
                self.acts.extend(out.acts.into_iter().map(String::from));
            } else {
                if !second.hw_on && btn(prev, w, 1, "Follow", "", second.tab.follow) {
                    second.tab.follow = true;
                    second.tab.jump = true;
                }
                audio = btn(last, w, 2, "Audio", "", second.rig.panel);
            }
            // the size key: left of the keys (Player 2's highway has no Follow there), or in a slim half under them
            let small = |right: f32, w: f32| {
                if slim {
                    Rect::from_min_max(
                        pos2(right - w, row.bottom() - 25.0),
                        pos2(right, row.bottom() - 3.0),
                    )
                } else {
                    key(right - w, w)
                }
            };
            let edge = if slim {
                row.right() - 8.0
            } else if !first && hw_on {
                last - 6.0
            } else {
                prev - 6.0
            };
            let size = small(edge, sizepop::key_w(ui.ctx(), None));
            let open = if first {
                self.size_pop
            } else {
                second.chrome.size_open
            };
            let resp = sizepop::size_key(ui, p, size, if first { "split-1" } else { "split-2" }, None, open);
            if resp.hovered() && !open {
                let words = if hw_on { sizepop::HW_KEY } else { sizepop::TAB_KEY };
                let at = pos2(size.right(), row.bottom() + 6.0);
                self.tip = Some((Tip::new(words), at, Align2::RIGHT_TOP));
            }
            if first {
                self.size_key = size;
                if resp.clicked() {
                    self.acts.push("size_pop".into());
                }
            } else {
                second.chrome.size_key = size;
                second.chrome.size_open ^= resp.clicked();
            }
            let mut keys_left = size.left();
            // the lyrics, in a song that has them (a very narrow half leaves the key out; Y and Shift+Y work there too)
            let r = small(keys_left - 6.0, 78.0);
            let before = if slim && space >= 120.0 { x } else { view.right() };
            if !words.lines.is_empty() && r.left() > before + 90.0 {
                let on = match (first, self.hw_on) {
                    (false, _) => second.lyrics,
                    (true, true) => self.hw_lyrics,
                    (true, false) => self.tab_lyrics,
                };
                if press(r, 4, highway::LYRICS_KEY, "", on) {
                    let act = match (first, self.hw_on) {
                        (false, _) => "second_lyrics",
                        (true, true) => super::HW_LYRICS,
                        (true, false) => super::TAB_LYRICS,
                    };
                    self.acts.push(act.into());
                }
                keys_left = r.left();
            }
            let (left, right, y) = if slim {
                let left = if space < 120.0 { view.right() + 6.0 } else { x };
                (left, keys_left - 8.0, row.bottom() - 13.0)
            } else {
                (view.right() + 8.0, keys_left - 8.0, cy)
            };
            let scorer = if first { &self.scorer } else { &second.scorer };
            let detail = if !first
                && let Some((error, at)) = &second.error
                && at.elapsed().as_secs() < 4
            {
                error.clone()
            } else if !first && second.rig.capture.is_none() {
                format!("{}  ·  {}", second.tuning, second.rig.message())
            } else {
                let score = format!("{} pts  ·  {:.0}%", scorer.score(), scorer.accuracy() * 100.0);
                if right - left > 240.0 {
                    let tuning = if first {
                        self.chart.arr.tuning_name()
                    } else {
                        second.tuning.clone()
                    };
                    format!("{score}  ·  {tuning}  ·  {} streak", scorer.streak)
                } else {
                    score
                }
            };
            txt(
                p,
                &detail,
                pos2((left + right) / 2.0, y),
                13.0,
                th.text_2,
                700,
                Align2::CENTER_CENTER,
                Some((right - left).max(0.0)),
            );
        }
        if audio {
            second.rig.toggle_panel();
        }
        if second.rig.panel {
            let area = ui.ctx().content_rect();
            let centre = pos2(well.center().x.max(area.left() + 300.0), well.center().y);
            let panel = Rect::from_center_size(centre, vec2(580.0, 324.0));
            let top = Rect::from_min_size(panel.min, vec2(580.0, 76.0));
            qrs_ui::paint::card(p, top, 15.0, true);
            txt(
                p,
                "PLAYER 2",
                pos2(top.left() + 20.0, top.center().y),
                15.0,
                th.accent_ink,
                800,
                Align2::LEFT_CENTER,
                None,
            );
            let (volume, toggle) = Self::mix_dial(
                ui,
                st,
                pos2(top.right() - 20.0, top.center().y),
                true,
                Some(("GUITAR", second.rig.muted())),
            );
            Self::mix_dial(ui, st, pos2(volume.left() - 18.0, top.center().y), true, None);
            if toggle {
                second.rig.mute(st);
            }
            second.rig.draw(ui, panel.translate(vec2(0.0, 36.0)), st);
        }
        if let Some(second) = &mut self.second {
            second.size_card(ui, st, well, false);
        }
        self.change_second_part(st, next);
    }
}

/// Player 2's note speed, note size and camera: their own where they've set one, else Player 1's.
fn highway_sizes(h: &mut Highway, cfg: &qrs_library::Config, first: &Highway) {
    use crate::duet::{HW_CAMERA_KEY, HW_SIZE_KEY, HW_SPEED_KEY};
    let step = |key, first: usize, n: usize| (cfg.f64(key, first as f64).max(0.0) as usize).min(n - 1);
    h.speed = step(HW_SPEED_KEY, first.speed, highway::SPEEDS.len());
    h.camera = step(HW_CAMERA_KEY, first.camera, highway::CAMERAS.len());
    h.size = if cfg.get(HW_SIZE_KEY).is_some() {
        highway::size_from_key(cfg, HW_SIZE_KEY)
    } else {
        first.size
    };
}

/// The tab's size keys in Player 2's own window, as Player 1's: the arrows zoom, with Alt they shape the bars.
fn tab_size_key(key: Key, m: egui::Modifiers) -> Option<&'static str> {
    Some(match (key, m.alt) {
        (Key::ArrowUp, false) if m.is_none() => "zoom_in",
        (Key::ArrowDown, false) if m.is_none() => "zoom_out",
        (Key::ArrowRight, true) => "tab_wider",
        (Key::ArrowLeft, true) => "tab_narrower",
        (Key::ArrowUp, true) => "tab_taller",
        (Key::ArrowDown, true) => "tab_shorter",
        (Key::Num0, true) => "tab_shape_reset",
        _ => return None,
    })
}

/// Before the part's first note: a run from here is a whole one.
fn at_start(chart: &Chart, now: f64) -> bool {
    now <= 0.0 || now < chart.first_note - 0.5
}

fn split_rects(well: Rect, layout: Layout) -> [Rect; 2] {
    let mut first = well;
    let mut second = well;
    let mid = well.center();
    if layout == Layout::Stacked {
        first.max.y = mid.y - 2.0;
        second.min.y = mid.y + 2.0;
    } else {
        first.max.x = mid.x - 2.0;
        second.min.x = mid.x + 2.0;
    }
    [first, second]
}

/// A split view's half narrower than this has its header in two rows.
const SLIM: f32 = 760.0;

fn header_height(width: f32) -> f32 {
    if width < 380.0 {
        64.0
    } else if width < SLIM {
        58.0
    } else {
        42.0
    }
}

pub(super) fn split_stages(well: Rect, layout: Layout) -> [Rect; 2] {
    split_rects(well, layout).map(|mut r| {
        r.min.y += header_height(r.width());
        r
    })
}

/// The active segment is a no-op, so clicking Tab twice cannot switch back to Highway.
fn view_switch(ui: &Ui, rect: Rect, first: bool, highway: bool) -> bool {
    let selected = usize::from(highway);
    let options = Segmented {
        size: 12.0,
        pad: 3.0,
        gap: 2.0,
        r: 14.0,
        inner_r: 11.0,
        widths: Some(vec![(rect.width() - 8.0) * 0.36, (rect.width() - 8.0) * 0.64]),
        ..Segmented::new(&["Tab", "Highway"], Some(selected))
    };
    segmented(ui, rect, ("duet-view", first), &options)
        .1
        .is_some_and(|choice| choice != selected)
}

impl SecondPlayer {
    fn toggle_view(&mut self, st: &mut AppState) {
        self.hw_on = !self.hw_on;
        self.tab.cancel_drags();
        self.tab.follow = true;
        self.tab.jump = true;
        st.config.set(crate::duet::VIEW_KEY, self.hw_on);
        st.save_config();
        st.ctx.request_repaint();
    }

    fn toggle_lyrics(&mut self, st: &mut AppState) {
        self.lyrics = !self.lyrics;
        st.config.set(crate::duet::LYRICS_KEY, self.lyrics);
        st.save_config();
        st.ctx.request_repaint();
    }

    /// The song's words over their highway, in the room left there (the tab has them under its notes).
    fn words_over(&self, ui: &Ui, words: tiles::Words, stage: Rect, room: Rect, now: f64) {
        if self.hw_on && self.lyrics && !words.lines.is_empty() {
            words.over_highway(ui, self.highway.sky_ground(), stage, room, now);
        }
    }

    fn draw_view(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        now: f64,
        playing: bool,
        nota: Nota,
        loop_ab: Option<(f64, f64)>,
        words: tiles::Words,
    ) {
        if self.hw_on {
            self.highway.draw_stage(ui, &self.chart, &self.states, now, area);
            return;
        }
        let ctx = TabCtx {
            chart: &self.chart,
            states: &self.states,
            now,
            loop_ab,
            playing,
            notation: nota.show,
            snap: nota.snap,
            beams: nota.beams,
            numerals: self.highway.numerals,
            score: Score::Tab,
            synth_t: None,
            synth_state: qrs_audio::synth::SynthState::Idle,
            sel_loop: false,
            sel_slow: 1.0,
            sel_track: false,
            track_ok: false,
            ear: None,
            held: None,
            print: None,
            lyrics: if self.lyrics { words.lines } else { &[] },
            ghost: None,
            levels: &[],
        };
        self.tab.duet_ui(ui, &ctx, area, true);
        if !self.rig.panel
            && let Some((tip, pos, anchor)) = &self.tab.tip
        {
            super::draw_tip(ui.painter(), tip, *pos, *anchor, area);
        }
    }

    fn at_start(&self, now: f64) -> bool {
        at_start(&self.chart, now)
    }

    fn refresh_states(&mut self) {
        self.states.clear();
        self.states.extend(self.scorer.groups.iter().map(|g| g.state));
    }

    pub(super) fn seek(&mut self, now: f64) {
        self.tab.follow = true;
        self.tab.jump = true;
        self.scorer.reset_from(now);
        self.heard.rewound(now);
        if self.at_start(now) {
            self.scorer.best_streak = 0;
            self.whole = true;
            self.heard.new_run();
        }
        if let Some(c) = &mut self.rig.capture {
            c.onsets().for_each(drop);
        }
        self.refresh_states();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duet::{Inputs, Selection};
    use crate::player::scenarios::H;

    pub(super) fn wait_for_input(h: &mut H) {
        let start = std::time::Instant::now();
        while h.p.second.as_ref().unwrap().rig.capture.is_none() {
            h.p.update(&mut h.st);
            assert!(start.elapsed().as_secs() < 3);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn independent_views_follow_each_part_in_both_splits_and_separate_windows() {
        let mut h = H::with(|cfg| cfg.set("view_highway", true));
        let ctx = h.st.ctx.clone();
        qrs_ui::text::install(&ctx);
        Layout::Stacked.save(&mut h.st);
        h.p.join_second(&mut h.st);
        h.settle();
        let area = Rect::from_min_size(egui::Pos2::ZERO, vec2(1400.0, 820.0));
        let frame = |h: &mut H, events| {
            let input = egui::RawInput {
                screen_rect: Some(area),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| h.p.ui(ui, &mut h.st, area))
                .textures_delta
                .clear();
        };
        let click = |h: &mut H, first: bool, highway: bool| {
            frame(h, vec![]);
            let id = egui::Id::new((egui::Id::new(("duet-view", first)), usize::from(highway)));
            let pos = ctx.read_response(id).unwrap().rect.center();
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            for ev in [Event::PointerMoved(pos), button(true), button(false)] {
                frame(h, vec![ev]);
            }
            frame(h, vec![]);
        };
        let views = |h: &H| (h.p.hw_on, h.p.second.as_ref().unwrap().hw_on);
        let id = h.p.second.as_ref().unwrap().chart.id;
        let now = h.p.now();
        for layout in [Layout::Stacked, Layout::SideBySide] {
            layout.save(&mut h.st);
            frame(&mut h, vec![]);
            assert_eq!(views(&h), (true, true));
            click(&mut h, false, false);
            assert_eq!(views(&h), (true, false));
            click(&mut h, true, false);
            assert_eq!(views(&h), (false, false));
            let [one, two] = split_stages(h.p.well, layout);
            let second = h.p.second.as_ref().unwrap();
            assert!(h.p.tab.cur_rows.0.is_positive() && one.contains_rect(h.p.tab.cur_rows.0));
            assert!(second.tab.cur_rows.0.is_positive() && two.contains_rect(second.tab.cur_rows.0));
            let wheel = |pos| {
                vec![
                    Event::PointerMoved(pos),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        phase: egui::TouchPhase::Move,
                        delta: vec2(0.0, -2.0),
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            };
            frame(&mut h, wheel(two.center()));
            assert!(h.p.tab.follow && !h.p.second.as_ref().unwrap().tab.follow);
            h.p.seek(now);
            frame(&mut h, wheel(one.center()));
            assert!(!h.p.tab.follow && h.p.second.as_ref().unwrap().tab.follow);
            h.key_with(Key::V, egui::Modifiers::SHIFT);
            assert_eq!(views(&h), (false, true));
            h.key(Key::F);
            frame(&mut h, vec![]);
            assert_eq!(views(&h), (false, true));
            h.key(Key::V);
            assert_eq!(views(&h), (true, true));
            h.key(Key::F);
            assert_eq!(h.p.second.as_ref().unwrap().chart.id, id);
            assert!(h.playing());
            assert_eq!(h.p.now(), now);
        }
        // V in P2's own viewport must not reach P1.
        let child = egui::Context::default();
        qrs_ui::text::install(&child);
        ctx.set_embed_viewports(false);
        egui::Context::set_immediate_viewport_renderer(move |_, viewport| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 360.0))),
                events: vec![Event::Key {
                    key: Key::V,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            };
            child
                .run_ui(input, viewport.viewport_ui_cb)
                .textures_delta
                .clear();
        });
        h.key(Key::F6);
        frame(&mut h, vec![]);
        assert_eq!(views(&h), (true, false));
        h.key(Key::F6);
        frame(&mut h, vec![]);
        assert_eq!(views(&h), (true, false));
        h.p.join_second(&mut h.st);
        h.p.join_second(&mut h.st);
        assert_eq!(views(&h), (true, false));
    }

    #[test]
    fn full_screen_click_keeps_both_highways_visible() {
        let mut h = H::new();
        let ctx = h.st.ctx.clone();
        qrs_ui::text::install(&ctx);
        h.p.hw_on = true;
        h.p.join_second(&mut h.st);
        h.settle();
        let area = Rect::from_min_size(egui::Pos2::ZERO, vec2(1458.0, 820.0));
        let frame = |h: &mut H, events| {
            let input = egui::RawInput {
                screen_rect: Some(area),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| h.p.ui(ui, &mut h.st, area));
            out.textures_delta.clear();
            out
        };
        let click = |h: &mut H, id| {
            // The previous pass still has the old button position after a resize.
            let _ = frame(h, vec![]);
            let pos = ctx.read_response(id).expect("visible button").rect.center();
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            for event in [Event::PointerMoved(pos), button(true), button(false)] {
                let _ = frame(h, vec![event]);
            }
            frame(h, vec![])
        };
        // A separate surface for P2, so that its toolbar cannot intercept P1's clicks.
        let child = egui::Context::default();
        qrs_ui::text::install(&child);
        ctx.set_embed_viewports(false);
        egui::Context::set_immediate_viewport_renderer(move |_, viewport| {
            let input = egui::RawInput {
                screen_rect: Some(area),
                ..Default::default()
            };
            child
                .run_ui(input, viewport.viewport_ui_cb)
                .textures_delta
                .clear();
        });
        let full_key = egui::Id::new(("hw-tool", "tab_full"));
        let _ = frame(&mut h, vec![]);
        let p2 = h.p.second.as_ref().unwrap().chart.id;
        let _ = click(&mut h, full_key);
        assert!(h.p.tab_full);
        assert_eq!(h.p.second.as_ref().unwrap().chart.id, p2);
        let _ = click(&mut h, egui::Id::new(("hw-tool", "duet_layout")));
        assert!(h.p.tab_full);
        assert_eq!(h.p.split_layout(&h.st), Some(Layout::Stacked));
        assert_eq!(h.p.second.as_ref().unwrap().chart.id, p2);
        h.key(Key::Escape);
        assert!(!h.p.tab_full);
        for layout in [Layout::Stacked, Layout::SideBySide] {
            layout.save(&mut h.st);
            let _ = frame(&mut h, vec![]);
            for full in [true, false] {
                let out = click(&mut h, full_key);
                assert_eq!(h.p.tab_full, full);
                assert_eq!(h.p.well == area, full);
                assert_eq!(h.p.split_layout(&h.st), Some(layout));
                for half in split_rects(h.p.well, layout) {
                    let count = out
                        .shapes
                        .iter()
                        .filter(|s| half.contains_rect(s.clip_rect) && s.clip_rect.area() > 0.7 * half.area())
                        .count();
                    assert!(
                        count > 10,
                        "{layout:?} full={full}: missing highway in {half:?} ({count} shapes)"
                    );
                }
            }
        }
        // Player 2 leaves in full screen: Player 1's own takes the whole window.
        h.key(Key::F);
        assert!(h.p.tab_full);
        h.p.second_leaves();
        let _ = frame(&mut h, vec![]);
        assert!(h.p.tab_full && h.p.split_layout(&h.st).is_none());
    }

    #[test]
    fn full_view_and_full_screen_are_two_keys_in_every_view() {
        for (hw_on, duet) in [(false, false), (true, false), (true, true)] {
            let mut h = H::new();
            let ctx = h.st.ctx.clone();
            qrs_ui::text::install(&ctx);
            h.p.hw_on = hw_on;
            if duet {
                Layout::SideBySide.save(&mut h.st);
                h.p.join_second(&mut h.st);
            }
            h.settle();
            let area = Rect::from_min_size(egui::Pos2::ZERO, vec2(980.0, 574.0));
            let bar = if hw_on { "hw-tool" } else { "tab-tool" };
            // what a click asked of the window
            let click = |h: &mut H, id: &'static str| {
                let mut asked = Vec::new();
                let mut frame = |h: &mut H, events| {
                    let input = egui::RawInput {
                        screen_rect: Some(area),
                        events,
                        ..Default::default()
                    };
                    let mut out = ctx.run_ui(input, |ui| h.p.ui(ui, &mut h.st, area));
                    out.textures_delta.clear();
                    for v in out.viewport_output.values() {
                        asked.extend(
                            v.commands
                                .iter()
                                .filter(|c| matches!(c, ViewportCommand::Fullscreen(_)))
                                .cloned(),
                        );
                    }
                };
                frame(h, vec![]);
                frame(h, vec![]);
                let r = ctx.read_response(egui::Id::new((bar, id))).expect("a key").rect;
                assert!(area.contains_rect(r), "{r:?}");
                for events in drag(r.center(), r.center()) {
                    frame(h, events);
                }
                frame(h, vec![]);
                asked
            };
            assert_eq!(click(&mut h, "window_full"), [ViewportCommand::Fullscreen(true)]);
            assert!(!h.p.tab_full);
            assert!(click(&mut h, "tab_full").is_empty());
            assert!(h.p.tab_full);
        }
    }

    #[test]
    fn duet_layout_switch_preserves_both_charts_and_the_transport() {
        let mut h = H::new();
        let ctx = h.st.ctx.clone();
        qrs_ui::text::install(&ctx);
        h.p.join_second(&mut h.st);
        wait_for_input(&mut h);
        h.settle(); // compare frames after the count-in, when playback is underway
        assert!(h.playing());
        let ids = (h.p.chart.id, h.p.second.as_ref().unwrap().chart.id);
        let transport = (h.p.now(), h.p.transport.playing());
        h.p.second.as_mut().unwrap().scorer.groups[2].state = Some(Judgement::Miss);
        for layout in [Layout::Stacked, Layout::SideBySide] {
            h.key(Key::F6);
            assert_eq!(h.p.split_layout(&h.st), Some(layout));
            let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 720.0));
            let [one, two] = split_rects(area, layout);
            assert!(!one.intersects(two));
            assert_eq!(one.size(), two.size());
            assert_eq!(one.bottom() < two.top(), layout == Layout::Stacked);
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(area),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| h.p.ui(ui, &mut h.st, area))
                    .textures_delta
                    .clear();
                h.key(Key::F);
            }
            let second = h.p.second.as_ref().unwrap();
            assert_eq!((h.p.chart.id, second.chart.id), ids);
            assert_eq!(second.scorer.groups[2].state, Some(Judgement::Miss));
            assert!(second.rig.capture.is_some());
            assert_eq!(transport, (h.p.now(), h.p.transport.playing()));
        }
        h.p.second.as_mut().unwrap().rig.toggle_panel();
        h.key(Key::Escape);
        assert!(!h.p.second.as_ref().unwrap().rig.panel);
        h.key(Key::F6);
        assert_eq!(Layout::load(&h.st.config), Layout::Windows);
        assert_eq!(h.p.split_layout(&h.st), None);
        assert_eq!(h.p.second.as_ref().unwrap().chart.id, ids.1);
        Layout::Stacked.save(&mut h.st);
        assert_eq!(h.p.split_layout(&h.st), Some(Layout::Stacked));
        h.p.second_leaves();
        assert_eq!(h.p.split_layout(&h.st), None);
    }

    #[test]
    fn duet_loader_starts_both_selected_parts_even_when_they_match() {
        let mut h = H::new();
        let mut entry = h.p.entry.clone();
        entry.path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../qrs-formats/tests/fixtures/feedpak/extended.feedpak"
        )
        .into();
        let mut bass = entry.arrangements[0].clone();
        bass.key = "bass".into();
        bass.name = "Bass".into();
        entry.arrangements.push(bass);
        for id in ["bass", "lead"] {
            let second = Some(id.into());
            let (keys, data) = (&h.st.keys, &h.st.userdata);
            let loading = crate::loading::Loading::start(0, &entry, "lead", keys, None, data, false, second);
            let start = std::time::Instant::now();
            let loaded = loop {
                if let Some(result) = loading.poll() {
                    break result.unwrap();
                }
                assert!(start.elapsed().as_secs() < 10);
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            if id == "lead" {
                h.st.config.set("view_highway", false);
                h.st.config.set(crate::duet::VIEW_KEY, false);
            }
            h.st.config.set(crate::duet::ON_KEY, true);
            let p = PlayerView::new(&mut h.st, loaded);
            let second = p.second.as_ref().unwrap();
            assert_eq!(p.hw_on, id == "bass");
            assert_eq!(second.hw_on, id == "bass");
            assert_eq!(p.part_key, "lead");
            assert_eq!(p.entry.arrangements[second.part].key, id);
            assert_eq!(second.chart.arr.is_bass, id == "bass");
            assert_ne!(p.chart.id, second.chart.id);
        }
    }

    /// Frames of Player 2's window at a size, one for each list of events (each a tenth of a second).
    fn window_frames(h: &mut H, size: egui::Vec2, frames: Vec<Vec<Event>>) -> window::Asked {
        let ctx = h.st.ctx.clone();
        let area = Rect::from_min_size(egui::Pos2::ZERO, size);
        let mut all = window::Asked::default();
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(area),
                predicted_dt: 0.1,
                events,
                ..Default::default()
            };
            let parts = ["Lead", "Rhythm", "Bass"].map(String::from);
            let second = h.p.second.as_mut().unwrap();
            ctx.run_ui(input, |ui| {
                let on = window::Shared {
                    parts: &parts,
                    now: 12.0,
                    playing: true,
                    status: "",
                    nota: h.p.nota,
                    loop_ab: None,
                    words: tiles::Words {
                        lines: &h.p.lyrics,
                        starts: &h.p.lyric_starts,
                    },
                };
                let asked = second.surface(ui, &mut h.st, area, &on);
                all.part = asked.part.or(all.part);
                all.full |= asked.full;
            })
            .textures_delta
            .clear();
        }
        all
    }

    /// A line of words every two seconds, being sung at 12 s (when `window_frames` draws).
    fn sing(h: &mut H) {
        let line = |i: usize| {
            let at = i as f64 * 2.0;
            let word = |k: usize, text: &str| qrs_formats::lyrics::Syllable {
                time: at + k as f64 * 0.4,
                end: at + k as f64 * 0.4 + 0.3,
                text: text.into(),
                pitch: None,
            };
            qrs_formats::lyrics::Line {
                syllables: vec![word(0, "Sing "), word(1, "it "), word(2, "back")],
            }
        };
        h.p.lyrics = (0..20).map(line).collect();
        h.p.lyric_starts = h.p.lyrics.iter().map(|l| l.start()).collect();
    }

    #[test]
    fn player_twos_lyrics_are_switched_on_their_own_side_only() {
        for size in WINDOWS {
            let mut h = H::new();
            qrs_ui::text::install(&h.st.ctx.clone());
            h.p.join_second(&mut h.st);
            let id = ("p2-tool", "lyrics");
            window_frames(&mut h, size, vec![vec![]; 3]);
            let key = h.st.ctx.read_response(egui::Id::new(id));
            assert!(
                h.p.lyrics.is_empty() == key.is_none(),
                "a key only for a song with words"
            );
            sing(&mut h);
            for hw_on in [true, false] {
                h.p.second.as_mut().unwrap().hw_on = hw_on;
                window_frames(&mut h, size, vec![vec![]; 3]);
                let key = h.st.ctx.read_response(egui::Id::new(id)).unwrap().rect;
                assert!(
                    Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(key),
                    "{size:?}"
                );
                let first = (h.p.hw_lyrics, h.p.tab_lyrics);
                for on in [false, true] {
                    window_frames(&mut h, size, drag(key.center(), key.center()));
                    assert_eq!(h.p.second.as_ref().unwrap().lyrics, on);
                    assert_eq!(h.st.config.bool(crate::duet::LYRICS_KEY, true), on);
                    assert_eq!((h.p.hw_lyrics, h.p.tab_lyrics), first);
                }
            }
        }
    }

    #[test]
    fn in_a_split_y_and_shift_y_are_each_players_own_lyrics() {
        let mut h = H::with(|cfg| cfg.set("view_highway", true));
        let ctx = h.st.ctx.clone();
        qrs_ui::text::install(&ctx);
        sing(&mut h);
        h.p.join_second(&mut h.st);
        h.settle();
        let area = Rect::from_min_size(egui::Pos2::ZERO, vec2(1400.0, 820.0));
        let words = |h: &H| (h.p.hw_lyrics, h.p.second.as_ref().unwrap().lyrics);
        for layout in [Layout::Stacked, Layout::SideBySide] {
            layout.save(&mut h.st);
            for (shift, want) in [
                (false, (false, true)),
                (true, (false, false)),
                (false, (true, false)),
                (true, (true, true)),
            ] {
                let m = if shift {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                };
                h.key_with(Key::Y, m);
                assert_eq!(words(&h), want, "{layout:?}");
                let input = egui::RawInput {
                    screen_rect: Some(area),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| h.p.ui(ui, &mut h.st, area))
                    .textures_delta
                    .clear();
            }
            for i in 0..2_usize {
                let key = ctx.read_response(egui::Id::new(("duet", i, 4)));
                assert!(key.is_some(), "{layout:?}: no key for player {}", i + 1);
            }
        }
    }

    fn drag(from: egui::Pos2, to: egui::Pos2) -> Vec<Vec<Event>> {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![
            vec![Event::PointerMoved(from)],
            vec![button(from, true)],
            vec![Event::PointerMoved(to)],
            vec![button(to, false)],
            vec![],
        ]
    }

    const WINDOWS: [egui::Vec2; 4] = [
        vec2(640.0, 360.0),
        vec2(1024.0, 620.0),
        vec2(1366.0, 768.0),
        vec2(1920.0, 1028.0),
    ];

    #[test]
    fn player_twos_window_is_all_highway_and_its_panels_open_clear_of_the_lanes() {
        use crate::player::dock::{Page, is_open};
        for size in WINDOWS {
            let mut h = H::new();
            qrs_ui::text::install(&h.st.ctx.clone());
            h.p.join_second(&mut h.st);
            let area = Rect::from_min_size(egui::Pos2::ZERO, size);
            for id in ["score", "sound", "shapes", "part"] {
                window_frames(&mut h, size, vec![vec![]; 8]);
                let second = h.p.second.as_ref().unwrap();
                let top = second.highway.lanes.iter().map(|r| r.max.y).fold(0.0, f32::max);
                assert!(top > area.bottom() - 2.0, "{size:?}: the highway ends at {top}");
                let (pill, open) = second.chrome.dock.card(id).unwrap();
                assert!(!open && !second.chrome.dock.faded(), "{size:?} {id}");
                window_frames(&mut h, size, drag(pill.center(), pill.center()));
                window_frames(&mut h, size, vec![vec![]; 8]);
                assert!(is_open(&h.st.config, Page::Second, id));
                let second = h.p.second.as_ref().unwrap();
                let dock = &second.chrome.dock;
                assert!(!dock.faded(), "{size:?} {id}");
                for (id, card, _) in &dock.cards {
                    assert!(area.contains_rect(*card), "{size:?} {id}: {card:?}");
                    // (the smallest window has no room beside the lanes: a panel opened there covers their far end,
                    // and the tall Shapes covers their very tip in the next one)
                    let reach = if size.y < 700.0 { 40.0 } else { 0.0 };
                    for lane in second.highway.lanes.iter().filter(|_| size.y > 400.0) {
                        let lane = lane.with_min_y(lane.min.y + reach);
                        assert!(!card.intersects(lane), "{size:?} {id}: {card:?} over {lane:?}");
                    }
                }
                assert!(dock.card(id).unwrap().1, "{size:?} {id}: no room to open");
                // (the next one from the pills again)
                for id in ["score", "sound", "shapes", "part"] {
                    crate::player::dock::set_open(&mut h.st.config, Page::Second, id, false);
                }
            }
        }
    }

    #[test]
    fn player_twos_window_sets_volume_pan_part_and_full_screen_with_the_mouse() {
        use crate::duet;
        use crate::player::dock::{Page, set_open};
        for size in WINDOWS {
            let mut h = H::new();
            qrs_ui::text::install(&h.st.ctx.clone());
            h.p.join_second(&mut h.st);
            set_open(&mut h.st.config, Page::Second, "sound", true);
            window_frames(&mut h, size, vec![vec![]; 8]);
            let dial = |h: &H, pan: bool| {
                let id = egui::Id::new(("mix-dial", true, pan));
                h.st.ctx.read_response(id).unwrap().rect.center()
            };
            let at = dial(&h, false);
            window_frames(&mut h, size, drag(at, at - vec2(0.0, 48.0)));
            let volume = duet::volume(&h.st.config);
            assert!(volume > 1.0, "{size:?}: {volume}");
            assert_eq!(duet::pan(&h.st.config, true), 0.0);
            let at = dial(&h, true);
            window_frames(&mut h, size, drag(at, at + vec2(0.0, 40.0)));
            assert!(duet::pan(&h.st.config, true) < -0.4, "{size:?}");
            assert_eq!(duet::volume(&h.st.config), volume);
            assert_eq!(duet::pan(&h.st.config, false), 0.0);
            assert!(h.st.config.get("guitar_volume").is_none());

            let full = h.st.ctx.read_response(egui::Id::new(("p2-tool", "window_full")));
            let at = full.unwrap().rect.center();
            assert!(window_frames(&mut h, size, drag(at, at)).full);

            set_open(&mut h.st.config, Page::Second, "sound", false);
            set_open(&mut h.st.config, Page::Second, "part", true);
            window_frames(&mut h, size, vec![vec![]; 8]);
            let bass = h.st.ctx.read_response(egui::Id::new(("p2_part", 2_usize)));
            let at = bass.unwrap().rect.center();
            assert_eq!(window_frames(&mut h, size, drag(at, at)).part, Some(2));
        }
    }

    #[test]
    fn player_twos_shapes_are_their_own_parts_and_their_own_choice() {
        use crate::duet::SHAPES_KEY;
        use crate::player::dock::{Page, is_open};
        use crate::player::shapes_tile::SOURCE;
        for size in WINDOWS {
            let mut h = H::new();
            qrs_ui::text::install(&h.st.ctx.clone());
            h.p.join_second(&mut h.st);
            // (a G chord in Player 2's part alone)
            let second = h.p.second.as_mut().unwrap();
            let mut arr = second.chart.arr.clone();
            arr.handshapes = vec![qrs_formats::model::HandShape {
                start: 11.0,
                end: 14.0,
                name: "G".into(),
                frets: vec![3, 2, 0, 0, 0, 3],
                fingers: vec![2, 1, -1, -1, -1, 3],
                arpeggio: false,
            }];
            second.chart = Chart::new(arr, 60.0, &h.p.nota);
            window_frames(&mut h, size, vec![vec![]; 8]);
            assert_eq!(h.p.second.as_ref().unwrap().shapes_pill, "G");
            let (pill, _) = h.p.second.as_ref().unwrap().chrome.dock.card("shapes").unwrap();
            window_frames(&mut h, size, drag(pill.center(), pill.center()));
            window_frames(&mut h, size, vec![vec![]; 8]);
            assert!(is_open(&h.st.config, Page::Second, "shapes"));
            assert!(!is_open(&h.st.config, Page::Highway, "shapes"));

            let ours = (egui::Id::new("p2-shapes-src"), 1_usize);
            let clicks = click_on(&h, ours);
            window_frames(&mut h, size, clicks);
            assert_eq!(h.st.config.str(SHAPES_KEY, ""), "quickrs", "{size:?}");
            assert!(h.st.config.get(SOURCE).is_none());
        }
    }

    #[test]
    fn player_ones_pan_is_in_the_footer_of_every_window_in_a_duet_only() {
        use crate::duet;
        for size in [vec2(980.0, 574.0), vec2(1280.0, 720.0), vec2(1920.0, 1028.0)] {
            let mut h = H::new();
            let ctx = h.st.ctx.clone();
            qrs_ui::text::install(&ctx);
            // (in points, as the main window scales itself to its size)
            let area = Rect::from_min_size(egui::Pos2::ZERO, size / crate::app::scale_for(size));
            let frames = |h: &mut H, all: Vec<Vec<Event>>| {
                for events in all {
                    let input = egui::RawInput {
                        screen_rect: Some(area),
                        predicted_dt: 0.1,
                        events,
                        ..Default::default()
                    };
                    ctx.run_ui(input, |ui| h.p.ui(ui, &mut h.st, area))
                        .textures_delta
                        .clear();
                }
            };
            let id = egui::Id::new(("mix-dial", false, true));
            frames(&mut h, vec![vec![]; 3]);
            assert!(ctx.read_response(id).is_none(), "{size:?}: alone");
            h.st.config.set(duet::LAYOUT_KEY, "stacked");
            h.p.join_second(&mut h.st);
            frames(&mut h, vec![vec![]; 3]);
            let dial = ctx.read_response(id).expect("Player 1's pan").rect;
            let bar = h.p.bar;
            assert!(area.contains_rect(dial), "{size:?}: {dial:?}");
            assert!(bar.right() < dial.left(), "{size:?}: {dial:?} {bar:?}");
            assert!(h.p.bar.width() > 100.0, "{size:?}: {}", h.p.bar.width());
            let at = dial.center();
            frames(&mut h, drag(at, at + vec2(0.0, 40.0)));
            assert!(duet::pan(&h.st.config, false) < -0.4, "{size:?}");
            assert_eq!(duet::pan(&h.st.config, true), 0.0);
        }
    }

    #[test]
    fn player_twos_tab_fills_the_window_and_the_volume_stays_beside_the_audio_panel() {
        use crate::player::dock::{Page, set_open};
        for size in WINDOWS {
            let mut h = H::new();
            qrs_ui::text::install(&h.st.ctx.clone());
            h.p.join_second(&mut h.st);
            h.p.second.as_mut().unwrap().hw_on = false;
            window_frames(&mut h, size, vec![vec![]; 8]);
            let second = h.p.second.as_ref().unwrap();
            let (cur, _) = second.tab.cur_rows;
            assert!(cur.is_positive());
            for card in second.chrome.dock.standing() {
                assert!(
                    !card.intersects(cur) || size.y < 400.0,
                    "{size:?}: {card:?} over the row {cur:?}"
                );
                assert!(second.chrome.covers(card.center()));
            }
            assert!(!second.chrome.covers(cur.center()));
            h.p.second.as_mut().unwrap().rig.toggle_panel();
            window_frames(&mut h, size, vec![vec![]; 8]);
            assert!(!h.p.second.as_ref().unwrap().chrome.dock.faded(), "{size:?}");
            if size.y > 1000.0 {
                set_open(&mut h.st.config, Page::Second, "sound", true);
                window_frames(&mut h, size, vec![vec![]; 8]);
                assert!(h.p.second.as_ref().unwrap().chrome.dock.card("sound").unwrap().1);
            }
        }
    }

    fn click_on(h: &H, id: impl std::hash::Hash + std::fmt::Debug) -> Vec<Vec<Event>> {
        let at = h.st.ctx.read_response(egui::Id::new(id)).expect("drawn");
        drag(at.rect.center(), at.rect.center())
    }

    #[test]
    fn player_twos_size_card_keeps_their_own_sizes_and_leaves_player_ones_alone() {
        use crate::duet;
        for size in WINDOWS {
            let mut h = H::new();
            qrs_ui::text::install(&h.st.ctx.clone());
            h.p.join_second(&mut h.st);
            let first = |h: &H| {
                let (w, t) = (&h.p.highway, &h.p.tab);
                (w.speed, w.size, w.camera, t.zoom, t.width_k, t.height_k)
            };
            let before = first(&h);
            for (hw_on, acts) in [
                (true, [("Note speed", 0_usize), ("Note size", 2), ("Camera", 0)]),
                (
                    false,
                    [("Zoom", 2_usize), ("Bar width", 2), ("String spacing", 2)],
                ),
            ] {
                h.p.second.as_mut().unwrap().hw_on = hw_on;
                window_frames(&mut h, size, vec![vec![]; 4]);
                let key = click_on(&h, ("size-key", "p2"));
                window_frames(&mut h, size, key);
                assert!(h.p.second.as_ref().unwrap().chrome.size_open, "{size:?}");
                window_frames(&mut h, size, vec![vec![]; 2]);
                for act in acts {
                    let step = click_on(&h, (egui::Id::new(("p2-size-pop", act.0)), act.1));
                    window_frames(&mut h, size, step);
                }
                let out = vec2(4.0, size.y - 4.0).to_pos2();
                window_frames(&mut h, size, drag(out, out));
                assert!(!h.p.second.as_ref().unwrap().chrome.size_open, "{size:?}");
            }
            let two = h.p.second.as_ref().unwrap();
            assert_eq!(
                (two.highway.speed, two.highway.size),
                (before.0 - 1, before.1 + 1)
            );
            assert_eq!(two.highway.camera, before.2 + 1);
            assert!(two.tab.zoom > 1.1 && two.tab.width_k > 1.05 && two.tab.height_k > 1.05);
            assert_eq!(first(&h), before);
            assert!(h.st.config.get("hw_size").is_none() && h.st.config.get("tab_width").is_none());

            // joining again: their own sizes; one never set follows Player 1's
            h.st.config.remove(duet::HW_SPEED_KEY);
            h.p.highway.step_speed(1);
            h.p.join_second(&mut h.st);
            let two = h.p.second.as_ref().unwrap();
            assert_eq!(
                (two.highway.speed, two.highway.size),
                (before.0 + 1, before.1 + 1)
            );
            assert!(two.tab.width_k > 1.05);
        }
    }

    #[test]
    fn player_two_turns_their_own_strings_over_and_it_is_kept() {
        use crate::duet;
        for size in WINDOWS {
            let mut h = H::new();
            qrs_ui::text::install(&h.st.ctx.clone());
            h.p.join_second(&mut h.st);
            h.p.second.as_mut().unwrap().hw_on = true;
            let strings = |h: &H| (h.p.highway.invert, h.p.second.as_ref().unwrap().highway.invert);
            window_frames(&mut h, size, vec![vec![]; 4]);
            let key = click_on(&h, ("size-key", "p2"));
            window_frames(&mut h, size, key);
            window_frames(&mut h, size, vec![vec![]; 2]);
            let switch = click_on(&h, ("p2-size-pop", "strings"));
            window_frames(&mut h, size, switch);
            assert_eq!(strings(&h), (false, true), "{size:?}");
            assert!(h.p.second.as_ref().unwrap().chrome.size_open, "{size:?}");
            assert!(h.st.config.get("hw_invert").is_none(), "Player 1's is left alone");

            // the next duet has it; one never set starts as Player 1's is
            h.p.join_second(&mut h.st);
            assert_eq!(strings(&h), (false, true));
            h.st.config.remove(duet::HW_INVERT_KEY);
            h.p.act(&mut h.st, "hw_invert");
            assert_eq!(strings(&h), (true, true));
            h.p.join_second(&mut h.st);
            assert_eq!(strings(&h), (true, true));
        }
    }

    #[test]
    fn both_split_layouts_have_a_settings_card_for_each_player() {
        for size in [vec2(1000.0, 700.0), vec2(1458.0, 820.0), vec2(1920.0, 1028.0)] {
            for layout in [Layout::Stacked, Layout::SideBySide] {
                let mut h = H::with(|cfg| cfg.set("view_highway", true));
                let ctx = h.st.ctx.clone();
                qrs_ui::text::install(&ctx);
                layout.save(&mut h.st);
                h.p.join_second(&mut h.st);
                h.settle();
                let area = Rect::from_min_size(egui::Pos2::ZERO, size);
                let frames = |h: &mut H, all: Vec<Vec<Event>>| {
                    for events in all {
                        let input = egui::RawInput {
                            screen_rect: Some(area),
                            events,
                            ..Default::default()
                        };
                        ctx.run_ui(input, |ui| h.p.ui(ui, &mut h.st, area))
                            .textures_delta
                            .clear();
                        h.p.update(&mut h.st);
                    }
                };
                frames(&mut h, vec![vec![]; 3]);
                let sizes = |h: &H| (h.p.highway.size, h.p.second.as_ref().unwrap().highway.size);
                assert_eq!(sizes(&h), (1, 1));
                let ev = click_on(&h, ("size-key", "split-2"));
                frames(&mut h, ev);
                frames(&mut h, vec![vec![]; 2]);
                let ev = click_on(&h, (egui::Id::new(("p2-size-pop", "Note size")), 2_usize));
                frames(&mut h, ev);
                assert_eq!(sizes(&h), (1, 2), "{size:?} {layout:?}");
                let strings = |h: &H| (h.p.highway.invert, h.p.second.as_ref().unwrap().highway.invert);
                let ev = click_on(&h, ("p2-size-pop", "strings"));
                frames(&mut h, ev);
                assert_eq!(strings(&h), (false, true), "{size:?} {layout:?}");
                h.key(Key::Escape);
                assert!(!h.p.second.as_ref().unwrap().chrome.size_open);
                let ev = click_on(&h, ("size-key", "split-1"));
                frames(&mut h, ev);
                frames(&mut h, vec![vec![]; 2]);
                let ev = click_on(&h, (egui::Id::new(("size-pop", "Note size")), 0_usize));
                frames(&mut h, ev);
                assert_eq!(sizes(&h), (0, 2), "{size:?} {layout:?}");
                let ev = click_on(&h, ("size-pop", "strings"));
                frames(&mut h, ev);
                assert_eq!(strings(&h), (true, true), "{size:?} {layout:?}");
                let ev = click_on(&h, ("size-pop", "strings"));
                frames(&mut h, ev);
                assert_eq!(strings(&h), (false, true), "{size:?} {layout:?}");
                assert!(h.p.size_pop, "the card stays open");
                h.key(Key::Escape);
            }
        }
    }

    #[test]
    fn an_open_duet_follows_settings_and_releases_the_input_for_view_only() {
        let mut h = H::new();
        let engine = h.p.engine().unwrap().clone();
        let first = engine.status().route.input.unwrap();
        let inputs = Inputs::new(&[], Some(first.clone()), 2);
        Selection::ViewOnly.save(&mut h.st.config, &inputs);
        h.p.join_second(&mut h.st);
        h.p.update(&mut h.st);
        assert!(h.p.second.as_ref().unwrap().rig.route().is_none());
        let route = inputs.auto().unwrap();
        Selection::Device(route.clone()).save(&mut h.st.config, &inputs);
        wait_for_input(&mut h);
        assert_eq!(h.p.second.as_ref().unwrap().rig.route(), Some(&route));
        Selection::ViewOnly.save(&mut h.st.config, &inputs);
        h.p.update(&mut h.st);
        let rig = &h.p.second.as_ref().unwrap().rig;
        assert!(rig.route().is_none() && rig.capture.is_none());
        assert_eq!(engine.status().route.input, Some(first));
    }

    #[test]
    fn a_duet_can_share_a_part_but_not_scores_or_input_channels() {
        let mut h = H::new();
        h.p.join_second(&mut h.st);
        wait_for_input(&mut h);
        let second = h.p.second.as_mut().unwrap();
        assert_eq!(second.rig.route().unwrap().channel, 1);
        assert!(second.rig.capture.as_ref().unwrap().connected());
        assert_ne!(second.chart.id, h.p.chart.id);
        assert!(second.chart.glyphs.iter().all(|g| g.group.is_some()));
        second.scorer.groups[2].state = Some(Judgement::Miss);
        assert_eq!(h.p.scorer.groups[2].state, None);
        h.p.seek(0.0);
        assert_eq!(h.p.second.as_ref().unwrap().states[2], None);
        // Pin the channel. Automatic would now follow the newly free channel instead.
        let route = h.p.second.as_ref().unwrap().rig.route().unwrap().clone();
        let inputs = Inputs::new(&[], h.p.engine().unwrap().status().route.input, 2);
        Selection::Device(route).save(&mut h.st.config, &inputs);
        h.p.engine().unwrap().set_channel(1);
        h.tick(0.1);
        assert!(h.p.second.as_ref().unwrap().rig.capture.is_none());
        let before = (h.p.transport.playing(), h.p.now());
        h.p.second_leaves();
        assert!(h.p.second.is_none());
        assert_eq!(before, (h.p.transport.playing(), h.p.now()));
    }

    #[test]
    fn player_twos_tones_follow_their_own_part_and_leave_player_ones_alone() {
        use qrs_audio::tone::{Preset, ToneSpec};
        let mut h = H::new();
        let engine = h.p.engine().unwrap().clone();
        let mut arr = crate::pedalboard::tests::toned("Rhythm");
        arr.notes = h.p.chart.arr.notes.clone();
        arr.beats = h.p.chart.arr.beats.clone();
        // the boards the part should play, by their models (each rig numbers its blocks for itself)
        let models = |t: &ToneSpec| -> Vec<&'static str> {
            let b = t.board().expect("a song tone");
            b.blocks.iter().map(|b| b.def().id).collect()
        };
        let song = crate::pedalboard::SongRig::new(&arr, "", "", &Default::default()).unwrap();
        let [clean, dist] = [0, 1].map(|i| {
            models(&ToneSpec::Board {
                board: song.tones[i].board.clone(),
            })
        });
        assert_ne!(clean, dist);
        let heard = |h: &mut H| {
            wait_for_input(h);
            let start = std::time::Instant::now();
            loop {
                h.p.update(&mut h.st);
                let c = h.p.second.as_ref().unwrap().rig.capture.as_ref().unwrap();
                if *c.tone() != ToneSpec::AsIs {
                    break models(c.tone());
                }
                assert!(start.elapsed().as_secs() < 10);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        for mine in [
            ToneSpec::Preset { preset: Preset::Lead },
            ToneSpec::Board {
                board: qrs_audio::board::presets().swap_remove(0).1,
            },
        ] {
            engine.set_tone(mine);
            h.p.update(&mut h.st);
            let mine = engine.tone();
            // joining in the middle, then moving about: back, on, to the end and to the start again
            h.p.seek(40.0);
            let two = h.p.build_second(&h.st, 0, arr.clone());
            h.st.config.set(crate::duet::ON_KEY, true);
            h.p.second = Some(two);
            assert_eq!(heard(&mut h), dist);
            for (at, want) in [
                (10.0, &clean),
                (31.0, &dist),
                (59.0, &dist),
                (61.0, &clean),
                (45.0, &dist),
                (0.0, &clean),
            ] {
                h.p.seek(at);
                assert_eq!(heard(&mut h), *want, "at {at}");
                assert_eq!(engine.tone(), mine, "at {at}");
            }
            // played through the change at half speed, and back again at a loop's start
            h.p.seek(20.0);
            h.settle();
            h.p.set_speed_to(0.5);
            h.settle();
            h.p.seek(29.0);
            (h.p.loop_a, h.p.loop_b) = (Some(29.0), Some(32.0));
            let (mut before, mut after, mut wrapped) = (0, 0, false);
            for _ in 0..240 {
                h.tick(1.0 / 30.0);
                let now = h.p.transport.position();
                let played = heard(&mut h);
                if now + 1e-6 < 30.0 {
                    before += 1;
                    wrapped |= after > 0;
                    assert_eq!(played, clean, "at {now}");
                } else {
                    after += 1;
                    assert_eq!(played, dist, "at {now}");
                }
            }
            assert!(before > 10 && after > 10 && wrapped, "{before} {after} {wrapped}");
            (h.p.loop_a, h.p.loop_b) = (None, None);
            h.p.set_speed_to(1.0);
            h.p.seek(0.0);
            // P1's tone changes: P2's stays
            engine.set_tone(ToneSpec::Preset {
                preset: Preset::Acoustic,
            });
            assert_eq!(heard(&mut h), clean);
        }
        // a part without tones: P2's own amp
        let mut plain = arr.clone();
        plain.rig.clear();
        let two = h.p.build_second(&h.st, 0, plain);
        h.st.config.set(crate::duet::ON_KEY, true);
        h.p.second = Some(two);
        wait_for_input(&mut h);
        h.p.update(&mut h.st);
        let second = h.p.second.as_ref().unwrap();
        assert!(second.rig.capture.as_ref().unwrap().tone().params().is_some());
    }

    #[test]
    fn player_two_can_leave_but_only_a_new_start_brings_them_back() {
        let mut h = H::new();
        qrs_ui::text::install(&h.st.ctx);
        // (off: neither key does a thing)
        h.key(Key::F6);
        assert!(h.p.second.is_none() && h.st.config.get(crate::duet::LAYOUT_KEY).is_none());
        h.p.join_second(&mut h.st);
        h.key(Key::F6);
        assert_eq!(Layout::load(&h.st.config), Layout::Stacked);
        assert!(h.p.second.is_some());
        h.p.second.as_mut().unwrap().rig.leaves = true;
        h.p.update_second(&h.st);
        assert!(h.p.second.is_none());
        h.key(Key::F6);
        assert_eq!(
            Layout::load(&h.st.config),
            Layout::Stacked,
            "the layout is a duet's"
        );
        assert!(h.p.second.is_none());
    }

    #[test]
    fn a_second_part_leaves_the_first_chart_and_transport_alone() {
        let mut h = H::new();
        h.p.entry.path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../qrs-formats/tests/fixtures/feedpak/extended.feedpak"
        )
        .into();
        let mut bass = h.p.entry.arrangements[0].clone();
        bass.name = "Bass".into();
        bass.key = "bass".into();
        h.p.entry.arrangements.push(bass);
        h.p.seek(2.0);
        let before = (h.p.chart.id, h.p.now(), h.p.transport.playing());
        h.p.join_second(&mut h.st);
        let second = h.p.second.as_ref().unwrap();
        assert!(second.chart.arr.is_bass);
        assert!(second.scorer.instrument().is_bass());
        assert_eq!(before, (h.p.chart.id, h.p.now(), h.p.transport.playing()));
    }
}
