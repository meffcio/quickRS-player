//! The second player's guitar: another channel of the first player's interface, or a cable of its own. It has its own
//! pluck detector, capture ring and rig, and joins the output beside the first guitar; nothing here touches the first
//! player's.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use super::input::{InputSide, clean};
use super::onset::{Onset, OnsetDetector};
use super::output::{Cushion, GUITAR_LIMIT_ATTACK_MS, GUITAR_LIMIT_DB};
use super::{CaptureRing, LinearResampler, PeakMeter, Ramp, Shared, ToneProcessor, Trash, discard};
use crate::board::nam;
use crate::clock::{AtomicF32, SongClock};
use crate::tone::{ToneParams, ToneSpec, make_tone};

/// One independent detector and DC blocker per instrument. Both see the same block clock.
struct Guitar {
    onsets: rtrb::Producer<Onset>,
    detector: OnsetDetector,
    level: f32,
    peak: PeakMeter,
    mono: Vec<f32>,
    /// The DC blocker: its coefficient and the last input and output (a one-pole high-pass at 5 Hz, below a
    /// bass's low B at 31 Hz: an interface's offset doesn't skew the meters, the pluck threshold or the monitor).
    dc_r: f32,
    dc_x1: f32,
    dc_y1: f32,
}

impl Guitar {
    fn new(rate: u32, cap: usize, onsets: rtrb::Producer<Onset>, floor: f32, bass: bool) -> Self {
        let mut detector = OnsetDetector::new(rate);
        detector.min_energy = floor;
        detector.bass = bass;
        Self {
            onsets,
            detector,
            level: 0.0,
            peak: PeakMeter::default(),
            mono: vec![0.0; cap],
            dc_r: 1.0 - 2.0 * std::f32::consts::PI * 5.0 / rate.max(1) as f32,
            dc_x1: 0.0,
            dc_y1: 0.0,
        }
    }

    fn process(&mut self, frames: usize, capture: &CaptureRing, base_ns: f64, clock: SongClock) {
        let (r, mut x1, mut y1) = (self.dc_r, self.dc_x1, self.dc_y1);
        for s in &mut self.mono[..frames] {
            let y = *s - x1 + r * y1;
            x1 = *s;
            // (flush denormals as the output decays to nothing)
            y1 = if y.abs() < 1e-20 { 0.0 } else { y };
            *s = y1;
        }
        self.dc_x1 = x1;
        self.dc_y1 = y1;
        let x = &self.mono[..frames];

        // record, meter, find plucks
        let start_idx = capture.written();
        capture.write(x);
        let (mut sum, mut pk) = (0.0f32, 0.0f32);
        for s in x {
            sum += s * s;
            pk = pk.max(s.abs());
        }
        let rms = if frames > 0 {
            (sum / frames as f32).sqrt()
        } else {
            0.0
        };
        // (the ballistics of the first guitar's meters)
        let secs = frames as f32 / capture.rate().max(1) as f32;
        self.level += (rms - self.level) * (1.0 - (-secs / 0.045).exp());
        self.peak.feed(pk, secs, PeakMeter::fall(secs));

        let rate = capture.rate() as f64;
        let onsets = &mut self.onsets;
        self.detector.feed(x, start_idx, |idx, energy| {
            let wall = base_ns + (idx as f64 - start_idx as f64) / rate * 1e9;
            let wall = wall.max(0.0) as u64;
            let song_time = (clock.playing && clock.rate > 0.0).then(|| clock.at(wall));
            let _ = onsets.push(Onset {
                index: idx,
                wall_ns: wall,
                song_time,
                energy,
            });
        });
    }
}

pub(crate) struct SecondShared {
    capture: CaptureRing,
    level: AtomicF32,
    peak: AtomicF32,
    clips: AtomicU32,
    /// The guitar's peak after the tone.
    pub(crate) tone_peak: AtomicF32,
}

/// P2's input to look at (its meters and recording), apart from the handle that owns the connection.
#[derive(Clone)]
pub struct SecondEar(Arc<SecondShared>);

impl SecondEar {
    /// As `Engine::meters` gives P1's (before the input's trim; one channel).
    pub fn meters(&self) -> crate::engine::Meters {
        crate::engine::Meters {
            peak: self.0.peak.get(),
            level: self.0.level.get(),
            tone_peak: self.0.tone_peak.get(),
            clips: self.0.clips.load(Ordering::Relaxed),
            ..Default::default()
        }
    }

    pub fn capture(&self) -> &CaptureRing {
        &self.0.capture
    }
}

/// Standalone capture callbacks share the device backends, but only the primary
/// callback writes P1's ring, meters and rig. The other cable reads the same song clock.
pub enum CaptureSide {
    Main(Box<InputSide>),
    Second {
        input: Box<SecondInput>,
        shared: Arc<Shared>,
        latency: f64,
    },
}

impl CaptureSide {
    pub fn note_dropout(&self) {
        match self {
            Self::Main(side) => side.note_dropout(),
            Self::Second { shared, .. } => {
                shared.dropouts.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn process(&mut self, data: &[f32], channels: usize, capture_ns: u64) {
        match self {
            Self::Main(side) => side.process(data, channels, capture_ns),
            Self::Second {
                input,
                shared,
                latency,
            } => {
                if input.channel >= channels || input.guitar.onsets.is_abandoned() {
                    return;
                }
                let cap = input.guitar.mono.len();
                let dt = 1e9 / input.shared.capture.rate() as f64;
                let base = capture_ns as f64 - *latency * 1e9;
                let clock = shared.clock.load();
                for (i, chunk) in data.chunks(cap * channels).enumerate() {
                    input.process(chunk, channels, base + (i * cap) as f64 * dt, clock);
                }
            }
        }
    }
}

/// P2's independent detector and monitor feed, used on either the main interface or a second cable.
pub struct SecondInput {
    channel: usize,
    shared: Arc<SecondShared>,
    guitar: Guitar,
    send: rtrb::Producer<f32>,
    resampler: LinearResampler,
    resampled: Vec<f32>,
}

/// Dropping this handle disconnects the tap on the next audio block.
pub struct SecondCapture {
    shared: Arc<SecondShared>,
    rx: rtrb::Consumer<Onset>,
    commands: rtrb::Producer<SecondCmd>,
    last_amp: Option<SecondAmp>,
    /// The tone last sent (`AsIs`: none yet), and the captures registry's generation it was built at.
    tone: ToneSpec,
    files_gen: u64,
    /// The rate the monitor runs at (the output's): tones are built for it.
    monitor_rate: u32,
    pub(crate) lifetime: Arc<()>,
    pub latency: f64,
}

impl SecondCapture {
    pub fn connected(&self) -> bool {
        !self.rx.is_abandoned() && !self.commands.is_abandoned()
    }

    /// Retried next frame if the output callback hasn't picked up earlier changes yet.
    pub fn set_amp(&mut self, amp: SecondAmp) {
        if self.last_amp != Some(amp) && self.commands.push(SecondCmd::Amp(amp)).is_ok() {
            self.last_amp = Some(amp);
        }
    }

    /// Switch P2's tone, as `Engine::set_tone` does P1's: built here, never on the audio thread. False when the
    /// output callback hasn't picked up earlier changes yet (try again next frame).
    pub fn set_tone(&mut self, tone: &ToneSpec) -> bool {
        if self.tone == *tone {
            return true;
        }
        if self.commands.slots() == 0 {
            return false;
        }
        let generation = nam::generation();
        let mut steps = step(&self.tone, tone, self.monitor_rate);
        if steps.len() > self.commands.slots() {
            // (all of an edit or none of it: a whole new tone is one command)
            steps = vec![ToneStep::Swap(make_tone(tone, self.monitor_rate))];
        }
        for s in steps {
            let _ = self.commands.push(SecondCmd::Tone(s));
        }
        self.tone = tone.clone();
        self.files_gen = generation;
        true
    }

    /// The tone last sent. `AsIs` until the first: the monitor would play the dry guitar, so leave it silent.
    pub fn tone(&self) -> &ToneSpec {
        &self.tone
    }

    /// `Engine::refresh_files` for P2's tone: captures registered since it was built go into it.
    pub fn refresh_files(&mut self) {
        let generation = nam::generation();
        if self.files_gen == generation {
            return;
        }
        let steps = file_steps(&self.tone, self.monitor_rate);
        if steps.len() <= self.commands.slots() {
            for s in steps {
                let _ = self.commands.push(SecondCmd::Tone(s));
            }
            self.files_gen = generation;
        }
    }

    pub fn capture(&self) -> &CaptureRing {
        &self.shared.capture
    }

    pub fn ear(&self) -> SecondEar {
        SecondEar(self.shared.clone())
    }

    pub fn level(&self) -> f32 {
        self.shared.level.get()
    }

    pub fn onsets(&mut self) -> impl Iterator<Item = Onset> + '_ {
        std::iter::from_fn(|| self.rx.pop().ok())
    }
}

impl SecondInput {
    pub(crate) fn pair(
        channel: usize,
        rate: u32,
        cap: usize,
        floor: f32,
        bass: bool,
        out_rate: u32,
        out_cap: usize,
        target: usize,
        latency: f64,
    ) -> (Box<Self>, SecondCapture, Box<SecondMonitor>) {
        let (tx, rx) = rtrb::RingBuffer::new(4096);
        let shared = Arc::new(SecondShared {
            capture: CaptureRing::new(18),
            level: AtomicF32::new(0.0),
            peak: AtomicF32::new(0.0),
            clips: AtomicU32::new(0),
            tone_peak: AtomicF32::new(0.0),
        });
        shared.capture.set_rate(rate);
        let (send, receive) = rtrb::RingBuffer::new((target + out_cap).max(32768));
        let (commands, changes) = rtrb::RingBuffer::new(256);
        let monitor = SecondMonitor::new(out_rate, receive, target, out_cap, changes, shared.clone());
        let tap = Box::new(Self {
            channel,
            shared: shared.clone(),
            guitar: Guitar::new(rate, cap, tx, floor, bass),
            send,
            resampler: LinearResampler::new(rate, out_rate),
            resampled: vec![0.0; (cap * out_rate as usize).div_ceil(rate as usize) + 2],
        });
        (
            tap,
            SecondCapture {
                shared,
                rx,
                commands,
                last_amp: None,
                tone: ToneSpec::AsIs,
                files_gen: 0,
                monitor_rate: out_rate,
                lifetime: Arc::new(()),
                latency,
            },
            monitor,
        )
    }

    /// Whether the first guitar's callback can go on feeding it: still wanted, on a channel of its own.
    pub(super) fn fits(&self, first: Option<usize>, channels: usize, frames: usize) -> bool {
        !self.guitar.onsets.is_abandoned()
            && first.is_some_and(|c| c != self.channel)
            && self.channel < channels
            && frames <= self.guitar.mono.len()
    }

    pub(super) fn process(&mut self, data: &[f32], channels: usize, base_ns: f64, clock: SongClock) {
        let frames = data.len() / channels;
        for (dst, frame) in self.guitar.mono[..frames]
            .iter_mut()
            .zip(data.chunks_exact(channels))
        {
            *dst = clean(frame[self.channel]);
        }
        // (the raw samples, before the DC blocker moves them, as P1's)
        if self.guitar.mono[..frames].iter().any(|s| s.abs() >= 0.999) {
            self.shared.clips.fetch_add(1, Ordering::Relaxed);
        }
        self.guitar.process(frames, &self.shared.capture, base_ns, clock);
        self.shared.level.set(self.guitar.level);
        self.shared.peak.set(self.guitar.peak.value);
        // Score at the input's native rate. Only the monitor travels at the output rate.
        let raw = &self.guitar.mono[..frames];
        let samples = if self.resampler.is_identity() {
            raw
        } else {
            let n = self.resampler.process(raw, &mut self.resampled);
            &self.resampled[..n]
        };
        let n = samples.len().min(self.send.slots());
        if let Ok(chunk) = self.send.write_chunk_uninit(n) {
            chunk.fill_from_iter(samples[..n].iter().copied());
        }
    }
}

/// One change to a running tone, made off the audio thread and applied on it.
pub(crate) enum ToneStep {
    /// Another tone, crossfaded in (None: as is).
    Swap(Option<Box<dyn ToneProcessor>>),
    /// New knob values for the running tone.
    Params(ToneParams),
    /// A change to the running pedalboard.
    Board(crate::board::BoardCmd),
}

/// What turns the running tone `old` into `new`. Moving a knob within the same kind of tone, or editing a board in
/// place, changes the running one (tails keep ringing). Builds what's new: call off the audio thread.
fn step(old: &ToneSpec, new: &ToneSpec, rate: u32) -> Vec<ToneStep> {
    if let (Some(a), Some(b)) = (old.board(), new.board())
        && let Some(cmds) = crate::board::diff(a, b, rate)
    {
        return cmds.into_iter().map(ToneStep::Board).collect();
    }
    vec![match (old.params().is_some(), new.params()) {
        (true, Some(p)) => ToneStep::Params(p),
        _ => ToneStep::Swap(make_tone(new, rate)),
    }]
}

/// A running board's capture and IR blocks built again, those whose files are registered now.
fn file_steps(tone: &ToneSpec, rate: u32) -> Vec<ToneStep> {
    let blocks = tone.board().map_or(&[][..], |b| &b.blocks);
    blocks
        .iter()
        .filter(|b| b.def().file && b.asset != 0)
        .filter(|b| crate::board::nam::is_registered(crate::board::effective_asset(b)))
        .map(|b| {
            ToneStep::Board(crate::board::BoardCmd::Replace {
                block: *b,
                pedal: crate::board::make_pedal(b, rate),
            })
        })
        // (two IR cabs together: lined up again, now they're loaded)
        .chain(
            tone.board()
                .map_or(vec![], |b| crate::board::pair_cmds(b, rate))
                .into_iter()
                .map(ToneStep::Board),
        )
        .collect()
}

/// The guitar's running tone: swapped with a crossfade, edited in place.
struct Rig {
    tone: Option<Box<dyn ToneProcessor>>,
    /// The tone being faded out after a swap (`Some(None)`: fading out from the dry guitar), and how far.
    fading: Option<Option<Box<dyn ToneProcessor>>>,
    fade_pos: usize,
    fade_len: usize,
    /// The fading tone's own copy of the block.
    faded: Vec<f32>,
}

impl Rig {
    /// `max` is the longest block it is given.
    fn new(rate: u32, max: usize, tone: Option<Box<dyn ToneProcessor>>) -> Rig {
        Rig {
            tone,
            fading: None,
            fade_pos: 0,
            fade_len: (rate as usize * 30 / 1000).max(1),
            faded: vec![0.0; max],
        }
    }

    /// A change made by `tone::step` (no allocation, nothing freed here).
    fn apply(&mut self, step: ToneStep, trash: &mut rtrb::Producer<Trash>) {
        match step {
            ToneStep::Swap(t) => {
                // crossfade from the old tone (or the dry guitar) over 30 ms; a swap during a fade drops the
                // tone that was already on its way out
                let old = std::mem::replace(&mut self.tone, t);
                if let Some(Some(gone)) = self.fading.replace(old) {
                    discard(trash, Trash::Tone(gone));
                }
                self.fade_pos = 0;
            }
            ToneStep::Board(c) => {
                let spare = match self.tone.as_mut() {
                    Some(t) => t.board(c),
                    None => c.into_pedal(),
                };
                if let Some(p) = spare {
                    discard(trash, Trash::Pedal(p));
                }
            }
            ToneStep::Params(p) => {
                if let Some(t) = self.tone.as_mut() {
                    t.set_params(&p);
                }
            }
        }
    }

    /// End a crossfade at once: nothing is heard, so there is nothing to fade from.
    fn cut(&mut self, trash: &mut rtrb::Producer<Trash>) {
        if let Some(Some(gone)) = self.fading.take() {
            discard(trash, Trash::Tone(gone));
        }
    }

    fn process(&mut self, x: &mut [f32], trash: &mut rtrb::Producer<Trash>) {
        let frames = x.len();
        if self.fading.is_some() {
            self.faded[..frames].copy_from_slice(x);
            if let Some(Some(old)) = self.fading.as_mut() {
                old.process(&mut self.faded[..frames]);
            }
        }
        if let Some(t) = self.tone.as_mut() {
            t.process(x);
            while let Some(p) = t.trash() {
                discard(trash, Trash::Pedal(p));
            }
        }
        if self.fading.is_some() {
            let len = self.fade_len as f32;
            for (i, (o, f)) in x.iter_mut().zip(&self.faded[..frames]).enumerate() {
                let w = ((self.fade_pos + i) as f32 / len).min(1.0);
                *o = *f + (*o - *f) * w;
            }
            self.fade_pos += frames;
            if self.fade_pos >= self.fade_len {
                self.cut(trash);
            }
        }
    }
}

/// Balance a mono guitar without changing its original level at the centre.
pub(super) fn balance(sample: f32, pan: f32) -> (f32, f32) {
    (sample * (1.0 - pan.max(0.0)), sample * (1.0 + pan.min(0.0)))
}

/// Controls of the independent second rig. Zero volume mutes only the monitor.
#[derive(Clone, Copy, PartialEq)]
pub struct SecondAmp {
    pub volume: f32,
    pub pan: f32,
    pub trim_db: f32,
}

/// What P2's handle sends the output callback.
pub(crate) enum SecondCmd {
    Amp(SecondAmp),
    Tone(ToneStep),
}

pub struct SecondMonitor {
    cushion: Cushion,
    commands: rtrb::Consumer<SecondCmd>,
    rig: Rig,
    rate: u32,
    volume: Ramp,
    pan: Ramp,
    /// Its peaks after its level, turned down as the first guitar's are.
    limit: crate::board::dsp::Limiter,
    trim: f32,
    samples: Vec<f32>,
    /// Its peak after the tone, metered.
    seen: Arc<SecondShared>,
    peak: PeakMeter,
}

impl SecondMonitor {
    pub(super) fn new(
        rate: u32,
        rx: rtrb::Consumer<f32>,
        target: usize,
        cap: usize,
        commands: rtrb::Consumer<SecondCmd>,
        seen: Arc<SecondShared>,
    ) -> Box<Self> {
        Box::new(Self {
            cushion: Cushion::new(rx, target, cap),
            commands,
            rig: Rig::new(rate, cap, None),
            rate,
            volume: Ramp::new(0.0),
            pan: Ramp::new(0.0),
            limit: crate::board::dsp::Limiter::with_threshold(
                rate as f32,
                GUITAR_LIMIT_DB,
                GUITAR_LIMIT_ATTACK_MS,
            ),
            trim: 1.0,
            samples: vec![0.0; cap],
            seen,
            peak: PeakMeter::default(),
        })
    }

    /// The window that owned it has gone.
    pub(super) fn gone(&self) -> bool {
        self.commands.is_abandoned() || self.cushion.rx.is_abandoned()
    }

    pub(super) fn mix(&mut self, mix: &mut [f32], shared: &Shared, trash: &mut rtrb::Producer<Trash>) {
        while let Ok(cmd) = self.commands.pop() {
            let s = match cmd {
                SecondCmd::Amp(s) => s,
                SecondCmd::Tone(step) => {
                    self.rig.apply(step, trash);
                    if self.volume.value == 0.0 {
                        self.rig.cut(trash); // (silent: unmuting must not start on the tone before)
                    }
                    continue;
                }
            };
            self.pan.target = s.pan.clamp(-1.0, 1.0);
            self.volume.target = s.volume.clamp(0.0, 2.0);
            self.trim = 10f32.powf(s.trim_db.clamp(-30.0, 30.0) / 20.0);
        }
        let n = mix.len() / 2;
        let Some(samples) = self.samples.get_mut(..n) else {
            return;
        };
        if !self.cushion.pull(samples, &shared.mon_gaps) {
            return;
        }
        if self.volume.value == 0.0 {
            self.pan.value = self.pan.target;
        }
        if self.volume.value == 0.0 && self.volume.target == 0.0 {
            self.peak = PeakMeter::default();
            self.seen.tone_peak.set(0.0);
            return;
        }
        for x in samples.iter_mut() {
            *x *= self.trim;
        }
        self.rig.process(samples, trash);
        let pk = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let secs = n as f32 / self.rate.max(1) as f32;
        self.seen
            .tone_peak
            .set(self.peak.feed(pk, secs, PeakMeter::fall(secs)));
        let (gain, step) = self.volume.block(n);
        let (pan, pan_step) = self.pan.block(n);
        for (i, (frame, sample)) in mix.chunks_exact_mut(2).zip(samples).enumerate() {
            let v = *sample * (gain + i as f32 * step);
            let v = v * self.limit.gain(v);
            let (left, right) = balance(v, pan + i as f32 * pan_step);
            frame[0] += left;
            frame[1] += right;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt::InCmd;
    use crate::rt::input::{InputConfig, MonitorSink};

    #[test]
    fn second_input_is_isolated_timed_and_released_without_allocating_in_the_callback() {
        let shared = Arc::new(Shared::new(16));
        let clock = SongClock {
            playing: true,
            rate: 0.75,
            song_time: 12.0,
            wall_ns: 1_000_000_000,
            limit: 13.0,
        };
        shared.clock.store(&clock);
        let (mut commands, rx) = rtrb::RingBuffer::new(4);
        let (tx, mut trash) = rtrb::RingBuffer::new(4);
        let (onsets, mut first) = rtrb::RingBuffer::new(64);
        let mut side = InputSide::new(
            InputConfig {
                rate: 48000,
                channel: 0,
                monitor: true,
                feed: false,
                input_gain: 1.0,
                board_trim_db: 0.0,
                onset_floor: 0.0,
                onset_bass: false,
                max_block: 256,
            },
            shared.clone(),
            rx,
            tx,
            onsets,
            MonitorSink::Duplex,
            None,
        );
        let (tap, mut second, _monitor) = SecondInput::pair(1, 48000, 256, 0.0, false, 48000, 256, 512, 0.0);
        assert!(commands.push(InCmd::SecondInput(tap)).is_ok());
        let mut input = vec![0.0; 2 * 12000];
        for (i, frame) in input.chunks_exact_mut(2).enumerate().skip(4800) {
            frame[1] = (i as f32 * 0.03).sin() * 0.3;
        }
        crate::alloc_count::watch();
        side.process(&input, 2, clock.wall_ns);
        assert_eq!(crate::alloc_count::calls(), 0);
        assert_eq!(shared.in_level.get(), 0.0);
        assert!(first.pop().is_err());
        assert!(second.level() > 0.1);
        assert_eq!(second.capture().written(), shared.capture.written());
        let onset = second.onsets().next().expect("pluck on the right channel");
        assert!((onset.song_time.unwrap() - 12.075).abs() < 0.01);
        assert_eq!(onset.song_time, Some(clock.at(onset.wall_ns)));
        drop(second);
        crate::alloc_count::watch();
        side.process(&input[..512], 2, clock.wall_ns);
        assert_eq!(crate::alloc_count::calls(), 0);
        assert!(matches!(trash.pop(), Ok(Trash::SecondInput(_))));
    }

    #[test]
    fn second_amp_resamples_only_the_monitor_and_mutes_without_allocating() {
        let shared = Arc::new(Shared::new(16));
        let (input, mut capture, mut monitor) =
            SecondInput::pair(0, 44100, 256, 0.0, false, 48000, 480, 960, 0.01);
        let mut cable = CaptureSide::Second {
            input,
            shared: shared.clone(),
            latency: 0.01,
        };
        let raw: Vec<_> = (0..441).map(|i| (i as f32 * 0.07).sin() * 0.2).collect();
        let mut mix = [0.0; 960];
        let mut amp = SecondAmp {
            volume: 0.5,
            pan: 1.0,
            trim_db: 1.0,
        };
        let (mut trash, _bin) = rtrb::RingBuffer::new(8);
        assert!(capture.set_tone(&ToneSpec::Preset {
            preset: crate::tone::Preset::Lead,
        }));
        crate::alloc_count::watch();
        for block in 0..20 {
            if block == 5 {
                amp.pan = -1.0;
            }
            if block == 10 {
                amp.volume = 0.0;
            }
            capture.set_amp(amp);
            cable.process(&raw, 1, (block + 1) * 10_000_000);
            mix.fill(0.0);
            monitor.mix(&mut mix, &shared, &mut trash);
            if block == 4 || block == 8 {
                let channel = usize::from(block == 4);
                assert!(mix.chunks_exact(2).any(|x| x[channel].abs() > 0.001));
                assert!(mix.chunks_exact(2).all(|x| x[1 - channel] == 0.0));
            }
        }
        assert_eq!(crate::alloc_count::calls(), 0);
        assert!(mix.iter().all(|&x| x == 0.0));
        assert_eq!(capture.capture().written(), 441 * 20);
        assert!(capture.level() > 0.05);
        assert_eq!(shared.capture.written(), 0);
    }

    #[test]
    fn second_tone_changes_without_a_click_or_an_allocation() {
        let boards = crate::board::presets();
        let spec = |name: &str| ToneSpec::Board {
            board: boards.iter().find(|b| b.0 == name).expect(name).1.clone(),
        };
        let shared = Arc::new(Shared::new(16));
        let (input, mut capture, mut monitor) =
            SecondInput::pair(0, 48000, 480, 0.0, false, 48000, 480, 960, 0.0);
        let mut cable = CaptureSide::Second {
            input,
            shared: shared.clone(),
            latency: 0.0,
        };
        let (mut trash, mut bin) = rtrb::RingBuffer::new(64);
        let amp = |volume| SecondAmp {
            volume,
            pan: 0.0,
            trim_db: 0.0,
        };
        assert_eq!(*capture.tone(), ToneSpec::AsIs);
        let (one, two) = (spec("Clean"), spec("Crunch"));
        let mut out = Vec::new();
        for block in 0..60usize {
            match block {
                0 => {
                    assert!(capture.set_tone(&one));
                    capture.set_amp(amp(1.0));
                }
                20 => assert!(capture.set_tone(&two)),
                40 => capture.set_amp(amp(0.0)),
                // (changed while muted: it stays muted, and the tone before is not heard on the way back)
                45 => assert!(capture.set_tone(&one)),
                _ => {}
            }
            let raw: Vec<f32> = (0..480)
                .map(|i| ((block * 480 + i) as f32 * 0.0288).sin() * 0.1)
                .collect();
            let mut mix = [0.0; 960];
            crate::alloc_count::watch();
            cable.process(&raw, 1, (block as u64 + 1) * 10_000_000);
            monitor.mix(&mut mix, &shared, &mut trash);
            assert_eq!(crate::alloc_count::calls(), 0, "block {block}");
            out.extend(mix.iter().step_by(2).copied());
        }
        let jump = |blocks: std::ops::Range<usize>| {
            out[blocks.start * 480..blocks.end * 480]
                .windows(2)
                .fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()))
        };
        let steady = jump(10..20).max(jump(30..40));
        assert!(steady > 0.0);
        assert!(jump(20..26) < 1.3 * steady, "{} against {steady}", jump(20..26));
        assert!(out[41 * 480..].iter().all(|s| *s == 0.0));
        // both tones that were swapped out were handed to the control thread
        let gone = std::iter::from_fn(|| bin.pop().ok())
            .filter(|t| matches!(t, Trash::Tone(_)))
            .count();
        assert_eq!(gone, 2);
    }
}
