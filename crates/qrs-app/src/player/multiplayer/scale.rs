//! Player 2's window has its own scale, from its own size. egui has one zoom for every window, and the app sets it from
//! the main one's size: Player 1 going full screen made everything in Player 2's window bigger. So egui's zoom is
//! swapped for as long as Player 2's window draws, and everything around that (its place, its events) stays in the
//! main window's points, as egui knows them.
use eframe::egui::{
    Context, Event, FullOutput, MouseWheelUnit, Pos2, RawInput, Rect, Vec2, ViewportCommand, ViewportId,
    plugin::Plugin, vec2,
};

pub(super) fn window_id() -> ViewportId {
    ViewportId::from_hash_of("quickrs-player-two")
}

/// The main window's rule, and between a small window and the size where that rule gives 1: 1, while the page fits. It
/// has less to show than the main window, and needn't shrink as early.
pub(super) fn scale_of(physical: Vec2) -> f32 {
    let fits = (physical.x / 1024.0).min(physical.y / 620.0).min(1.0);
    crate::app::scale_for(physical).max(fits)
}

#[derive(Default)]
pub(super) struct OwnScale {
    /// The main window's zoom, while Player 2's window draws.
    main: Option<f32>,
    /// The window's own zoom.
    zoom: f32,
    /// Where the mouse last moved to: as egui has it, and in the window's pixels. A click comes with the former, which
    /// is in the points of the zoom at the time of the move.
    mouse: Option<(Pos2, Vec2)>,
}

impl OwnScale {
    pub(super) fn install(ctx: &Context) {
        ctx.add_plugin(OwnScale::default()); // (once: egui keeps the first)
    }

    fn pointer(&mut self, pos: &mut Pos2, main: f32, own: f32, moved: bool) {
        let px = match self.mouse {
            Some((at, px)) if !moved && at == *pos => px,
            _ => pos.to_vec2() * main,
        };
        self.mouse = Some((*pos, px));
        *pos = (px / own).to_pos2();
    }
}

impl Plugin for OwnScale {
    fn debug_name(&self) -> &'static str {
        "player 2's scale"
    }

    fn input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        if input.viewport_id != window_id() {
            return;
        }
        let main = ctx.zoom_factor();
        let native = input.viewport().native_pixels_per_point.unwrap_or(1.0);
        match input.screen_rect.map(|r| r.size() * main * native) {
            Some(px) if px.x >= 1.0 && px.y >= 1.0 => {
                let scale = scale_of(px);
                if (scale / native - self.zoom).abs() > 1e-3 {
                    self.zoom = scale / native;
                    qrs_ui::material::warm(scale);
                }
            }
            // (minimized: as it was)
            _ if self.zoom <= 0.0 => self.zoom = main,
            _ => {}
        }
        let own = self.zoom;
        self.main = Some(main);
        ctx.options_mut(|o| o.zoom_factor = own);

        let k = main / own;
        let rect = |r: &mut Option<Rect>| *r = r.map(|r| r * k);
        rect(&mut input.screen_rect);
        if let Some(v) = input.viewports.get_mut(&input.viewport_id) {
            rect(&mut v.inner_rect);
            rect(&mut v.outer_rect);
            v.monitor_size = v.monitor_size.map(|s| s * k);
        }
        let (main, own) = (main * native, own * native);
        for e in &mut input.events {
            match e {
                Event::PointerMoved(pos) => self.pointer(pos, main, own, true),
                Event::PointerButton { pos, .. } => self.pointer(pos, main, own, false),
                Event::Touch { pos, .. } => *pos = (pos.to_vec2() * k).to_pos2(),
                Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta,
                    ..
                } => *delta *= k,
                _ => {}
            }
        }
    }

    fn output_hook(&mut self, ctx: &Context, output: &mut FullOutput) {
        if let Some(main) = self.main.take() {
            ctx.options_mut(|o| o.zoom_factor = main);
        }
        if self.zoom <= 0.0 {
            return;
        }
        // (what the window asks for comes out with the main window's frame, and is read in that one's points)
        let k = self.zoom / ctx.zoom_factor();
        if let Some(v) = output.viewport_output.get_mut(&window_id()) {
            for c in &mut v.commands {
                match c {
                    ViewportCommand::OuterPosition(p) => *p = (p.to_vec2() * k).to_pos2(),
                    ViewportCommand::InnerSize(s) => *s = vec2(s.x * k, s.y * k),
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use eframe::egui::{self, PointerButton, ViewportBuilder, ViewportInfo, pos2};

    use super::*;

    #[test]
    fn as_big_as_the_main_windows_and_small_only_when_it_must_be() {
        for (w, h) in [(1400.0, 820.0), (1920.0, 1080.0), (3840.0, 2160.0)] {
            assert_eq!(scale_of(vec2(w, h)), crate::app::scale_for(vec2(w, h)));
        }
        assert_eq!(scale_of(vec2(1024.0, 620.0)), 1.0);
        assert_eq!(scale_of(vec2(1200.0, 700.0)), 1.0);
        assert_eq!(scale_of(vec2(640.0, 360.0)), 0.7);
    }

    /// What egui's backend does for the window, in the points of the zoom there is then.
    #[derive(Default)]
    struct Window {
        px: Vec2,
        native: f32,
        /// Moves, then clicks (without a move the backend repeats the last position it worked out).
        mouse: Option<Vec2>,
        click: bool,
        last: Pos2,
    }

    #[test]
    fn player_ones_full_screen_leaves_player_twos_window_alone() {
        let ctx = Context::default();
        ctx.set_embed_viewports(false);
        OwnScale::install(&ctx);
        let win = Rc::new(RefCell::new(Window {
            px: vec2(1200.0, 700.0),
            native: 1.25,
            ..Default::default()
        }));
        let w = win.clone();
        Context::set_immediate_viewport_renderer(move |ctx, viewport| {
            let input = {
                let mut w = w.borrow_mut();
                let ppp = ctx.zoom_factor() * w.native;
                let mut events = Vec::new();
                if let Some(px) = w.mouse.take() {
                    w.last = (px / ppp).to_pos2();
                    events.push(Event::PointerMoved(w.last));
                }
                if std::mem::take(&mut w.click) {
                    events.push(Event::PointerButton {
                        pos: w.last,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                let info = ViewportInfo {
                    parent: Some(ViewportId::ROOT),
                    native_pixels_per_point: Some(w.native),
                    inner_rect: Some(Rect::from_min_size(pos2(-1500.0, 100.0) / ppp, w.px / ppp)),
                    ..Default::default()
                };
                RawInput {
                    viewport_id: viewport.ids.this,
                    viewports: [(viewport.ids.this, info)].into_iter().collect(),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, w.px / ppp)),
                    events,
                    ..Default::default()
                }
            };
            let mut out = ctx.run_ui(input, viewport.viewport_ui_cb);
            out.textures_delta.clear();
        });
        let near = |a: Vec2, b: Vec2| assert!((a - b).length() < 0.05, "{a:?} {b:?}");
        // a frame of both windows: Player 2's scale, its size and the mouse in it (pixels)
        let frame = |zoom: f32| {
            ctx.set_zoom_factor(zoom);
            let mut seen = None;
            let mut out = ctx.run_ui(RawInput::default(), |ui| {
                let ctx = ui.ctx().clone();
                assert_eq!(ctx.pixels_per_point(), zoom);
                ctx.show_viewport_immediate(window_id(), ViewportBuilder::default(), |ui, _| {
                    let ctx = ui.ctx();
                    let k = ctx.pixels_per_point();
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(1200.0, 700.0) / k));
                    let (inner, press) = ctx.input(|i| (i.viewport().inner_rect, i.pointer.press_origin()));
                    seen = Some((
                        k,
                        ctx.content_rect().size() * k,
                        inner.unwrap() * k,
                        press.map(|p| p.to_vec2() * k),
                    ));
                });
                assert_eq!(ctx.pixels_per_point(), zoom);
            });
            out.textures_delta.clear();
            assert_eq!(ctx.zoom_factor(), zoom, "the main window's own is back");
            let asked = &out.viewport_output[&window_id()].commands;
            let size = asked.iter().find_map(|c| match c {
                ViewportCommand::InnerSize(s) => Some(*s),
                _ => None,
            });
            near(size.unwrap() * zoom * 1.25, vec2(1200.0, 700.0));
            seen.unwrap()
        };
        win.borrow_mut().mouse = Some(vec2(600.0, 350.0));
        for (i, zoom) in [1.0, 1.0, 1.317, 0.7, 2.2].into_iter().enumerate() {
            // (clicked where the mouse was left before Player 1's window changed)
            win.borrow_mut().click = i > 0;
            let (scale, size, inner, press) = frame(zoom);
            assert!((scale - 1.0).abs() < 1e-3, "{scale} at the main window's {zoom}");
            near(size, vec2(1200.0, 700.0));
            near(inner.min.to_vec2(), vec2(-1500.0, 100.0));
            near(inner.size(), vec2(1200.0, 700.0));
            if i > 0 {
                near(press.unwrap(), vec2(600.0, 350.0));
            }
        }
        // its own size does change it, in the same frame
        win.borrow_mut().px = vec2(1920.0, 1080.0);
        assert!((frame(1.0).0 - crate::app::scale_for(vec2(1920.0, 1080.0))).abs() < 1e-3);
    }
}
