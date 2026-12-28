//! Player 2 keeps its own input selection and plays the song's tones for its part, or its own built-in amp. Device
//! names are display-only.
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use super::{Align2, AppState, Rect, Ui, pos2, t, txt, vec2};
use crate::duet::{self, Amp, BOARD_KEY, Heard, INPUT_KEY, Inputs, MenuStatus, Selection, Tone};
use crate::pedalboard::SongRig;
use eframe::egui::Sense;
use qrs_audio::board::Board;
use qrs_audio::devices::rank::InputKind;
use qrs_audio::engine::PendingSecond;
use qrs_audio::rt::second::{SecondAmp, SecondCapture};
use qrs_audio::tone::{Preset, ToneSpec};
use qrs_audio::{Engine, InputRoute};
use qrs_formats::Arrangement;
use qrs_ui::widgets::{ButtonStyle, button};
use qrs_ui::{paint, widgets};

pub(super) struct Rig {
    pub(super) capture: Option<SecondCapture>,
    pub(super) panel: bool,
    /// The panel's Leave: Player 2 stops here.
    pub(super) leaves: bool,
    picker: Option<usize>,
    route: Option<InputRoute>,
    saved: Option<serde_json::Value>,
    inputs: Inputs,
    refresh: Instant,
    pending: Option<PendingSecond>,
    retry: Instant,
    error: Option<String>,
    amp: Amp,
    /// Their own rig from the amp room (None: they have none yet), and the config it was read from (each read gives
    /// the blocks new ids, which would be another tone).
    board: Option<Board>,
    board_from: Option<serde_json::Value>,
    /// The amp room is Player 2's: what it plays, heard whatever else is chosen.
    room: Option<ToneSpec>,
    trim: f32,
    /// The song's tones for this part (None: it has none), and the one in force now.
    song: Option<SongRig>,
    song_tone: usize,
    /// They are being made.
    making: Option<Receiver<Option<SongRig>>>,
    /// Player 1's tone and when it last changed; since when a change of ours has waited for it.
    first_tone: Option<ToneSpec>,
    first_changed: Option<Instant>,
    held: Option<Instant>,
}

/// Longer than a tone's crossfade (30 ms). While one runs, both its rigs do.
const APART: Duration = Duration::from_millis(60);

/// The part's tones, made on another thread (measuring their loudness takes a moment). As the song has them: what
/// Player 1 changed on their pedalboard stays Player 1's, also when both play this part.
fn make_song(arr: &Arrangement) -> Option<Receiver<Option<SongRig>>> {
    if arr.rig.is_empty() {
        return None;
    }
    let tones = Arrangement {
        rig: arr.rig.clone(),
        tones: arr.tones.clone(),
        base_tone: arr.base_tone.clone(),
        artist: arr.artist.clone(),
        title: arr.title.clone(),
        ..Default::default()
    };
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("qrs-second-rig".into())
        .spawn(move || {
            let _ = tx.send(SongRig::new(&tones, "", "", &Default::default()));
        })
        .ok()?;
    Some(rx)
}

impl Rig {
    pub(super) fn new(st: &AppState, arr: &Arrangement) -> Self {
        let preset = if arr.is_bass { Preset::Bass } else { Preset::Clean };
        let inputs = Inputs::default();
        Self {
            capture: None,
            panel: false,
            leaves: false,
            picker: None,
            pending: None,
            error: None,
            route: Selection::load(&st.config).resolve(&inputs),
            inputs,
            refresh: Instant::now(),
            retry: Instant::now(),
            saved: st.config.get(INPUT_KEY).cloned(),
            amp: Amp::load(&st.config).unwrap_or(Amp {
                preset,
                params: preset.params(),
                on: false,
            }),
            board: None,
            board_from: None,
            room: None,
            trim: 0.0,
            song: None,
            song_tone: 0,
            making: make_song(arr),
            first_tone: None,
            first_changed: None,
            held: None,
        }
    }

    /// Whether a change of ours waits: when both players' tones change at one place in the song, four rigs would run
    /// at once for the length of the crossfade, too many for one callback with NAM captures. Player 1's goes first.
    /// Never held long, whatever Player 1 keeps turning.
    fn hold(&mut self, now: Instant, first: ToneSpec, changing: bool) -> bool {
        if self.first_tone.as_ref() != Some(&first) && self.first_tone.replace(first).is_some() {
            self.first_changed = Some(now);
        }
        if !changing {
            self.held = None;
            return false;
        }
        let since = *self.held.get_or_insert(now);
        self.first_changed.is_some_and(|t| now.duration_since(t) < APART)
            && now.duration_since(since) < 2 * APART
    }

    /// Every frame: the song's tone in force at `pos` (song seconds), wherever the song was moved to.
    pub(super) fn follow(&mut self, pos: f64) {
        if let Some(rx) = &self.making {
            match rx.try_recv() {
                Ok(song) => {
                    self.song = song;
                    self.making = None;
                }
                Err(TryRecvError::Disconnected) => self.making = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        self.song_tone = self.song.as_ref().map_or(0, |s| s.at(pos));
    }

    /// The song's tones play: they are chosen and this part has them.
    fn plays_song(&self, cfg: &qrs_library::Config) -> bool {
        self.song.is_some() && duet::tone(cfg) == Tone::Song
    }

    /// What they play through now: the song's tones, or what stands in for them on a part that has none.
    fn plays(&self, cfg: &qrs_library::Config) -> Tone {
        match duet::tone(cfg) {
            Tone::Song if self.song.is_none() && self.making.is_none() => {
                if cfg.get(BOARD_KEY).is_some() {
                    Tone::Mine
                } else {
                    Tone::Amp
                }
            }
            t => t,
        }
    }

    /// The tone to play now (None: the song's are still being made).
    fn tone(&mut self, cfg: &qrs_library::Config) -> Option<ToneSpec> {
        if let Some(t) = &self.room {
            return Some(t.clone());
        }
        match self.plays(cfg) {
            Tone::Song => {
                let t = self.song.as_ref()?.tones.get(self.song_tone)?;
                Some(ToneSpec::Board {
                    board: t.board.clone(),
                })
            }
            Tone::Amp => Some(ToneSpec::Custom {
                params: self.amp.params,
            }),
            Tone::AsIs => Some(ToneSpec::AsIs),
            Tone::Mine => {
                let from = cfg.get(BOARD_KEY);
                if self.board.is_none() || self.board_from.as_ref() != from {
                    self.board = Some(duet::board(cfg));
                    self.board_from = from.cloned();
                }
                self.board.clone().map(|board| ToneSpec::Board { board })
            }
        }
    }

    /// The amp room's tone for them (None: the room isn't theirs).
    pub(super) fn set_room(&mut self, tone: Option<ToneSpec>) {
        self.room = tone;
    }

    /// Their input, for the amp room, once it's connected.
    pub(super) fn heard(&self) -> Option<Heard> {
        let d = self.inputs.source(self.route.as_ref()?)?;
        Some(Heard {
            ear: self.capture.as_ref()?.ear(),
            input: (duet::input_id(&d.id), d.name.clone()),
        })
    }

    #[cfg(test)]
    pub(super) fn route(&self) -> Option<&InputRoute> {
        self.route.as_ref()
    }

    fn select(&mut self, route: Option<InputRoute>, st: &mut AppState) {
        let selection = route.map_or(Selection::ViewOnly, Selection::Device);
        selection.save(&mut st.config, &self.inputs);
        self.apply_selection(&st.config, selection);
        st.save_config();
    }

    fn apply_selection(&mut self, cfg: &qrs_library::Config, selection: Selection) {
        let route = selection.resolve(&self.inputs);
        self.saved = cfg.get(INPUT_KEY).cloned();
        if route != self.route {
            self.capture = None;
            self.pending = None;
            self.retry = Instant::now();
            self.error = None;
            self.route = route;
        }
        if let Some(amp) = Amp::load(cfg) {
            self.amp = amp;
        } else {
            self.amp.on = self
                .route
                .as_ref()
                .and_then(|r| self.inputs.source(r))
                .is_some_and(|d| duet::starts_heard(d.kind));
        }
    }

    /// Screenshots: the panel with the part's tones made.
    #[cfg(feature = "shots")]
    pub(super) fn stage(&mut self) {
        if let Some(rx) = self.making.take() {
            self.song = rx.recv().ok().flatten();
        }
        self.panel = true;
    }

    pub(super) fn toggle_panel(&mut self) {
        self.picker = None;
        self.panel = !self.panel;
    }

    pub(super) fn muted(&self) -> bool {
        !self.amp.on
    }

    pub(super) fn mute(&mut self, st: &mut AppState) {
        self.amp.on = !self.amp.on;
        self.amp.save(&mut st.config);
    }

    pub(super) fn label(&self, cfg: &qrs_library::Config) -> &str {
        if self.route.is_none() {
            "View only"
        } else if !self.amp.on {
            "Muted"
        } else {
            match self.plays(cfg) {
                Tone::Song => (self.song.as_ref())
                    .and_then(|s| s.tones.get(self.song_tone))
                    .map_or("Song's tone", |t| &t.label),
                Tone::Amp => self.amp.preset.label(),
                Tone::Mine => "My rig",
                Tone::AsIs => "As is",
            }
        }
    }

    pub(super) fn view_only(&self) -> bool {
        self.route.is_none()
    }

    pub(super) fn message(&self) -> &str {
        if self.route.is_none() {
            "Open Audio to select a second input"
        } else {
            self.error.as_deref().unwrap_or("Connecting input…")
        }
    }

    // True when the scorer must begin a fresh capture timeline.
    pub(super) fn update(&mut self, st: &AppState, engine: &Engine, bass: bool) -> bool {
        let now = Instant::now();
        let status = engine.status();
        let first = status.route.input;
        let count = status.input.map_or(0, |i| i.channels as i32);
        let changed = self.saved.as_ref() != st.config.get(INPUT_KEY);
        if changed || now >= self.refresh || first != self.inputs.first || count != self.inputs.count {
            let ranked = st.audio.as_ref().map(|a| a.ranked_inputs()).unwrap_or_default();
            self.inputs = Inputs::new(&ranked, first, count);
            self.refresh = now + Duration::from_secs(1);
            if self
                .route
                .as_ref()
                .is_some_and(|r| self.inputs.source(r).is_none())
            {
                self.capture = None;
                self.pending = None;
            }
            self.apply_selection(&st.config, Selection::load(&st.config));
        }
        // (Settings and the amp room change these while this plays)
        if let Some(amp) = Amp::load(&st.config) {
            self.amp = amp;
        }
        let Some(route) = self.route.clone() else {
            return false;
        };
        if let Some(f) = &self.inputs.first
            && f.device == route.device
            && (f.channel < 0 || f.channel == route.channel)
        {
            self.capture = None;
            self.pending = None;
            self.error = Some("Input in use by P1 · choose another in Audio".into());
            return false;
        }
        if self.capture.as_ref().is_some_and(|c| !c.connected()) {
            self.capture = None;
            self.retry = now + Duration::from_millis(500);
            self.error = Some("Input disconnected · reconnecting…".into());
        }
        let mut joined = false;
        if let Some(result) = self.pending.as_ref().and_then(PendingSecond::poll) {
            self.pending = None;
            match result {
                Ok(c) => {
                    self.capture = Some(c);
                    self.error = None;
                    joined = true;
                }
                Err(e) => {
                    self.error = Some(e);
                    self.retry = now + Duration::from_secs(2);
                }
            }
        }
        let mut tone = self.tone(&st.config);
        let playing = self.capture.as_ref().map(|c| c.tone().clone());
        let changing = playing != tone && playing.is_some_and(|t| t != ToneSpec::AsIs) && tone.is_some();
        if self.hold(now, engine.tone(), changing) {
            tone = None;
        }
        let audible = self.amp.on;
        self.trim = crate::calibrate::load(&st.config, &duet::input_id(&route.device)).trim_db;
        if let Some(c) = &mut self.capture {
            if crate::captures::is_ready() {
                c.refresh_files();
            }
            let toned = match &tone {
                Some(t) => c.set_tone(t),
                // (the song's are being made, silent rather than dry; or a change waits)
                None => *c.tone() != ToneSpec::AsIs,
            };
            if !toned {
                return joined;
            }
            c.set_amp(SecondAmp {
                volume: if audible { duet::volume(&st.config) } else { 0.0 },
                trim_db: self.trim,
                pan: duet::pan(&st.config, true),
            });
        } else if self.pending.is_none() && now >= self.retry {
            let Some(d) = self.inputs.source(&route) else {
                self.error = Some("Input unavailable · reconnect or open Audio".into());
                self.retry = self.refresh;
                return false;
            };
            let cal = crate::calibrate::load(&st.config, &duet::input_id(&route.device));
            self.pending = Some(engine.second_input(
                route.clone(),
                bass,
                cal.onset_or_default(d.kind == InputKind::Microphone),
            ));
        }
        joined
    }

    pub(super) fn draw(&mut self, ui: &Ui, well: Rect, st: &mut AppState) {
        let th = t();
        let p = ui.painter();
        let rect = Rect::from_center_size(well.center(), vec2(580.0, 252.0));
        paint::card(p, rect, 15.0, true);
        let x = rect.left() + 18.0;
        let y = rect.top() + 14.0;
        let key = |left, top, width| Rect::from_min_size(pos2(x + left, y + top), vec2(width, 32.0));
        let label = |s: &str, top| {
            txt(
                p,
                s,
                pos2(x, y + top),
                14.0,
                th.text_2,
                700,
                Align2::LEFT_CENTER,
                Some(88.0),
            )
        };
        // Preview the choices without starting a stream on every device along the way.
        if let Some(page) = self.picker {
            let devices: Vec<_> = self
                .inputs
                .devices
                .iter()
                .filter(|d| !d.channels.is_empty())
                .collect();
            let pages = devices.len().div_ceil(4).max(1);
            let page = page.min(pages - 1);
            label("P2 input", 16.0);
            if pages > 1
                && button(
                    ui,
                    key(292.0, 0.0, 136.0),
                    "p2_more",
                    &format!("More  {}/{}", page + 1, pages),
                    "",
                    ButtonStyle::default(),
                )
                .clicked()
            {
                self.picker = Some((page + 1) % pages);
            }
            if button(
                ui,
                key(444.0, 0.0, 100.0),
                "p2_back",
                "Back",
                "",
                ButtonStyle::default(),
            )
            .clicked()
            {
                self.picker = None;
            }
            if devices.is_empty() {
                txt(
                    p,
                    "Connect a second cable or free a channel on P1's interface.",
                    rect.center(),
                    15.0,
                    th.text_2,
                    600,
                    Align2::CENTER_CENTER,
                    None,
                );
            }
            for (i, d) in devices.into_iter().skip(page * 4).take(4).enumerate() {
                let active = self
                    .route
                    .as_ref()
                    .is_some_and(|r| r.device == d.id && d.channels.contains(&r.channel));
                if button(
                    ui,
                    key(0.0, 40.0 + 38.0 * i as f32, 544.0),
                    ("p2_pick", &d.id),
                    &d.name,
                    "",
                    ButtonStyle::active(active),
                )
                .clicked()
                {
                    let channel = self
                        .route
                        .as_ref()
                        .filter(|_| active)
                        .map_or(d.channels[0], |r| r.channel);
                    self.select(
                        Some(InputRoute {
                            device: d.id.clone(),
                            channel,
                        }),
                        st,
                    );
                    self.picker = None;
                    return;
                }
            }
            if button(
                ui,
                key(0.0, 192.0, 544.0),
                "p2_off",
                "View only",
                "",
                ButtonStyle::active(self.route.is_none()),
            )
            .clicked()
            {
                self.select(None, st);
                self.picker = None;
            }
            return;
        }
        label("P1 input", 16.0);
        let first = self.inputs.first.as_ref().and_then(|r| {
            let channel = if r.channel < 0 {
                "Mix".into()
            } else {
                format!("Ch {}", r.channel + 1)
            };
            Some(format!("{channel}  ·  {}", self.inputs.source(r)?.name))
        });
        txt(
            p,
            first.as_deref().unwrap_or("None"),
            pos2(x + 94.0, y + 16.0),
            14.0,
            th.text,
            600,
            Align2::LEFT_CENTER,
            Some(340.0),
        );
        if button(
            ui,
            key(444.0, 0.0, 100.0),
            "p2_done",
            "Done",
            "G",
            ButtonStyle::default(),
        )
        .clicked()
        {
            self.panel = false;
        }
        label("P2 input", 53.0);
        let current = self.route.as_ref().and_then(|r| self.inputs.source(r));
        let name = current.map_or(
            if self.route.is_some() {
                "Unavailable"
            } else {
                "View only"
            },
            |d| d.name.as_str(),
        );
        let next = button(
            ui,
            key(94.0, 37.0, 338.0),
            "p2_device",
            name,
            "",
            ButtonStyle::active(current.is_some()),
        )
        .clicked();
        let channel = self
            .route
            .as_ref()
            .map_or_else(|| "—".into(), |r| format!("Ch {}", r.channel + 1));
        let change = button(
            ui,
            key(444.0, 37.0, 100.0),
            "p2_channel",
            &channel,
            "",
            ButtonStyle {
                enabled: current.is_some_and(|d| {
                    d.channels.len() > 1
                        || self
                            .route
                            .as_ref()
                            .is_some_and(|r| !d.channels.is_empty() && !d.channels.contains(&r.channel))
                }),
                ..Default::default()
            },
        )
        .clicked();
        if next {
            self.picker = Some(0);
        } else if change
            && let Some(d) = current
            && let Some(r) = &self.route
        {
            let channel = d
                .channels
                .iter()
                .copied()
                .find(|&c| c > r.channel)
                .unwrap_or(d.channels[0]);
            self.select(
                Some(InputRoute {
                    device: d.id.clone(),
                    channel,
                }),
                st,
            );
        }
        label("P2 tone", 90.0);
        let chosen = duet::tone(&st.config);
        let from_song = chosen == Tone::Song;
        for (i, (name, tone)) in [
            ("Song's tone", Tone::Song),
            ("My amp", Tone::Amp),
            ("My rig", Tone::Mine),
            ("As is", Tone::AsIs),
        ]
        .into_iter()
        .enumerate()
        {
            if button(
                ui,
                key(94.0 + 114.0 * i as f32, 74.0, 108.0),
                ("p2_tone", i),
                name,
                "",
                ButtonStyle {
                    primary: tone == chosen,
                    size: 13.0,
                    ..Default::default()
                },
            )
            .clicked()
            {
                duet::set_tone(&mut st.config, tone);
                st.save_config();
            }
        }
        let plays_song = self.plays_song(&st.config);
        let plays = self.plays(&st.config);
        let plays_amp = plays == Tone::Amp;
        label(if plays_amp { "P2 amp" } else { "Now" }, 127.0);
        if let Some(words) = match plays {
            Tone::Mine => Some("Player 2's own rig from the amp room"),
            Tone::AsIs => Some("The input as it comes in"),
            _ => None,
        } {
            txt(
                p,
                words,
                pos2(x + 94.0, y + 127.0),
                14.0,
                th.text,
                700,
                Align2::LEFT_CENTER,
                Some(450.0),
            );
        }
        if plays_song
            && let Some(s) = &self.song
            && let Some(tone) = s.tones.get(self.song_tone)
        {
            txt(
                p,
                &format!(
                    "{}  ·  song tone {} of {}",
                    tone.label,
                    self.song_tone + 1,
                    s.tones.len()
                ),
                pos2(x + 94.0, y + 127.0),
                14.0,
                th.text,
                700,
                Align2::LEFT_CENTER,
                Some(450.0),
            );
        }
        let old = self.amp;
        for (i, preset) in Preset::ALL.into_iter().enumerate() {
            if !plays_amp {
                break;
            }
            if button(
                ui,
                key(94.0 + 91.0 * i as f32, 111.0, 86.0),
                ("p2_preset", i),
                preset.label(),
                "",
                ButtonStyle {
                    primary: preset == self.amp.preset,
                    size: 13.0,
                    ..Default::default()
                },
            )
            .clicked()
            {
                self.amp.preset = preset;
                self.amp.params = preset.params();
            }
        }
        if button(
            ui,
            key(0.0, 152.0, 112.0),
            "p2_mute",
            if self.amp.on { "On" } else { "Muted" },
            "M",
            ButtonStyle::active(self.amp.on),
        )
        .clicked()
        {
            self.amp.on = !self.amp.on;
        }
        let mut pan = duet::pan(&st.config, true);
        let params = &mut self.amp.params;
        for (i, (name, v, min, max)) in [
            ("Pan", &mut pan, -1.0, 1.0),
            ("Drive", &mut params.drive, 0.0, 40.0),
            ("Bass", &mut params.bass, -12.0, 12.0),
            ("Mid", &mut params.mid, -12.0, 12.0),
            ("Treble", &mut params.treble, -12.0, 12.0),
        ]
        .into_iter()
        .enumerate()
        .take(if plays_amp { 5 } else { 1 })
        // (a rig has its own knobs: the pan stays)
        {
            let hit = key(126.0 + 85.0 * i as f32, 167.0, 78.0);
            let response = widgets::interact(ui, hit, ("p2_amp", i), Sense::click_and_drag());
            let groove = Rect::from_center_size(hit.center(), vec2(65.0, 5.0));
            if let Some(pos) = response.interact_pointer_pos() {
                let u = ((pos.x - groove.left()) / groove.width()).clamp(0.0, 1.0);
                *v = if i == 0 {
                    let p = 2.0 * u - 1.0;
                    if p.abs() < 0.05 { 0.0 } else { p }
                } else {
                    (min + u * (max - min)).round()
                };
            }
            let value = if i == 0 {
                if response.double_clicked() {
                    *v = 0.0;
                }
                duet::pan_label(*v)
            } else {
                format!("{v:.0}")
            };
            txt(
                p,
                &format!("{name} {value}"),
                pos2(hit.center().x, y + 156.0),
                12.0,
                th.text,
                700,
                Align2::CENTER_CENTER,
                None,
            );
            widgets::slider(
                p,
                groove,
                (*v - min) / (max - min),
                (min < 0.0).then_some(0.5),
                12.0,
                response.hovered() || response.dragged(),
                None,
            );
        }
        if pan != duet::pan(&st.config, true) {
            duet::set_pan(st, true, pan);
        }
        if old != self.amp {
            self.amp.save(&mut st.config);
        }
        let hint = if self.error.is_some() {
            self.message()
        } else if from_song && self.making.is_some() {
            "Loading the song's tones…"
        } else if from_song && self.song.is_none() {
            "The song has no tones for this part, so P2's own sound plays."
        } else {
            "Click P2 input to choose a device. Muting the amp keeps scoring active."
        };
        txt(
            p,
            hint,
            pos2(x, y + 214.0),
            14.0,
            th.text_2,
            600,
            Align2::LEFT_CENTER,
            Some(434.0),
        );
        let leave = ButtonStyle {
            size: 13.0,
            ..Default::default()
        };
        if button(ui, key(444.0, 198.0, 100.0), "p2_leave", "Leave song", "", leave).clicked() {
            self.leaves = true;
        }
    }
}

/// Player 2's guitar outside a song, as Player 1's is heard there. A song's duet has a rig of its own, so this one
/// closes its input while a song is open (but for the amp room opened over one, when it's Player 2's).
#[derive(Default)]
pub struct MenuGuitar(Option<Rig>);

impl MenuGuitar {
    /// Every frame; `room` is what Player 2's amp room plays. None: they're off, and their input is closed.
    pub fn update(
        &mut self,
        st: &AppState,
        engine: Option<&Engine>,
        song_open: bool,
        room: Option<ToneSpec>,
    ) -> Option<MenuStatus> {
        let wanted = duet::enabled(&st.config) && (!song_open || room.is_some());
        let Some(engine) = engine.filter(|_| wanted) else {
            self.0 = None;
            return None;
        };
        let rig = self
            .0
            .get_or_insert_with(|| Rig::new(st, &Arrangement::default()));
        rig.room = room;
        rig.update(st, engine, false);
        if let Some(c) = &mut rig.capture {
            c.onsets().for_each(drop); // (nothing is scored here)
        }
        let note = if rig.route.is_none() {
            Some("Nothing to hear: no input for Player 2 is chosen or connected.".to_owned())
        } else {
            rig.capture.is_none().then(|| rig.message().to_owned())
        };
        Some(MenuStatus {
            level: rig.capture.as_ref().map(|c| c.level()),
            note,
        })
    }

    pub fn heard(&self) -> Option<Heard> {
        self.0.as_ref()?.heard()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrs_audio::backend::{Backend, DeviceId};
    use qrs_audio::devices::rank::rank_inputs;

    #[test]
    fn small_window_audio_controls_choose_mute_and_remember_a_rig() {
        use eframe::egui;
        let mut h = crate::player::scenarios::H::new();
        let ctx = h.st.ctx.clone();
        qrs_ui::text::install(&ctx);
        let mut rig = Rig::new(&h.st, &Arrangement::new("Lead"));
        let mut device = qrs_audio::backend::null::enumerate().remove(0);
        device.name = "Real Tone Cable".into();
        device.id = DeviceId {
            backend: Backend::Wasapi,
            id: "cable".into(),
        };
        rig.inputs = Inputs::new(&rank_inputs(&[device.clone()], None), None, 0);
        let well = Rect::from_min_size(pos2(0.0, 76.0), vec2(640.0, 284.0));
        let click = |rig: &mut Rig, st: &mut AppState, x, y| {
            let pos = pos2(x, y);
            let pointer = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            for events in [
                vec![],
                vec![egui::Event::PointerMoved(pos)],
                vec![pointer(true)],
                vec![pointer(false)],
            ] {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_max(pos2(0.0, 0.0), well.max)),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| rig.draw(ui, well, st))
                    .textures_delta
                    .clear();
            }
        };
        click(&mut rig, &mut h.st, 230.0, 159.0); // P2 input
        click(&mut rig, &mut h.st, 230.0, 159.0); // cable
        click(&mut rig, &mut h.st, 368.0, 233.0); // Lead
        click(&mut rig, &mut h.st, 100.0, 274.0); // mute
        let saved = Rig::new(&h.st, &Arrangement::new("Lead"));
        assert_eq!(saved.route.unwrap().device, device.id);
        assert_eq!(saved.amp.preset, Preset::Lead);
        assert!(!saved.amp.on);
        // the song's tones are the default; the choice is kept, and the amp with it
        assert_eq!(duet::tone(&h.st.config), Tone::Song);
        click(&mut rig, &mut h.st, 293.0, 196.0); // My amp
        assert_eq!(duet::tone(&h.st.config), Tone::Amp);
        assert_eq!(
            duet::tone(&qrs_library::Config::load(h.st.data.config())),
            Tone::Amp
        );
        click(&mut rig, &mut h.st, 156.0, 196.0); // Song's tone
        assert_eq!(
            duet::tone(&qrs_library::Config::load(h.st.data.config())),
            Tone::Song
        );
        assert!(Amp::load(&h.st.config).unwrap() == saved.amp);
    }

    /// Waits for the song's tones, then follows `pos`.
    fn at(rig: &mut Rig, pos: f64) -> usize {
        let start = Instant::now();
        rig.follow(pos);
        while rig.making.is_some() {
            assert!(start.elapsed().as_secs() < 10);
            std::thread::sleep(Duration::from_millis(2));
            rig.follow(pos);
        }
        rig.song_tone
    }

    #[test]
    fn an_old_config_gets_the_songs_tones_and_keeps_its_amp_and_mute() {
        let mut h = crate::player::scenarios::H::new();
        let mut params = Preset::Crunch.params();
        params.drive = 11.0;
        let old = Amp {
            preset: Preset::Crunch,
            params,
            on: false,
        };
        old.save(&mut h.st.config);
        let mut rig = Rig::new(&h.st, &crate::pedalboard::tests::toned("Lead"));
        assert_eq!(duet::tone(&h.st.config), Tone::Song);
        assert_eq!(
            rig.tone(&h.st.config),
            None,
            "nothing is sent while they are made"
        );
        at(&mut rig, 0.0);
        assert!(matches!(rig.tone(&h.st.config), Some(ToneSpec::Board { .. })));
        assert!(rig.muted());
        duet::set_tone(&mut h.st.config, Tone::Amp);
        assert_eq!(rig.tone(&h.st.config), Some(ToneSpec::Custom { params }));
        assert!(rig.muted() && Amp::load(&h.st.config).unwrap() == old);
    }

    #[test]
    fn both_tones_changing_at_once_change_one_after_the_other() {
        let h = crate::player::scenarios::H::new();
        let mut rig = Rig::new(&h.st, &Arrangement::new("Lead"));
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let one = |preset| ToneSpec::Preset { preset };
        assert!(!rig.hold(at(0), one(Preset::Clean), false));
        assert!(
            !rig.hold(at(500), one(Preset::Clean), true),
            "P2's alone goes at once"
        );
        assert!(!rig.hold(at(516), one(Preset::Clean), false));
        assert!(rig.hold(at(1000), one(Preset::Lead), true));
        assert!(rig.hold(at(1050), one(Preset::Lead), true));
        assert!(!rig.hold(at(1066), one(Preset::Lead), true));
        assert!(!rig.hold(at(1080), one(Preset::Lead), false));
        // P1 turning a knob in every frame doesn't hold P2's back for good
        let mut waited = 0;
        while rig.hold(
            at(2000 + waited),
            one(Preset::ALL[(waited / 16 % 2) as usize]),
            true,
        ) {
            waited += 16;
        }
        assert!((100..140).contains(&waited), "{waited}");
    }

    #[test]
    fn the_menus_play_player_two_while_they_are_on_and_no_song_is_open() {
        let mut h = crate::player::scenarios::H::new();
        let engine = h.p.engine().unwrap().clone();
        let params = Preset::Crunch.params();
        let mut amp = Amp {
            preset: Preset::Crunch,
            params,
            on: true,
        };
        amp.save(&mut h.st.config);
        duet::set_tone(&mut h.st.config, Tone::Amp);
        let mut menu = MenuGuitar::default();
        h.st.config.remove(duet::ON_KEY);
        assert!(menu.update(&h.st, Some(&engine), false, None).is_none());
        h.st.config.set(duet::ON_KEY, true);
        let connect = |menu: &mut MenuGuitar, st: &AppState, song, room: Option<ToneSpec>| {
            let start = Instant::now();
            while (menu.update(st, Some(&engine), song, room.clone()).unwrap())
                .level
                .is_none()
            {
                assert!(start.elapsed().as_secs() < 3);
                std::thread::sleep(Duration::from_millis(5));
            }
            menu.update(st, Some(&engine), song, room);
        };
        let playing = |menu: &MenuGuitar| {
            let rig = menu.0.as_ref().unwrap();
            (rig.capture.as_ref().unwrap().tone().clone(), !rig.muted())
        };
        connect(&mut menu, &h.st, false, None);
        assert_eq!(playing(&menu), (ToneSpec::Custom { params }, true));
        assert!(menu.heard().is_some());
        // muted here as in a song
        amp.on = false;
        amp.save(&mut h.st.config);
        menu.update(&h.st, Some(&engine), false, None);
        assert!(!playing(&menu).1);
        // as is: the dry input, heard
        amp.on = true;
        amp.save(&mut h.st.config);
        duet::set_tone(&mut h.st.config, Tone::AsIs);
        menu.update(&h.st, Some(&engine), false, None);
        assert_eq!(playing(&menu), (ToneSpec::AsIs, true));
        // a song takes the input over, but for their amp room over it
        assert!(menu.update(&h.st, Some(&engine), true, None).is_none());
        assert!(menu.0.is_none());
        let room = ToneSpec::Board {
            board: qrs_audio::board::presets().swap_remove(1).1,
        };
        connect(&mut menu, &h.st, true, Some(room.clone()));
        assert_eq!(playing(&menu).0, room);
        // turned off: the input is closed, not just turned down
        h.st.config.set(duet::ON_KEY, false);
        assert!(menu.update(&h.st, Some(&engine), false, None).is_none());
        assert!(menu.0.is_none());
        // view only: nothing opens, and Settings says why
        h.st.config.set(duet::ON_KEY, true);
        Selection::ViewOnly.save(&mut h.st.config, &Inputs::default());
        let status = menu.update(&h.st, Some(&engine), false, None).unwrap();
        assert!(status.level.is_none() && status.note.is_some());
        assert!(menu.0.as_ref().unwrap().pending.is_none());
    }

    #[test]
    fn their_own_rig_plays_when_chosen_and_where_a_song_has_no_tones() {
        let mut h = crate::player::scenarios::H::new();
        let mut rig = Rig::new(&h.st, &Arrangement::new("Lead"));
        let is_board = |t: Option<ToneSpec>| matches!(t, Some(ToneSpec::Board { .. }));
        assert!(!is_board(rig.tone(&h.st.config)), "the amp until they have a rig");
        let mine = qrs_audio::board::presets().swap_remove(2).1;
        h.st.config.set(BOARD_KEY, mine.to_json());
        assert!(is_board(rig.tone(&h.st.config)));
        duet::set_tone(&mut h.st.config, Tone::Amp);
        assert!(!is_board(rig.tone(&h.st.config)));
        duet::set_tone(&mut h.st.config, Tone::Mine);
        let one = rig.tone(&h.st.config);
        assert_eq!(one, rig.tone(&h.st.config), "the same tone, frame after frame");
        assert!(h.st.config.get("tone_board").is_none(), "Player 1's stays theirs");
    }

    #[test]
    fn a_part_without_tones_plays_the_amp() {
        let h = crate::player::scenarios::H::new();
        let mut rig = Rig::new(&h.st, &Arrangement::new("Lead"));
        assert_eq!(at(&mut rig, 12.0), 0);
        assert!(!rig.plays_song(&h.st.config));
        let params = Preset::Clean.params();
        assert_eq!(rig.tone(&h.st.config), Some(ToneSpec::Custom { params }));
    }
}
