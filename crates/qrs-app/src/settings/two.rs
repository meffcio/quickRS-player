//! Settings › Two players: everything of Player 2's in one place, while the switch on Experimental (`duet::ON_KEY`) is
//! on: what they play into, how loud, through what, and the screen and speakers the two share in a duet.

use eframe::egui;
use egui::{Rect, Ui, pos2, vec2};
use qrs_audio::InputRoute;
use qrs_ui::icons::Icon;
use qrs_ui::knobs;
use qrs_ui::paint;
use qrs_ui::units::px;
use qrs_ui::widgets::{self, ButtonStyle, Segmented};

use super::tone::main_tones;
use super::{SettingsView, caption_lines, line_h};
use crate::duet::{self, Inputs, Layout, Selection};
use crate::state::AppState;

const PAD: f32 = 20.0;
const GAP: f32 = 24.0;

/// After a pan's value in its action: it was set finely (no pull to the middle), and the other player's mirrors it.
const FINE: &str = " fine";
pub(super) const MIRROR: &str = " mirror";
pub(super) const PAN_TIP: &str = "Hold Ctrl as you drag for fine steps. Drag with the right button to mirror \
     the other player's. Double-click to centre.";

/// Player 2's tones, as the page names them: (`duet::tone_choice`'s name, label).
fn tones(bass: bool, now: &'static str) -> Vec<(&'static str, &'static str)> {
    let mut v = vec![("song", "The song's"), ("mine", "Their rig")];
    v.extend(main_tones(bass).into_iter().filter(|t| t.0 != "board"));
    v.push(("as is", "As is"));
    if !v.iter().any(|t| t.0 == now) {
        v.push((now, crate::tones::label(now)));
    }
    v
}

fn pan_words(pan: f32) -> String {
    if pan == 0.0 {
        "Centre".into()
    } else {
        duet::pan_label(pan)
    }
}

impl SettingsView {
    /// The page's actions (keys, clicks, sliders).
    pub(super) fn two_act(&mut self, st: &mut AppState, verb: &str, arg: &str) {
        let mut words = arg.split(' ');
        let n: f32 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0.0);
        match verb {
            "p2input" => {
                let picked = arg
                    .parse()
                    .ok()
                    .and_then(|i: usize| self.second_inputs.get(i).cloned());
                if let Some(s) = picked {
                    let inputs = Inputs::of(st);
                    s.save(&mut st.config, &inputs);
                }
            }
            "p2ch" => {
                if let Selection::Device(r) = Selection::load(&st.config)
                    && let Ok(channel) = arg.parse()
                {
                    let route = InputRoute { channel, ..r };
                    let inputs = Inputs::of(st);
                    Selection::Device(route).save(&mut st.config, &inputs);
                }
            }
            "p2hear" => {
                let said = duet::toggle_heard(st);
                self.say(said);
            }
            "p2tone" => duet::choose_tone(st, arg),
            "p2layout" => {
                if let Some(l) = arg.parse().ok().and_then(|i: usize| Layout::ALL.get(i)) {
                    l.save(st);
                }
            }
            "p2room" => {
                self.open_room_second = true;
                self.closed = true;
            }
            "p2vol" | "setp2vol" => {
                let from = if verb == "p2vol" {
                    duet::volume(&st.config)
                } else {
                    0.0
                };
                let v = crate::volume::level(from + n, 2.0);
                st.config.set(duet::VOL_KEY, v as f64);
            }
            // (a slider runs 0 to 1, a key's step is a tenth of the way from one speaker to the other)
            "pan" | "p2pan" | "setpan" | "setp2pan" => {
                let second = verb.ends_with("p2pan");
                let to = if verb.starts_with("set") {
                    2.0 * n - 1.0
                } else {
                    duet::pan(&st.config, second) + n
                };
                // (the middle is easy to hit, except finely: L1 and L2 are there to be had)
                let to = if !arg.contains(FINE) && to.abs() < 0.03 {
                    0.0
                } else {
                    to
                };
                duet::set_pan(st, second, to);
                if arg.contains(MIRROR) {
                    duet::mirror_pan(st, second);
                }
            }
            _ => {}
        }
    }

    /// Where a pan's slider goes as it's dragged, as its action says it: to the pointer (`to`), or with Ctrl a fifth
    /// of the way the pointer moves, from where it is (`u`). Let go of Ctrl and it follows the pointer's moves in
    /// full, without a jump to it. With the right button the other player's mirrors it.
    pub(super) fn pan_dragged(&mut self, ui: &Ui, x: f32, width: f32, to: f32, u: f32) -> String {
        let (ctrl, right) = (crate::pan::fine(ui), crate::pan::mirrors(ui));
        if ctrl && self.fine_pan.is_none() {
            self.fine_pan = Some((x, u));
        }
        let mut v = to.to_string();
        if let Some((last, at)) = &mut self.fine_pan {
            let rate = if ctrl { crate::pan::FINE_RATE } else { 1.0 };
            *at = (*at + rate * (x - *last) / width.max(1.0)).clamp(0.0, 1.0);
            *last = x;
            v = format!("{at}{FINE}");
        }
        if right {
            v += MIRROR;
        }
        v
    }

    pub(super) fn draw_two(&mut self, ui: &Ui, st: &AppState, body: Rect) -> f32 {
        let mut y = self.draw_second_guitar(ui, st, body, body.min.y, &Inputs::of(st)) + px(GAP);
        y = self.draw_second_sound(ui, st, body, y) + px(GAP);
        self.anchor("duet", y, body);
        self.draw_duet(ui, st, body, y)
    }

    /// What they play into, whether it's heard and how loud.
    fn draw_second_guitar(&mut self, ui: &Ui, st: &AppState, body: Rect, y: f32, inputs: &Inputs) -> f32 {
        let selection = Selection::load(&st.config);
        let devices: Vec<_> = inputs.devices.iter().filter(|d| !d.channels.is_empty()).collect();
        let mut labels = vec!["Automatic".to_owned()];
        let mut notes = vec![
            inputs
                .auto()
                .and_then(|r| Some(format!("{}, channel {}", inputs.source(&r)?.name, r.channel + 1)))
                .unwrap_or_else(|| "a second cable, or a free channel".into()),
        ];
        let mut choices = vec![Selection::Automatic];
        for d in &devices {
            let n = d.channels.len();
            labels.push(d.name.clone());
            notes.push(if n == 1 {
                format!("channel {}", d.channels[0] + 1)
            } else {
                format!("{n} free channels")
            });
            // (the channel it's on already, when it is)
            let channel = match &selection {
                Selection::Device(r) if r.device == d.id && d.channels.contains(&r.channel) => r.channel,
                _ => d.channels[0],
            };
            choices.push(Selection::Device(InputRoute {
                device: d.id.clone(),
                channel,
            }));
        }
        let mut current = match &selection {
            Selection::Automatic => Some(0),
            Selection::Device(r) => devices.iter().position(|d| d.id == r.device).map(|i| i + 1),
            Selection::ViewOnly => None,
        };
        // (one that isn't there now, or has no channel free)
        if let (None, Selection::Device(r)) = (current, &selection) {
            let known = inputs.source(r);
            labels.push(known.map_or("The input you chose".into(), |d| d.name.clone()));
            notes.push(if known.is_some() {
                "Player 1 is on its channel".into()
            } else {
                "not connected".into()
            });
            current = Some(choices.len());
            choices.push(selection.clone());
        }
        labels.push("No guitar".into());
        notes.push("they follow the notes only".into());
        choices.push(Selection::ViewOnly);
        let current = current.or(Some(choices.len() - 1));

        // the channels, where the chosen one has more than one free
        let channels: Vec<i32> = match &selection {
            Selection::Device(r) => inputs
                .source(r)
                .map(|d| d.channels.clone())
                .filter(|c| c.len() > 1)
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        const PER_ROW: usize = 6;
        let ch_h = channels.len().div_ceil(PER_ROW) as f32 * px(50.0);
        let ctx = ui.ctx();
        let pad = px(PAD);
        let (head, sw) = (Self::h_heading(ctx), Self::h_switch("md", true));
        let list_h = labels.len() as f32 * px(44.0);
        let slider_h = line_h(ctx, 15.0) + px(42.0);
        let h = 2.0 * pad + head + list_h + ch_h + px(22.0 + 14.0 + 18.0 + 18.0) + sw + slider_h;
        let card = Rect::from_min_size(pos2(body.min.x, y), vec2(body.width(), h));
        let p = ui.painter().clone();
        paint::card(&p, card, 24.0, false);
        let (x, w) = (card.min.x + pad, card.width() - 2.0 * pad);
        let mut y = self.heading(
            &p,
            "PLAYER 2'S GUITAR",
            x,
            card.min.y + pad,
            Some(x + w),
            "Player 1's is on Sound",
            "",
        );
        let at = Rect::from_min_size(pos2(x, y), vec2(w, 0.0));
        let (rects, clicked) =
            widgets::radio_rows(ui, at, "set-p2input", &labels, &notes, current, 44.0, 14.0);
        self.radios("p2input", "", &rects);
        self.second_inputs = choices;
        if let Some(i) = clicked {
            self.acts.push(format!("p2input:{i}"));
        }
        y = rects.last().map_or(y, |r| r.max.y);
        for (row, group) in channels.chunks(PER_ROW).enumerate() {
            let names: Vec<String> = group.iter().map(|ch| format!("Channel {}", ch + 1)).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let sel = match &selection {
                Selection::Device(r) => group.iter().position(|ch| *ch == r.channel),
                _ => None,
            };
            let r = Rect::from_min_size(pos2(x, y + px(10.0)), vec2(w, px(40.0)));
            let acts = group.iter().map(|ch| format!("p2ch:{ch}")).collect();
            self.segments(ui, r, &format!("p2ch{row}"), &names, sel, acts);
            y = r.max.y;
        }
        // its level, as it comes in
        let meter = Rect::from_min_size(pos2(x, y + px(22.0)), vec2(w, px(14.0)));
        knobs::led_meter(&p, self.second_level.unwrap_or(0.0), meter, 32);
        y = meter.max.y + px(18.0);
        let note = st.second_menu.as_ref().and_then(|m| m.note.as_deref());
        let on = duet::amp_now(st).on;
        self.switch_row(
            ui,
            x,
            y,
            w,
            "Hear their guitar",
            note.unwrap_or("in the menus and in a duet; off, they're still scored"),
            on,
            "p2hear",
            "md",
            "",
            700,
        );
        y += sw + px(18.0);
        let volume = duet::volume(&st.config);
        self.slider_row(
            ui,
            x,
            y,
            w,
            "Their volume",
            &crate::volume::pct(volume),
            volume / 2.0,
            "p2vol",
            "",
        );
        card.max.y
    }

    /// What they play through, and the door to their amp room.
    fn draw_second_sound(&mut self, ui: &Ui, st: &AppState, body: Rect, y: f32) -> f32 {
        let ctx = ui.ctx();
        let pad = px(PAD);
        let cap_h = 2.0 * line_h(ctx, 13.0) + px(6.0);
        let h = 2.0 * pad + Self::h_heading(ctx) + px(44.0 + 10.0 + 14.0 + 44.0) + cap_h;
        let card = Rect::from_min_size(pos2(body.min.x, y), vec2(body.width(), h));
        let p = ui.painter().clone();
        paint::card(&p, card, 24.0, false);
        let (x, w) = (card.min.x + pad, card.width() - 2.0 * pad);
        let y = self.heading(&p, "PLAYER 2'S SOUND", x, card.min.y + pad, None, "", "");
        let now = duet::tone_choice(&st.config);
        let list = tones(duet::instrument(st).is_bass(), now);
        let labels: Vec<&str> = list.iter().map(|t| t.1).collect();
        let r = Rect::from_min_size(pos2(x, y), vec2(w, px(44.0)));
        let acts = list.iter().map(|t| format!("p2tone:{}", t.0)).collect();
        let sel = list.iter().position(|t| t.0 == now);
        self.segments(ui, r, "p2tone", &labels, sel, acts);
        caption_lines(
            &p,
            "The song's: the tones of the part they play, changing as it does; in the menus, their rig. Their rig is \
             their own, set up in their amp room. The sounds you save are there for both.",
            x,
            r.max.y + px(10.0),
            w,
            13.0,
            2,
        );
        let label = "Open Player 2's amp room";
        let bw = widgets::button_width(ctx, label, "", 14.0, true);
        let b = Rect::from_min_size(pos2(x, card.max.y - pad - px(44.0)), vec2(bw, px(44.0)));
        self.button(
            ui,
            b,
            label,
            "",
            "p2room",
            ButtonStyle {
                icon: Some(Icon::Sliders),
                size: 14.0,
                r: Some(14.0),
                ..Default::default()
            },
        );
        card.max.y
    }

    /// What there is only with both in a song: how the screen is shared, and where each guitar sits.
    fn draw_duet(&mut self, ui: &Ui, st: &AppState, body: Rect, y: f32) -> f32 {
        let ctx = ui.ctx();
        let pad = px(PAD);
        let slider_h = line_h(ctx, 15.0) + px(42.0);
        let cap_h = 2.0 * line_h(ctx, 13.0) + px(4.0);
        let h = 2.0 * pad + Self::h_heading(ctx) + px(44.0 + 22.0 + 10.0) + slider_h + cap_h;
        let card = Rect::from_min_size(pos2(body.min.x, y), vec2(body.width(), h));
        let p = ui.painter().clone();
        paint::card(&p, card, 24.0, false);
        let (x, w) = (card.min.x + pad, card.width() - 2.0 * pad);
        let y = self.heading(
            &p,
            "IN A DUET",
            x,
            card.min.y + pad,
            Some(x + w),
            "F6 changes the screen as you play",
            "",
        );
        let r = Rect::from_min_size(pos2(x, y), vec2(w, px(44.0)));
        let now = Layout::load(&st.config);
        let sel = Layout::ALL.iter().position(|l| *l == now);
        let acts = (0..Layout::ALL.len()).map(|i| format!("p2layout:{i}")).collect();
        self.segments(ui, r, "p2layout", &Layout::ALL.map(Layout::label), sel, acts);
        let half = (w - px(28.0)) / 2.0;
        let y = r.max.y + px(22.0);
        for (i, (label, kind)) in [
            ("Player 1, left to right", "pan"),
            ("Player 2, left to right", "p2pan"),
        ]
        .into_iter()
        .enumerate()
        {
            let pan = duet::pan(&st.config, i == 1);
            let x = x + i as f32 * (half + px(28.0));
            self.slider_row(
                ui,
                x,
                y,
                half,
                label,
                &pan_words(pan),
                (pan + 1.0) / 2.0,
                kind,
                "",
            );
            if self.slider == Some(kind) && crate::pan::mirrors(ui) {
                let by = Rect::from_min_size(pos2(x, y), vec2(half, slider_h));
                let pans = [false, true].map(|second| duet::pan(&st.config, second));
                crate::pan::mirror_card(ctx, by, i == 1, pans);
            }
        }
        caption_lines(
            &p,
            "Start one in your songs: pick a song, then \u{201c}2 players\u{201d} in Pick a part. Both \
             sit there in the menus too; in a song played alone, Player 1 is in the middle.",
            x,
            y + slider_h + px(10.0),
            w,
            13.0,
            2,
        );
        card.max.y
    }

    /// A segmented control as wide as its words, within `r`, for the mouse and the keys.
    fn segments(
        &mut self,
        ui: &Ui,
        r: Rect,
        key: &str,
        labels: &[&str],
        sel: Option<usize>,
        acts: Vec<String>,
    ) {
        let mut so = Segmented::new(labels, sel);
        so.size = 14.0;
        so.pad = 4.0;
        let so = widgets::fit_segmented(ui.ctx(), r.width(), so, None);
        self.choice(key, r, sel, acts.clone());
        if let (_, Some(i)) = widgets::segmented(ui, r, ("set-two", key), &so) {
            self.acts.push(acts[i].clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrs_audio::devices::rank;

    fn state(dir: &std::path::Path) -> AppState {
        let ctx = egui::Context::default();
        qrs_ui::text::install(&ctx);
        AppState::for_test(&ctx, dir.to_owned(), Default::default())
    }

    #[test]
    fn both_guitars_stay_separate_and_the_page_resets_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let mut st = state(dir.path());
        let mut v = SettingsView::new(duet::PAGE);
        st.config.set(duet::ON_KEY, true);
        let old = serde_json::json!({"volume":0.46,"on":true});
        st.config.set("player2_amp", old);
        duet::migrate_volume(&mut st.config);
        assert_eq!(duet::volume(&st.config), 0.46);
        assert_eq!(st.config.get("player2_amp").unwrap()["on"], true);
        v.act(&mut st, None, "setpan:0");
        v.act(&mut st, None, "setp2pan:1");
        v.act(&mut st, None, "setp2vol:1.75");
        assert_eq!(duet::pan(&st.config, false), -1.0);
        assert_eq!(duet::pan(&st.config, true), 1.0);
        v.act(&mut st, None, "p2pan:-0.1");
        assert_eq!(duet::pan(&st.config, true), 0.9);
        assert_eq!(duet::volume(&st.config), 1.75);
        assert!(st.config.get("guitar_volume").is_none());
        v.act(&mut st, None, "p2tone:lead");
        assert_eq!(duet::tone_choice(&st.config), "lead");
        assert_eq!(crate::tones::outside(&st.config), "as is", "Player 1's is theirs");
        super::super::reset::reset(&mut st.config, duet::PAGE);
        assert_eq!(duet::pan(&st.config, true), 0.0);
        assert_eq!(duet::pan(&st.config, false), 0.0);
        assert_eq!(duet::volume(&st.config), 0.6);
        assert!(
            duet::enabled(&st.config),
            "still on: the switch is Experimental's"
        );
        super::super::reset::reset(&mut st.config, "experimental");
        assert!(!duet::enabled(&st.config));
    }

    #[test]
    fn a_pan_goes_finely_with_ctrl_and_mirrors_the_others_with_the_right_button() {
        use egui::{Event, Modifiers, PointerButton};
        let dir = tempfile::tempdir().unwrap();
        let mut st = state(dir.path());
        let mut v = SettingsView::new(duet::PAGE);
        let ctx = st.ctx.clone();
        let mut now = 0.0;
        let mut frame = |st: &mut AppState, ctrl: bool, mut events: Vec<Event>| {
            now += 0.05;
            let modifiers = if ctrl { Modifiers::CTRL } else { Modifiers::NONE };
            events.insert(0, Event::ModifiersChanged(modifiers));
            let body = Rect::from_min_size(pos2(0.0, 0.0), vec2(700.0, 400.0));
            let input = egui::RawInput {
                screen_rect: Some(body),
                time: Some(now),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                v.draw_duet(ui, st, body, 0.0);
            })
            .textures_delta
            .clear();
            for act in std::mem::take(&mut v.acts) {
                v.act(st, None, &act);
            }
            let pan = |second| (100.0 * duet::pan(&st.config, second)).round() as i32;
            (pan(false), pan(true))
        };
        frame(&mut st, false, vec![]);
        frame(&mut st, false, vec![]);
        let slider = |kind: &str| {
            let id = egui::Id::new(("set-slider", kind));
            let r = st.ctx.read_response(id).expect("a pan's slider").rect;
            r.shrink2(vec2(px(8.0), px(12.0)))
        };
        let (one, two) = (slider("pan"), slider("p2pan"));
        let at = |r: Rect, pan: f32| pos2(r.min.x + (pan + 1.0) / 2.0 * r.width(), r.center().y);
        let to = |p| vec![Event::PointerMoved(p)];
        let button = |pos, button, pressed| {
            vec![Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            }]
        };
        let (left, right) = (PointerButton::Primary, PointerButton::Secondary);

        // the left button: one player's, to the pointer
        let p = at(one, -0.25);
        frame(&mut st, false, to(p));
        assert_eq!(frame(&mut st, false, button(p, left, true)), (-25, 0));
        // Ctrl on the way: a fifth of the pointer's move, and no jump when it's let go
        assert_eq!(frame(&mut st, true, vec![]), (-25, 0));
        let p = at(one, 0.25);
        assert_eq!(frame(&mut st, true, to(p)), (-15, 0));
        assert_eq!(frame(&mut st, false, vec![]), (-15, 0));
        // (finely it stops beside the middle, where else it's pulled there)
        let p = at(one, 0.38);
        assert_eq!(frame(&mut st, false, to(p)), (-2, 0));
        assert_eq!(frame(&mut st, false, button(p, left, false)), (-2, 0));

        // the right button: the other player's mirrors it, whichever is dragged
        let p = at(two, 0.25);
        for _ in 0..12 {
            frame(&mut st, false, to(p));
        }
        assert_eq!(frame(&mut st, false, button(p, right, true)), (-25, 25));
        let p = at(two, -0.6);
        assert_eq!(frame(&mut st, false, to(p)), (60, -60));
        assert_eq!(frame(&mut st, false, button(p, right, false)), (60, -60));

        // both together, from where it is and not from the pointer
        let p = at(one, 0.0);
        for _ in 0..12 {
            frame(&mut st, true, to(p));
        }
        assert_eq!(frame(&mut st, true, button(p, right, true)), (60, -60));
        let p = at(one, 0.5);
        assert_eq!(frame(&mut st, true, to(p)), (70, -70));
        assert_eq!(frame(&mut st, true, button(p, right, false)), (70, -70));

        // a double click centres one, with the right button both
        for (which, both) in [(left, (0, -70)), (right, (0, 0))] {
            let p = at(one, 0.4);
            for _ in 0..12 {
                frame(&mut st, false, to(p));
            }
            let mut end = (1, 1);
            for pressed in [true, false, true, false] {
                end = frame(&mut st, false, button(p, which, pressed));
            }
            assert_eq!(end, both);
        }
    }

    #[test]
    fn their_input_is_picked_from_what_is_free_and_player_ones_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut st = state(dir.path());
        let primary = serde_json::json!({"channel": 1});
        st.config.set("audio", primary.clone());
        let mut device = qrs_audio::backend::null::enumerate().remove(0);
        device.input_channels = 3;
        let first = InputRoute {
            device: device.id.clone(),
            channel: 1,
        };
        let inputs = Inputs::new(&rank::rank_inputs(&[device], None), Some(first.clone()), 3);
        let mut v = SettingsView::new(duet::PAGE);
        let mut pick = |act: &str| {
            let body = Rect::from_min_size(pos2(0.0, 0.0), vec2(700.0, 900.0));
            let input = egui::RawInput {
                screen_rect: Some(body),
                ..Default::default()
            };
            let ctx = st.ctx.clone();
            ctx.run_ui(input, |ui| {
                v.draw_second_guitar(ui, &st, body, 0.0, &inputs);
            })
            .textures_delta
            .clear();
            v.act(&mut st, None, act);
            Selection::load(&st.config)
        };
        let on = |channel| {
            Selection::Device(InputRoute {
                channel,
                ..first.clone()
            })
        };
        // (Player 1 is on its second channel: the first and the third are free)
        assert_eq!(pick("p2input:1"), on(0));
        assert_eq!(pick("p2ch:2"), on(2));
        assert_eq!(pick("p2input:1"), on(2), "it stays on its channel");
        assert_eq!(pick("p2input:2"), Selection::ViewOnly);
        assert_eq!(pick("p2input:0"), Selection::Automatic);
        assert_eq!(st.config.get("audio"), Some(&primary));
    }
}
