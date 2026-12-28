//! The end of a duet: both players' runs kept and shown side by side.
//!
//! Player 2's run is judged by the rules Player 1's is (`PlayerView::record_completion`): whole, not note by note,
//! with an input connected and something played. It then goes where Player 1's goes, under the part Player 2 played:
//! the best run at its speed in progress.json, and at full speed the scores in userdata.json. Neither file has a
//! notion of a player, so two runs of one part are simply two runs of it.
//!
//! The card names no winner: the players stay in their places, drawn alike, and accuracy is the number that compares
//! (each part has its own number of points to make).
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui::{Align2, Color32, Rect, Sense, Ui, pos2, vec2};
use qrs_analysis::Scorer;
use qrs_analysis::detect::Counts;
use qrs_library::userdata::TOP_N;
use qrs_ui::paint;
use qrs_ui::theme::t;
use qrs_ui::tip::Tip;
use qrs_ui::units::{pixels, px, to_px};
use qrs_ui::widgets::interact;
use qrs_ui::{knobs, text};

use super::super::{caps, draw_tip, group_digits, ipos, ipx, progress, runstats::summary_line, snap, txt};
use super::{AppState, PlayerView};

type Written = Receiver<std::io::Result<(Vec<progress::Best>, progress::Outcome)>>;

/// Where a run was kept.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::player) enum Kept {
    Score,
    /// Below full speed or difficulty: the best at this setting (its words).
    Practice(String),
    /// Nothing came from the guitar: not a run of 0%.
    Unheard,
    No,
}

/// One player's run as the card shows it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::player) struct RunResult {
    pub part: String,
    /// Of the notes judged, as the single player's card has it.
    pub accuracy: f64,
    pub counts: Counts,
    pub points: u32,
    pub best_streak: u32,
    pub kept: Kept,
}

impl RunResult {
    fn of(part: String, scorer: &Scorer, kept: Kept) -> Self {
        Self {
            part,
            accuracy: scorer.accuracy(),
            counts: scorer.counts(),
            points: scorer.score(),
            best_streak: scorer.best_streak,
            kept,
        }
    }
}

/// Player 2's finished run, held until the song plays again: Player 2 may leave or change part under the card.
pub(in crate::player) struct SecondResult {
    pub run: RunResult,
    /// The progress.json entry being written, and its answer to come.
    writing: Option<(String, Written)>,
}

impl PlayerView {
    /// Something that ends a whole run for both players (a take, a speed change). `started`: only when the player's
    /// part is under way, as a change before the first note leaves the run whole.
    pub(in crate::player) fn second_not_whole(&mut self, started: bool) {
        let now = self.now();
        if let Some(second) = &mut self.second
            && (!started || now > second.chart.first_note - 0.5)
        {
            second.whole = false;
        }
    }

    /// The song has ended: keep Player 2's run. After `record_completion`, whose rank it moves down when both played
    /// the same part and this run is the better one.
    pub(in crate::player) fn record_second(&mut self, st: &mut AppState) {
        let speed = self.speed();
        let Some(second) = &mut self.second else { return };
        if std::mem::replace(&mut second.recorded, true) {
            return; // (Player 1 changed part at the end, which ends the song again)
        }
        let counts = second.scorer.counts();
        let mut kept = Kept::No;
        let mut writing = None;
        let input = second.rig.capture.is_some();
        if input && !self.nbn && !second.heard.run(&second.scorer.groups) {
            kept = Kept::Unheard;
        } else if second.whole && !self.nbn && input && second.scorer.unheard() == 0 && counts.judged() > 0 {
            let total = second.scorer.groups.len().max(1) as f64;
            let accuracy = (counts.hit as f64 + 0.5 * (counts.late + counts.early) as f64) / total;
            let score = i64::from(second.scorer.score());
            let part = &self.entry.arrangements[second.part].name;
            let key = format!("{}|{part}", self.sid);
            let run = progress::Run {
                speed,
                level: 1.0, // (Player 2 always has every note)
                acc: accuracy,
                score,
                at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_secs_f64()),
            };
            let rx = progress::record_later(&self.practice.path, &key, run);
            writing = Some((key, rx));
            if (speed - 1.0).abs() < 1e-6 {
                let rank = st.userdata.completed(&self.sid, part, score, accuracy, speed);
                if part.to_lowercase() == self.part_name.to_lowercase()
                    && let (Some(two), Some(one)) = (rank, self.result_rank)
                    && two <= one
                {
                    self.result_rank = Some(one + 1).filter(|&r| r < TOP_N);
                    self.new_best = false;
                }
                kept = Kept::Score;
            } else {
                let percent = (speed * 100.0).round() as u32;
                kept = Kept::Practice(progress::setting(percent, 100));
            }
        }
        self.second_result = Some(SecondResult {
            run: RunResult::of(second.label.clone(), &second.scorer, kept),
            writing,
        });
    }

    /// Player 2's write to progress.json has answered.
    pub(in crate::player) fn poll_second_recording(&mut self, st: &mut AppState) {
        let Some(result) = &mut self.second_result else {
            return;
        };
        let Some((key, rx)) = result.writing.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok((bests, _))) => {
                if self.practice.bests_for == key {
                    self.practice.bests = bests; // (the same part as Player 1's)
                }
            }
            Ok(Err(e)) => {
                crate::applog::write(&format!("progress: couldn't save Player 2's run: {e}"));
                st.say_error(format!("Player 2's run isn't kept: {e}"));
                if matches!(result.run.kept, Kept::Practice(_)) {
                    result.run.kept = Kept::No;
                }
            }
            Err(TryRecvError::Empty) => result.writing = Some((key, rx)),
            Err(TryRecvError::Disconnected) => {
                crate::applog::write("progress: Player 2's write stopped unexpectedly");
            }
        }
    }

    /// Both results, Player 1's first (None: this wasn't a duet).
    pub(in crate::player) fn duet_results(&self) -> Option<[RunResult; 2]> {
        let two = self.second_result.as_ref()?.run.clone();
        let kept = if self.result_scored {
            Kept::Score
        } else if let Some(o) = self.practice.outcome {
            Kept::Practice(progress::setting(o.speed, o.level))
        } else if self.practice.recording.is_some() {
            let percent = |v: f64| (v * 100.0).round() as u32;
            Kept::Practice(progress::setting(
                percent(self.speed()),
                percent(self.run_level()),
            ))
        } else if self.unheard() {
            Kept::Unheard
        } else {
            Kept::No
        };
        let one = RunResult::of(self.part_label(&self.part_key), &self.scorer, kept);
        Some([one, two])
    }

    /// The results card of a duet, over the blurred player as the single player's is.
    pub(in crate::player) fn draw_duet_summary(&mut self, ui: &Ui, area: Rect, results: &[RunResult; 2]) {
        let p = ui.painter().clone();
        let th = t();
        let modal = interact(ui, area, "summary-modal", Sense::click());
        let (w, h) = (snap(area.width()), snap(area.height()));
        let pw = pixels(to_px(720.0).min(ipx(w) - to_px(40.0)).trunc() as f32);
        let ph = snap(px(30.0) + px(64.0) + px(COLUMN_H) + px(20.0) + px(54.0) + px(30.0));
        let panel = Rect::from_min_size(
            ipos(
                area.min.x + snap((w - pw) / 2.0),
                area.min.y + px(20.0).max(snap((h - ph) / 2.0)),
            ),
            vec2(pw, ph),
        );
        paint::floating(&p, panel, Some(32.0));
        if modal.clicked() && modal.interact_pointer_pos().is_some_and(|at| !panel.contains(at)) {
            self.acts.push("summary_close".into());
        }
        let (lx, rx) = (snap(panel.min.x + px(34.0)), snap(panel.max.x - px(34.0)));
        let mut y = snap(panel.min.y + px(30.0));
        let (close, close_hover) = self.summary_close_key(ui, rx, y);
        caps(&p, "SONG COMPLETE", pos2(lx, y), 12.0, Align2::LEFT_TOP, None);
        txt(
            &p,
            &self.entry.display_title(),
            ipos(lx, y + px(18.0)),
            20.0,
            th.text,
            800,
            Align2::LEFT_TOP,
            Some(snap(close.min.x - lx - px(30.0))),
        );
        y = snap(y + px(64.0));
        let gap = px(36.0);
        let width = snap((rx - lx - gap) / 2.0);
        for (i, run) in results.iter().enumerate() {
            let at = ipos(lx + i as f32 * (width + gap), y);
            draw_player(&p, Rect::from_min_size(at, vec2(width, px(COLUMN_H))), i + 1, run);
        }
        y = snap(y + px(COLUMN_H) + px(20.0));
        self.summary_keys(ui, lx, rx, y, "Review P1", true);
        if close_hover {
            draw_tip(
                &p,
                &Tip::new("Close: stay on the song").keys("Esc"),
                pos2(close.max.x, snap(close.max.y + px(8.0))),
                Align2::RIGHT_TOP,
                area,
            );
        }
    }
}

const COLUMN_H: f32 = 336.0;

/// One player's column. Drawn the same for both, whatever the results.
fn draw_player(p: &eframe::egui::Painter, r: Rect, player: usize, run: &RunResult) {
    let th = t();
    let mid = r.center().x;
    let judged = run.counts.judged() > 0;
    let line = |s: &str, y: f32, size: f32, col: Color32, weight: u16| {
        txt(
            p,
            s,
            ipos(mid, r.min.y + px(y)),
            size,
            col,
            weight,
            Align2::CENTER_CENTER,
            Some(r.width()),
        );
    };
    line(&format!("PLAYER {player}"), 8.0, 12.0, th.caption, 800);
    line(&run.part, 30.0, 18.0, th.text, 800);
    let ring = ipos(mid, r.min.y + px(125.0));
    let u = if judged { run.accuracy as f32 } else { 0.0 };
    knobs::ring_gauge(p, ring, 64.0, 12.0, u, None);
    let accuracy = if judged {
        format!("{}%", (run.accuracy * 100.0).round() as i64)
    } else {
        "\u{2013}".into()
    };
    line(&accuracy, 118.0, 34.0, th.text, 800);
    line("accuracy", 144.0, 12.0, th.caption, 700);
    let gap = px(8.0);
    let bw = (r.width() - 3.0 * gap) / 4.0;
    let c = run.counts;
    let cells = [
        ("hit", c.hit, th.hit),
        ("late", c.late, th.late),
        ("early", c.early, th.late),
        ("missed", c.miss, th.miss),
    ];
    for (i, (label, n, col)) in cells.into_iter().enumerate() {
        let cell = Rect::from_min_size(
            ipos(r.min.x + i as f32 * (bw + gap), r.min.y + px(214.0)),
            vec2(snap(bw), px(56.0)),
        );
        paint::display(p, cell, Some(12.0), 4.0);
        let x = cell.min.x + px(10.0);
        let room = Some(cell.width() - px(14.0));
        let top = ipos(x, cell.min.y + px(8.0));
        txt(p, &n.to_string(), top, 18.0, col, 800, Align2::LEFT_TOP, room);
        let foot = ipos(x, cell.max.y - px(8.0));
        txt(p, label, foot, 12.0, th.caption, 500, Align2::LEFT_BOTTOM, room);
    }
    if !judged {
        line("No notes played", 290.0, 14.0, th.text_2, 600);
    } else {
        // (small, and named after the part: another part has other points to make)
        let parts = [
            ("best streak ".to_string(), th.text_2, 500),
            (run.best_streak.to_string(), th.text, 800),
            (
                format!(
                    "  \u{b7}  {} points on this part",
                    group_digits(run.points as usize)
                ),
                th.text_2,
                500,
            ),
        ];
        let w: f32 = parts
            .iter()
            .map(|(s, c, k)| text::width(p.ctx(), s, text::Style::new(14.0, *k, *c)))
            .sum();
        let at = pos2(snap((mid - w / 2.0).max(r.min.x)), snap(r.min.y + px(282.0)));
        summary_line(p, &parts, at, r.width());
    }
    let (kept, col) = match &run.kept {
        Kept::Score => ("Score saved".to_string(), th.text_2),
        Kept::Practice(setting) => (format!("Saved as practice at {setting}"), th.text_2),
        Kept::Unheard => ("Not saved: guitar not heard".to_string(), th.caption),
        Kept::No if judged => ("Not saved: not a full run".to_string(), th.caption),
        Kept::No => ("Not saved".to_string(), th.caption),
    };
    line(&kept, 316.0, 13.0, col, 700);
}

#[cfg(feature = "shots")]
impl PlayerView {
    /// Screenshot mode: a duet just finished, Player 2 on the song's next part. Nothing is saved.
    pub(in crate::player) fn stage_duet_results(&mut self, st: &mut AppState) {
        use qrs_analysis::Judgement;
        self.join_second(st);
        let Some(mut second) = self.second.take() else {
            return;
        };
        for (i, g) in second.scorer.groups.iter_mut().enumerate() {
            g.state = Some(match i % 9 {
                4 => Judgement::Late,
                7 => Judgement::Miss,
                _ => Judgement::Hit,
            });
        }
        second.scorer.recount_streak();
        self.second_result = Some(SecondResult {
            run: RunResult::of(second.label, &second.scorer, Kept::Score),
            writing: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::wait_for_input;
    use super::*;
    use crate::player::scenarios::H;
    use eframe::egui;
    use qrs_analysis::Judgement;
    use qrs_library::UserData;
    use serde_json::json;

    /// A duet under way, Player 2 on Lead too or on a Bass part, with an input each.
    fn duet(bass: bool) -> H {
        // (the first four notes left out: a song that doesn't start on its first note)
        let mut arr = H::new().p.chart.arr.clone();
        arr.notes.drain(..4);
        let mut h = H::with_part(|_| {}, arr);
        qrs_ui::text::install(&h.st.ctx);
        h.st.config.set(crate::duet::ON_KEY, true);
        if bass {
            let mut part = h.p.entry.arrangements[0].clone();
            part.key = "bass".into();
            part.name = "Bass".into();
            h.p.entry.arrangements.push(part);
            let mut arr = h.p.chart.arr.clone();
            arr.notes.truncate(40); // (fewer notes: fewer points to make)
            h.p.second = Some(h.p.build_second(&h.st, 1, arr));
        } else {
            h.p.join_second(&mut h.st);
        }
        wait_for_input(&mut h);
        h.settle();
        assert!(h.playing());
        h
    }

    fn judge(scorer: &mut Scorer, missed: usize) {
        for (i, g) in scorer.groups.iter_mut().enumerate() {
            g.state = Some(if i < missed {
                Judgement::Miss
            } else {
                Judgement::Hit
            });
        }
        scorer.recount_streak();
    }

    /// The song played to its end, each player missing their first notes.
    fn finish(h: &mut H, missed: [usize; 2]) {
        judge(&mut h.p.scorer, missed[0]);
        h.p.heard.plucks(crate::player::heard::PLUCKS);
        if let Some(second) = &mut h.p.second {
            second.heard.plucks(crate::player::heard::PLUCKS);
            judge(&mut second.scorer, missed[1]);
        }
        let d = h.p.transport.duration();
        h.p.transport.seek(d);
        h.p.transport.pause();
        h.p.countdown_until = None;
        h.tick(0.1);
        assert!(h.p.summary_up());
    }

    fn reloaded(h: &H) -> UserData {
        qrs_library::saver::flush(std::time::Duration::from_secs(5));
        UserData::load(&h.st.userdata.path)
    }

    fn frame(h: &mut H, w: f32, ht: f32) {
        let area = Rect::from_min_size(egui::Pos2::ZERO, vec2(w, ht));
        let ctx = h.st.ctx.clone();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(area),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| h.p.ui(ui, &mut h.st, area))
                .textures_delta
                .clear();
        }
    }

    #[test]
    fn both_results_reach_the_card_and_each_score_its_own_part() {
        let mut h = duet(true);
        finish(&mut h, [15, 4]);
        let [one, two] = h.p.duet_results().unwrap();
        assert_eq!((one.part.as_str(), two.part.as_str()), ("Lead", "Bass"));
        assert_eq!((one.accuracy, two.accuracy), (0.75, 0.9));
        assert_eq!((one.counts.miss, two.counts.miss), (15, 4));
        assert_eq!((one.best_streak, two.best_streak), (45, 36));
        assert_eq!((&one.kept, &two.kept), (&Kept::Score, &Kept::Score));
        for (w, ht) in [(1458.0, 820.0), (980.0, 700.0)] {
            frame(&mut h, w, ht);
            assert!(h.p.summary_up());
        }
        // on disk, each under the part it was played on
        let ids = [h.p.sid.clone()];
        let u = reloaded(&h);
        let lead = u.best(&ids, Some("Lead")).unwrap();
        let bass = u.best(&ids, Some("Bass")).unwrap();
        assert_eq!(lead, (i64::from(one.points), 0.75, 1.0));
        assert_eq!(bass, (i64::from(two.points), 0.9, 1.0));
        assert_eq!((u.top(&ids, "lead").len(), u.top(&ids, "bass").len()), (1, 1));
        // more frames, the song ended again (as Player 1's part changing does), Player 2 gone: nothing is saved twice
        h.tick(0.2);
        h.p.recorded = false;
        h.p.scorer = h.p.new_scorer();
        h.tick(0.2);
        h.p.second = None;
        h.tick(0.2);
        let u = reloaded(&h);
        assert_eq!(u.scores[&ids[0]]["bass"]["completions"], json!(1));
        assert_eq!(u.scores[&ids[0]]["lead"]["completions"], json!(1));
    }

    #[test]
    fn the_result_stays_when_player_two_leaves_and_goes_when_the_song_plays_again() {
        let mut h = duet(true);
        finish(&mut h, [0, 4]);
        h.p.second_leaves();
        assert!(h.p.second.is_none());
        assert_eq!(h.p.duet_results().unwrap()[1].part, "Bass");
        h.play();
        assert!(h.playing() && h.p.duet_results().is_none());
        // alone again: the single player's card
        finish(&mut h, [0, 0]);
        assert!(h.p.duet_results().is_none());
    }

    #[test]
    fn one_part_played_by_both_keeps_both_runs() {
        // whoever does better, and with both the same
        for missed in [[16, 4], [4, 16], [4, 4]] {
            let mut h = duet(false);
            finish(&mut h, missed);
            let [one, two] = h.p.duet_results().unwrap();
            assert_eq!((one.part.as_str(), two.part.as_str()), ("Lead", "Lead"));
            let ids = [h.p.sid.clone()];
            let u = reloaded(&h);
            let mut want = [one.points, two.points].map(i64::from);
            want.sort_unstable_by(|a, b| b.cmp(a));
            let top: Vec<i64> = u.top(&ids, "lead").iter().map(|r| r.score).collect();
            assert_eq!(top, want);
            assert_eq!(u.scores[&ids[0]]["lead"]["completions"], json!(2));
            // Player 1's run is still found where it landed
            assert_eq!(top[h.p.result_rank.unwrap()], i64::from(one.points));
            assert_eq!(h.p.new_best, h.p.result_rank == Some(0));
            // and both are in progress.json as runs at full speed
            assert!(progress::flush(std::time::Duration::from_secs(5)));
            let bests = progress::load(&h.p.practice.path, &h.p.history_key());
            assert_eq!((bests.len(), bests[0].runs), (1, 2));
        }
    }

    /// What each player's run was kept as.
    fn kept(h: &H) -> [Kept; 2] {
        h.p.duet_results().unwrap().map(|r| r.kept)
    }

    #[test]
    fn player_twos_run_counts_when_player_ones_would() {
        let mut h = duet(true);
        let practice = Kept::Practice("75% speed".into());
        // slowed on the way: not a whole run at one speed
        h.tick(4.5);
        h.p.set_speed_to(0.75);
        h.settle();
        finish(&mut h, [0, 4]);
        assert_eq!(kept(&h), [Kept::No, Kept::No]);
        // slowed from the start: the best at that speed, not the high score
        h.play();
        finish(&mut h, [0, 4]);
        assert_eq!(kept(&h), [practice.clone(), practice]);
        assert!(progress::flush(std::time::Duration::from_secs(5)));
        let bests = progress::load(&h.p.practice.path, &format!("{}|Bass", h.p.sid));
        assert_eq!((bests.len(), bests[0].speed, bests[0].acc), (1, 75, 0.9));
        // back at full speed, note by note
        h.p.set_speed_to(1.0);
        h.settle();
        h.play();
        h.p.nbn = true;
        finish(&mut h, [0, 4]);
        assert_eq!(kept(&h), [Kept::No, Kept::No]);
        h.p.nbn = false;
        // a take on the way
        h.play();
        h.p.run_scored = false;
        h.p.second_not_whole(false);
        finish(&mut h, [0, 4]);
        assert_eq!(kept(&h), [Kept::No, Kept::No]);
        let ids = [h.p.sid.clone()];
        assert_eq!(reloaded(&h).best(&ids, None), None);
        // left before the end: nothing ended, nothing kept
        h.play();
        judge(&mut h.p.second.as_mut().unwrap().scorer, 0);
        h.tick(1.0);
        h.p.close();
        assert!(h.p.duet_results().is_none());
        assert_eq!(reloaded(&h).best(&ids, None), None);
    }

    #[test]
    fn a_player_who_joins_late_or_has_no_input_is_shown_but_not_saved() {
        // joined part-way: Player 1's score still counts
        let mut h = duet(true);
        let first = h.p.second.take().unwrap();
        h.tick(8.0);
        h.p.second = Some(h.p.build_second(&h.st, 1, first.chart.arr.clone()));
        drop(first);
        wait_for_input(&mut h);
        finish(&mut h, [0, 4]);
        assert_eq!(kept(&h), [Kept::Score, Kept::No]);
        // played again from the top with both there
        h.play();
        finish(&mut h, [0, 4]);
        assert_eq!(kept(&h), [Kept::Score, Kept::Score]);
        // view only
        h.play();
        let inputs = crate::duet::Inputs::default();
        crate::duet::Selection::ViewOnly.save(&mut h.st.config, &inputs);
        h.tick(0.1);
        assert!(h.p.second.as_ref().unwrap().rig.capture.is_none());
        finish(&mut h, [0, 4]);
        assert_eq!(kept(&h), [Kept::Score, Kept::No]);
        let ids = [h.p.sid.clone()];
        assert_eq!(reloaded(&h).top(&ids, "bass").len(), 1);
    }

    #[test]
    fn a_guitar_that_was_not_heard_is_not_a_run_of_nothing() {
        let mut h = duet(true);
        let end = h.p.transport.duration();
        judge(&mut h.p.second.as_mut().unwrap().scorer, 1000);
        judge(&mut h.p.scorer, 0);
        h.p.heard.plucks(crate::player::heard::PLUCKS);
        h.p.transport.seek(end);
        h.p.transport.pause();
        h.p.countdown_until = None;
        h.tick(0.1);
        assert_eq!(kept(&h), [Kept::Score, Kept::Unheard]);
        let ids = [h.p.sid.clone()];
        assert!(reloaded(&h).top(&ids, "bass").is_empty());
    }

    #[test]
    fn a_score_file_from_before_duets_keeps_its_scores() {
        let mut h = duet(true);
        let sid = h.p.sid.clone();
        let old = json!({"favorites": [&sid], "future_key": 7, "scores": {&sid: {
            "lead": {"plays": 3, "completions": 2, "best": 999_999, "best_acc": 0.5, "speed": 1.0},
            "bass": {"plays": 1, "best": 10, "best_acc": 0.1, "speed": 1.0}}}});
        std::fs::write(&h.st.userdata.path, old.to_string()).unwrap();
        h.st.userdata = reloaded(&h);
        finish(&mut h, [0, 4]);
        let two = h.p.duet_results().unwrap()[1].clone();
        let u = reloaded(&h);
        let ids = [sid.clone()];
        assert_eq!(
            u.best(&ids, Some("lead")).unwrap().0,
            999_999,
            "the older best stays"
        );
        assert_eq!(u.top(&ids, "lead").len(), 2);
        let bass: Vec<i64> = u.top(&ids, "bass").iter().map(|r| r.score).collect();
        assert_eq!(bass, [i64::from(two.points), 10]);
        assert_eq!(u.scores[&sid]["lead"]["completions"], json!(3));
        assert!(u.is_favorite(&ids));
        assert_eq!(u.other["future_key"], json!(7));
    }
}
