//! Both Settings and the duet window use the same available inputs and saved choice.
use qrs_audio::InputRoute;
use qrs_audio::backend::{Backend, DeviceId};
use qrs_audio::devices::rank::{InputKind, RankedInput};
use qrs_audio::tone::{Preset, ToneParams};
use qrs_library::Config;

pub const INPUT_KEY: &str = "player2_input";

pub const VOL_KEY: &str = "player2_volume";
pub const PAN_KEY: &str = "guitar_pan";
pub const SECOND_PAN_KEY: &str = "player2_pan";

/// Older versions kept volume inside the amp. Keep its exact gain on upgrade.
pub fn migrate_volume(cfg: &mut Config) {
    if let Some(mut amp) = cfg.get("player2_amp").cloned()
        && let Some(volume) = amp.as_object_mut().and_then(|o| o.remove("volume"))
    {
        if cfg.get(VOL_KEY).is_none() && volume.is_number() {
            cfg.set(VOL_KEY, volume);
        }
        cfg.set("player2_amp", amp);
    }
}

pub fn volume(cfg: &Config) -> f32 {
    cfg.f64(VOL_KEY, 0.6).clamp(0.0, 2.0) as f32
}

pub fn pan(cfg: &Config, second: bool) -> f32 {
    cfg.f64(if second { SECOND_PAN_KEY } else { PAN_KEY }, 0.0)
        .clamp(-1.0, 1.0) as f32
}

/// Player 1's place between the speakers now: their own wherever both can play, in the menus as in a duet, and the
/// middle in a song they play alone. `song`: whether the open one is a duet (None: no song is open).
pub fn first_pan(cfg: &Config, song: Option<bool>) -> f32 {
    if song.unwrap_or_else(|| enabled(cfg)) {
        pan(cfg, false)
    } else {
        0.0
    }
}

pub fn pan_label(pan: f32) -> String {
    let n = (pan * 100.0).round() as i32;
    match n {
        0 => "C".to_string(),
        n if n < 0 => format!("L{}", -n),
        n => format!("R{n}"),
    }
}

pub fn set_pan(st: &mut crate::state::AppState, second: bool, value: f32) {
    let pan = (value.clamp(-1.0, 1.0) * 100.0).round() / 100.0;
    st.config.set(if second { SECOND_PAN_KEY } else { PAN_KEY }, pan);
}

/// The other player's pan as far to the other side as this one's.
pub fn mirror_pan(st: &mut crate::state::AppState, second: bool) {
    set_pan(st, !second, 0.0 - pan(&st.config, second));
}

/// Player 2 altogether: off (as it is until chosen), their input stays closed, in songs and in the menus, and the
/// controls that bring a second player in are put away.
pub const ON_KEY: &str = "player2_on";

pub fn enabled(cfg: &Config) -> bool {
    cfg.bool(ON_KEY, false)
}

/// Their page in Settings.
pub const PAGE: &str = "players";

/// Player 2's guitar outside a song, for Settings (None while they're off or a song is open).
pub struct MenuStatus {
    pub level: Option<f32>,
    /// Why it isn't heard.
    pub note: Option<String>,
}

/// Player 2's input as the amp room shows it.
#[derive(Clone)]
pub struct Heard {
    pub ear: qrs_audio::rt::second::SecondEar,
    /// The input's id (its calibration's key) and name.
    pub input: (String, String),
}

/// What Player 2 plays through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// The song's tones; where there are none, their own sound (`own_board`, else the amp).
    Song,
    /// The built-in amp (its preset and knobs: `Amp`).
    Amp,
    /// Their rig from the amp room.
    Mine,
    /// The input as it comes in.
    AsIs,
}

const TONE_KEY: &str = "player2_tone";

pub fn tone(cfg: &Config) -> Tone {
    match cfg.str(TONE_KEY, "song").as_str() {
        "amp" => Tone::Amp,
        "mine" => Tone::Mine,
        "as is" => Tone::AsIs,
        _ => Tone::Song,
    }
}

/// The amp's own settings, its mute included, stay as they are.
pub fn set_tone(cfg: &mut Config, tone: Tone) {
    let v = match tone {
        Tone::Song => "song",
        Tone::Amp => "amp",
        Tone::Mine => "mine",
        Tone::AsIs => "as is",
    };
    cfg.set(TONE_KEY, v);
}

/// The tone as Settings \u{203a} Tone names it (Player 1's names).
pub fn tone_choice(cfg: &Config) -> &'static str {
    match tone(cfg) {
        Tone::Song => "song",
        Tone::Mine => "mine",
        Tone::AsIs => "as is",
        Tone::Amp => {
            let preset = Amp::load(cfg).map_or(Preset::Clean, |a| a.preset);
            crate::tones::name_of(&qrs_audio::tone::ToneSpec::Preset { preset })
        }
    }
}

/// Choose a tone by that name.
pub fn choose_tone(st: &mut crate::state::AppState, name: &str) {
    use qrs_audio::tone::ToneSpec;
    let t = match name {
        "song" => Tone::Song,
        "mine" => Tone::Mine,
        "as is" => Tone::AsIs,
        _ => {
            let ToneSpec::Preset { preset } = crate::tones::spec_of(name, ToneParams::default()) else {
                return;
            };
            let mut amp = amp_now(st);
            amp.preset = preset;
            amp.params = preset.params();
            amp.save(&mut st.config);
            Tone::Amp
        }
    };
    set_tone(&mut st.config, t);
}

/// The config.json keys of Player 2's own rig and of their amp room, as `tone_board` and `room` are Player 1's. The
/// sounds saved by name are shared.
pub const BOARD_KEY: &str = "player2_board";

/// Their own rig (`pedalboard::my_board` is Player 1's).
pub fn board(cfg: &Config) -> qrs_audio::board::Board {
    let mut cfg = cfg.clone();
    cfg.second = true;
    crate::pedalboard::my_board(&cfg)
}

/// The tone outside songs by its name in `tones`: their rig, unless they play through something else.
pub fn outside(cfg: &Config) -> &'static str {
    match tone_choice(cfg) {
        "song" | "mine" => "board",
        name => name,
    }
}

/// The amp as it is, or as it starts: heard at once from a guitar input, muted on a microphone or an unknown one.
pub fn amp_now(st: &crate::state::AppState) -> Amp {
    Amp::load(&st.config).unwrap_or_else(|| {
        let inputs = Inputs::of(st);
        let kind = route_kind(&Selection::load(&st.config), &inputs);
        Amp {
            preset: Preset::Clean,
            params: Preset::Clean.params(),
            on: kind.is_some_and(starts_heard),
        }
    })
}

fn route_kind(sel: &Selection, inputs: &Inputs) -> Option<InputKind> {
    Some(inputs.source(&sel.resolve(inputs)?)?.kind)
}

pub fn starts_heard(kind: InputKind) -> bool {
    matches!(kind, InputKind::RealToneCable | InputKind::Interface)
}

/// Player 2's input: its id (its calibration's key) and name.
pub fn current_input(st: &crate::state::AppState) -> Option<(String, String)> {
    let inputs = Inputs::of(st);
    let route = Selection::load(&st.config).resolve(&inputs)?;
    let name = inputs.source(&route)?.name.clone();
    Some((input_id(&route.device), name))
}

/// What's plugged into it.
pub fn instrument(st: &crate::state::AppState) -> qrs_analysis::instrument::Instrument {
    let id = current_input(st).map_or(String::new(), |i| i.0);
    crate::calibrate::load(&st.config, &id).instrument
}

/// Hear their guitar or not, and what to say of it.
pub fn toggle_heard(st: &mut crate::state::AppState) -> String {
    let mut amp = amp_now(st);
    amp.on = !amp.on;
    amp.save(&mut st.config);
    st.save_config();
    let on = if amp.on { "on" } else { "off" };
    format!("Player 2's sound {on}")
}

/// A device's key in the calibrations (`input_cal`).
pub fn input_id(d: &DeviceId) -> String {
    format!("{:?}:{}", d.backend, d.id)
}

pub const VIEW_KEY: &str = "player2_highway";
/// The song's words on Player 2's side: over their highway, under their tab.
pub const LYRICS_KEY: &str = "player2_lyrics";
pub const LAYOUT_KEY: &str = "player2_layout";
/// Whose shapes their Shapes panel shows, RS's or quickRS's (unset: as Player 1's).
pub const SHAPES_KEY: &str = "player2_shapes_source";

/// Player 2's own highway and tab sizes. One that isn't set follows Player 1's.
pub const HW_SPEED_KEY: &str = "player2_hw_speed";
pub const HW_SIZE_KEY: &str = "player2_hw_size";
pub const HW_CAMERA_KEY: &str = "player2_hw_camera";
/// Low E at the bottom of Player 2's highway. Not set: as Player 1's is when the duet starts.
pub const HW_INVERT_KEY: &str = "player2_hw_invert";
pub const TAB_WIDTH_KEY: &str = "player2_tab_width";
pub const TAB_HEIGHT_KEY: &str = "player2_tab_height";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Windows,
    Stacked,
    SideBySide,
}

impl Layout {
    pub const ALL: [Self; 3] = [Self::Windows, Self::Stacked, Self::SideBySide];

    pub fn load(cfg: &Config) -> Self {
        match cfg.get(LAYOUT_KEY).and_then(|v| v.as_str()) {
            Some("stacked") => Self::Stacked,
            Some("side") => Self::SideBySide,
            _ => Self::Windows,
        }
    }

    pub fn save(self, st: &mut crate::state::AppState) {
        match self {
            Self::Windows => {
                st.config.remove(LAYOUT_KEY);
            }
            Self::Stacked => st.config.set(LAYOUT_KEY, "stacked"),
            Self::SideBySide => st.config.set(LAYOUT_KEY, "side"),
        }
        st.save_config();
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Windows => "Two windows",
            Self::Stacked => "Stacked",
            Self::SideBySide => "Side by side",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Windows => Self::Stacked,
            Self::Stacked => Self::SideBySide,
            Self::SideBySide => Self::Windows,
        }
    }
}

pub struct Source {
    pub id: DeviceId,
    pub name: String,
    pub kind: InputKind,
    pub channels: Vec<i32>,
}

#[derive(Default)]
pub struct Inputs {
    pub devices: Vec<Source>,
    pub first: Option<InputRoute>,
    pub count: i32,
}

impl Inputs {
    /// As the devices are now.
    pub fn of(st: &crate::state::AppState) -> Self {
        let Some(a) = &st.audio else {
            return Self::default();
        };
        let status = a.engine.status();
        let count = status.input.map_or(0, |i| i32::from(i.channels));
        Self::new(&a.ranked_inputs(), status.route.input, count)
    }

    pub fn new(ranked: &[RankedInput], first: Option<InputRoute>, count: i32) -> Self {
        // The system alias and the actual Windows endpoint can refer to the same cable.
        let default_in_use = first
            .as_ref()
            .is_some_and(|f| f.device.backend == Backend::System && f.device.id == "default-in");
        let mut devices = Vec::new();
        for r in ranked {
            let d = &r.device;
            let shared = first.as_ref().filter(|f| f.device == d.id);
            if shared.is_none()
                && ((default_in_use && d.is_default_input)
                    || d.id.backend == Backend::Asio
                    || matches!(
                        r.kind,
                        InputKind::SystemDefault | InputKind::Test | InputKind::Virtual
                    ))
            {
                continue;
            }
            let name = crate::devstatus::input_label(d, ranked);
            let n = if shared.is_some() {
                count
            } else {
                i32::from(d.input_channels)
            };
            devices.push(Source {
                id: d.id.clone(),
                name,
                kind: r.kind,
                channels: (0..n)
                    .filter(|&ch| shared.is_none_or(|f| f.channel >= 0 && ch != f.channel))
                    .collect(),
            });
        }
        // The active stream may predate the most recent enumeration.
        if let Some(f) = &first
            && !devices.iter().any(|d| d.id == f.device)
        {
            devices.push(Source {
                id: f.device.clone(),
                name: "Player 1 interface".into(),
                kind: InputKind::Other,
                channels: (0..count)
                    .filter(|&ch| f.channel >= 0 && ch != f.channel)
                    .collect(),
            });
        }
        Self {
            devices,
            first,
            count,
        }
    }

    pub fn source(&self, route: &InputRoute) -> Option<&Source> {
        self.devices.iter().find(|d| d.id == route.device)
    }

    pub fn auto(&self) -> Option<InputRoute> {
        let f = self.first.as_ref()?;
        let separate = self
            .devices
            .iter()
            .find(|d| d.id != f.device && d.kind == InputKind::RealToneCable && !d.channels.is_empty());
        let d = separate.or_else(|| self.source(f))?;
        Some(InputRoute {
            device: d.id.clone(),
            channel: *d.channels.first()?,
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, PartialEq)]
pub struct Amp {
    pub preset: Preset,
    pub params: ToneParams,
    pub on: bool,
}

impl Amp {
    pub fn load(cfg: &Config) -> Option<Self> {
        cfg.get("player2_amp")
            .and_then(|v| serde::Deserialize::deserialize(v).ok())
    }

    pub fn save(self, cfg: &mut Config) {
        cfg.set("player2_amp", serde_json::json!(self));
    }
}

/// Preserve the original config format. An absent key means automatic, null means view only.
#[derive(Clone, Debug, PartialEq)]
pub enum Selection {
    Automatic,
    Device(InputRoute),
    ViewOnly,
}

impl Selection {
    pub fn load(cfg: &Config) -> Self {
        match cfg.get(INPUT_KEY) {
            None => Self::Automatic,
            Some(v) => serde::Deserialize::deserialize(v)
                .map(Self::Device)
                .unwrap_or(Self::ViewOnly),
        }
    }

    pub fn save(&self, cfg: &mut Config, inputs: &Inputs) {
        match self {
            Self::Automatic => {
                cfg.remove(INPUT_KEY);
            }
            Self::ViewOnly => cfg.set(INPUT_KEY, serde_json::Value::Null),
            Self::Device(route) => {
                if let Some(d) = inputs.source(route)
                    && matches!(d.kind, InputKind::Microphone | InputKind::Other)
                    && let Some(mut amp) = Amp::load(cfg)
                {
                    amp.on = false;
                    amp.save(cfg);
                }
                cfg.set(INPUT_KEY, serde_json::json!(route));
            }
        }
    }

    pub fn resolve(&self, inputs: &Inputs) -> Option<InputRoute> {
        match self {
            Self::Automatic => inputs.auto(),
            Self::Device(route) => Some(route.clone()),
            Self::ViewOnly => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrs_audio::devices::rank::rank_inputs;

    #[test]
    fn player_one_is_at_their_pan_in_the_menus_and_a_duet_and_in_the_middle_alone() {
        let mut cfg = Config::default();
        cfg.set(PAN_KEY, -0.4);
        assert_eq!(first_pan(&cfg, None), 0.0, "Player 2 is off");
        cfg.set(ON_KEY, true);
        assert_eq!(first_pan(&cfg, None), -0.4);
        assert_eq!(first_pan(&cfg, Some(true)), -0.4);
        assert_eq!(first_pan(&cfg, Some(false)), 0.0);
    }

    #[test]
    fn each_player_has_a_room_and_a_rig_of_their_own() {
        use crate::room::RoomView;
        let ctx = eframe::egui::Context::default();
        qrs_ui::text::install(&ctx);
        let dir = tempfile::tempdir().unwrap();
        let mut st = crate::state::AppState::for_test(&ctx, dir.path().to_owned(), Default::default());
        let ones = crate::pedalboard::my_board(&st.config);
        crate::pedalboard::set_my_board(&mut st.config, &ones);
        let kept = st.config.get("tone_board").cloned();
        let twos = qrs_audio::board::Board {
            level_db: -7.0,
            ..ones.clone()
        };
        st.config.set(BOARD_KEY, twos.to_json());
        let mut r = RoomView::open_second(&mut st);
        assert!(r.second() && !st.config.second);
        let same = |b: &qrs_audio::board::Board| crate::room::rigs::same_sound(b, &twos);
        let plays = r.second_tone();
        assert!(matches!(plays, Some(qrs_audio::tone::ToneSpec::Board { board }) if same(&board)));
        r.leave(&mut st);
        assert_eq!(st.config.get("tone_board").cloned(), kept);
        assert!(same(&board(&st.config)));
        let r = RoomView::open(&mut st);
        assert!(!r.second() && r.second_tone().is_none());
    }

    #[test]
    fn identical_cable_names_keep_separate_routes_and_stable_labels() {
        let mut a = qrs_audio::backend::null::enumerate().remove(0);
        a.id = DeviceId {
            backend: Backend::Wasapi,
            id: "A".into(),
        };
        a.name = "Real Tone Cable".into();
        a.input_channels = 1;
        let mut b = a.clone();
        b.id.id = "B".into();
        let first = InputRoute {
            device: a.id.clone(),
            channel: 0,
        };
        for devices in [[a.clone(), b.clone()], [b.clone(), a.clone()]] {
            let inputs = Inputs::new(&rank_inputs(&devices, None), Some(first.clone()), 1);
            let second = inputs.auto().unwrap();
            assert_eq!(second.device, b.id);
            assert!(inputs.source(&first).unwrap().channels.is_empty());
            assert!(inputs.source(&second).unwrap().name.starts_with("#2"));
        }
        a.is_default_input = true;
        b.is_default_input = false;
        let alias = InputRoute {
            device: DeviceId {
                backend: Backend::System,
                id: "default-in".into(),
            },
            channel: 0,
        };
        let ranked = rank_inputs(&[a, b.clone()], None);
        let inputs = Inputs::new(&ranked, Some(alias), 1);
        assert!(inputs.source(&first).is_none());
        assert_eq!(inputs.auto().unwrap().device, b.id);
        let inputs = Inputs::new(&[], Some(first.clone()), 3);
        assert_eq!(inputs.source(&first).unwrap().channels, [1, 2]);
        assert!(
            Inputs::new(&[], Some(InputRoute { channel: -1, ..first }), 2)
                .auto()
                .is_none()
        );
    }
}
