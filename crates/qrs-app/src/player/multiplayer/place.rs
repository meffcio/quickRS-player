//! Where Player 2's window was: it opens there again, on the same monitor and as big. Kept beside the note widget's
//! place, not in the config: it says something about this desk, not about how you play.
use std::time::{Duration, Instant};

use eframe::egui::{Context, Pos2, Rect, Vec2, ViewportBuilder, ViewportCommand, pos2, vec2};
use serde::{Deserialize, Serialize};

use crate::state::AppState;

/// The window's size the first time (egui's points).
const SIZE: Vec2 = vec2(1024.0, 620.0);
/// It's kept once it has stood still this long: not every step of a drag, nor halfway into full screen.
const STILL: Duration = Duration::from_millis(400);
/// The frames it may take to get where it was (a monitor with another scaling moves and resizes it on the way).
const TRIES: u8 = 8;

/// In the screen's pixels: monitors scaled differently share no other unit.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Spot {
    /// The frame's top left corner.
    at: [f32; 2],
    /// The size inside the frame.
    size: [f32; 2],
    #[serde(default)]
    maximized: bool,
}

impl Spot {
    fn near(&self, o: &Spot) -> bool {
        let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 3.0 && (a[1] - b[1]).abs() < 3.0;
        close(self.at, o.at) && close(self.size, o.size)
    }

    /// The middle of its title bar: what you'd drag it by.
    fn handle(&self) -> Pos2 {
        pos2(self.at[0] + self.size[0] / 2.0, self.at[1] + 16.0)
    }

    /// Brought onto the screen `work` when its title bar isn't on it (that monitor is gone, or stands elsewhere now).
    fn onto(mut self, work: Rect) -> Spot {
        if work.expand(8.0).contains(self.handle()) {
            return self;
        }
        for (i, (lo, hi)) in [(work.min.x, work.max.x), (work.min.y, work.max.y)]
            .into_iter()
            .enumerate()
        {
            self.size[i] = self.size[i].min(hi - lo);
            self.at[i] = self.at[i].min(hi - self.size[i]).max(lo);
        }
        self
    }
}

#[derive(Default)]
pub(in crate::player) struct Place {
    /// Asked for when the window opened (egui's points). It stays as it is while the window's open: a new value would
    /// move the window.
    opened: Option<(Option<Pos2>, Vec2)>,
    /// Where it should get to, and the frames left for it.
    want: Option<(Spot, u8)>,
    seen: Option<(Spot, Instant)>,
    kept: Option<Spot>,
}

fn file(st: &AppState) -> std::path::PathBuf {
    st.data.cache().join("player2_window.json")
}

fn load(st: &AppState) -> Option<Spot> {
    let spot: Spot = serde_json::from_str(&std::fs::read_to_string(file(st)).ok()?).ok()?;
    let fine =
        spot.at.iter().chain(&spot.size).all(|v| v.is_finite()) && spot.size.iter().all(|v| *v >= 100.0);
    fine.then_some(spot)
}

impl Place {
    pub(super) fn open(&mut self, ctx: &Context, st: &AppState, builder: ViewportBuilder) -> ViewportBuilder {
        if crate::offscreen() {
            return builder.with_inner_size(SIZE);
        }
        let (at, size) = *self.opened.get_or_insert_with(|| {
            let Some(spot) = load(st) else {
                return (None, SIZE);
            };
            let spot = crate::notewidget::work_area(spot.handle(), 1.0).map_or(spot, |w| spot.onto(w));
            self.want = Some((spot, TRIES));
            let k = ctx.pixels_per_point();
            (Some(Pos2::from(spot.at) / k), Vec2::from(spot.size) / k)
        });
        let builder = builder.with_inner_size(size);
        match at {
            Some(p) => builder.with_position(p),
            None => builder,
        }
    }

    /// Every frame of the window: to its place first, then its place kept as it's moved.
    pub(super) fn track(&mut self, ctx: &Context, st: &AppState) {
        if crate::offscreen() {
            return;
        }
        let k = ctx.pixels_per_point();
        let (spot, normal) = ctx.input(|i| {
            let v = i.viewport();
            let spot = v.outer_rect.zip(v.inner_rect).map(|(o, i)| Spot {
                at: (o.min * k).into(),
                size: (i.size() * k).into(),
                maximized: v.maximized == Some(true),
            });
            (spot, v.fullscreen != Some(true) && v.minimized != Some(true))
        });
        let Some(spot) = spot.filter(|_| normal) else {
            self.seen = None;
            return;
        };
        self.step(
            spot,
            Instant::now(),
            k,
            |cmd| ctx.send_viewport_cmd(cmd),
            |s| {
                if let Ok(text) = serde_json::to_string(&s) {
                    let _ = std::fs::write(file(st), text);
                }
            },
        );
        if self.want.is_some() {
            ctx.request_repaint();
        } else if self.kept != Some(spot) {
            ctx.request_repaint_after(STILL);
        }
    }

    fn step(
        &mut self,
        mut spot: Spot,
        now: Instant,
        k: f32,
        mut send: impl FnMut(ViewportCommand),
        mut keep: impl FnMut(Spot),
    ) {
        if let Some((want, tries)) = self.want {
            let there = spot.near(&want) || spot.maximized;
            if !there && tries > 0 {
                self.want = Some((want, tries - 1));
                send(ViewportCommand::OuterPosition(Pos2::from(want.at) / k));
                send(ViewportCommand::InnerSize(Vec2::from(want.size) / k));
                return;
            }
            self.want = None;
            if want.maximized && !spot.maximized {
                send(ViewportCommand::Maximized(true));
            }
            // (as near as this desktop lets it: not a move of yours, so nothing to keep)
            self.kept = Some(Spot {
                maximized: want.maximized,
                ..spot
            });
        }
        // maximized, it goes back to the size it had before
        if spot.maximized
            && let Some(before) = self.kept
        {
            // (a window maximized on another monitor opens on that one)
            let same = crate::notewidget::work_area(spot.handle(), 1.0)
                .is_none_or(|w| w.expand(8.0).contains(before.handle()));
            if same {
                (spot.at, spot.size) = (before.at, before.size);
            }
        }
        match self.seen {
            Some((s, since)) if s == spot => {
                if self.kept != Some(spot) && now.duration_since(since) >= STILL {
                    self.kept = Some(spot);
                    keep(spot);
                }
            }
            _ => self.seen = Some((spot, now)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(x: f32, y: f32) -> Spot {
        Spot {
            at: [x, y],
            size: [1000.0, 600.0],
            maximized: false,
        }
    }

    #[test]
    fn a_window_stays_where_it_was_unless_that_screen_is_gone() {
        let work = Rect::from_min_max(pos2(0.0, 0.0), pos2(1920.0, 1040.0));
        for s in [spot(300.0, 200.0), spot(-400.0, 0.0), spot(1300.0, 900.0)] {
            assert_eq!(s.onto(work), s);
        }
        assert_eq!(spot(2500.0, 200.0).onto(work), spot(920.0, 200.0));
        assert_eq!(spot(-3000.0, -900.0).onto(work), spot(0.0, 0.0));
        let small = Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 500.0));
        assert_eq!(spot(2500.0, 200.0).onto(small).size, [800.0, 500.0]);
        // a monitor left of the main one
        let left = Rect::from_min_max(pos2(-1920.0, 0.0), pos2(0.0, 1040.0));
        assert_eq!(spot(-1500.0, 100.0).onto(left), spot(-1500.0, 100.0));
    }

    #[test]
    fn it_goes_to_its_place_then_keeps_where_you_leave_it() {
        let t0 = Instant::now();
        let mut place = Place {
            want: Some((spot(2000.0, 100.0), TRIES)),
            ..Default::default()
        };
        let mut frame = |s: Spot, ms: u64| {
            let (mut sent, mut kept) = (Vec::new(), None);
            let now = t0 + Duration::from_millis(ms);
            place.step(s, now, 2.0, |c| sent.push(c), |s| kept = Some(s));
            (sent, kept)
        };
        // opened on the wrong monitor: sent on, in that window's own points
        let (sent, kept) = frame(spot(1000.0, 50.0), 0);
        assert_eq!(sent[0], ViewportCommand::OuterPosition(pos2(1000.0, 50.0)));
        assert_eq!(sent[1], ViewportCommand::InnerSize(vec2(500.0, 300.0)));
        assert!(kept.is_none());
        // there: nothing more to do, and nothing new to keep
        for ms in [10, 900] {
            let (sent, kept) = frame(spot(2000.0, 100.0), ms);
            assert!(sent.is_empty() && kept.is_none());
        }
        // dragged: kept only once it stands still
        assert!(frame(spot(2100.0, 100.0), 1000).1.is_none());
        assert!(frame(spot(2200.0, 150.0), 1500).1.is_none());
        assert_eq!(frame(spot(2200.0, 150.0), 2000).1, Some(spot(2200.0, 150.0)));
        assert!(frame(spot(2200.0, 150.0), 3000).1.is_none());
    }

    #[test]
    fn a_window_that_cannot_get_there_gives_up() {
        let mut place = Place {
            want: Some((spot(2000.0, 100.0), TRIES)),
            ..Default::default()
        };
        let mut sent = 0;
        for _ in 0..50 {
            place.step(
                spot(0.0, 0.0),
                Instant::now(),
                1.0,
                |_| sent += 1,
                |_| panic!("not a move of yours"),
            );
        }
        assert_eq!(sent, 2 * TRIES as usize);
    }
}
