//! How much a frame may weigh on the link to the page (draft frames, PROTOCOL.md "FrameRect").
//!
//! The page acknowledges every frame; the time from a frame going out to its `ack` is the link's
//! answer to its size: a few milliseconds for a page on this computer, tens to hundreds when the
//! page is on another one (the product's remote access over a home uplink: 12-06, 356 KB frames at
//! 15 a second, 43 ms round trips, dragging lagged). While acks come back slowly, frames are paced
//! to a byte budget and their large rectangles go out as drafts: encoded smaller (`ew`×`eh` below
//! `w`×`h`, the page scales them up) at a lower JPEG quality, sized so that about 24 frames a second
//! fit the budget. Once things are quiet the drafted region goes again at full size (the
//! refinement). A page that acknowledges fast keeps every frame as it always was. Pure: the frame
//! loop tells it what went out and what came back, with the times.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How a frame's large rectangles are encoded: `1/scale` of their size, at this JPEG quality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Draft {
    pub scale: u32,
    pub quality: u8,
}

/// From sharp (the frame as painted, the quality frames always had) to the coarsest draft.
pub const LEVELS: [Draft; 4] = [
    Draft { scale: 1, quality: 80 },
    Draft { scale: 2, quality: 70 },
    Draft { scale: 3, quality: 62 },
    Draft { scale: 4, quality: 55 },
];

/// Acks slower than this (smoothed, the page's decoding left out): the page is far; faster than
/// `NEAR_MS` again: it is near (the gap keeps a link near 35 ms from switching every frame).
const LOCAL_MS: f64 = 35.0;
const NEAR_MS: f64 = 25.0;
/// An ack slower than this: a coarser draft whatever the frame weighed.
const SLOW_MS: f64 = 150.0;
/// Bytes a second while the page is remote (12-06: about 1 MB/s).
pub const BUDGET: f64 = 1_000_000.0;
/// What a drafted frame should weigh: about 24 frames a second within the budget.
const FRAME_TARGET: f64 = BUDGET / 24.0;
/// Acks in a row that allow a finer level, before backing off (each coarsening soon after a
/// finer step doubles it, up to 16 times).
const FINER_RUN: u32 = 6;
/// Frames remembered until their ack (the host holds at most a few credits).
const REMEMBERED: usize = 16;

#[derive(Debug, Default)]
pub struct Drafting {
    level: usize,
    run: u32,
    backoff: u32,
    /// Acks since the last step to a finer level (`None`: never stepped).
    since_finer: Option<u32>,
    /// Frames out and not yet acknowledged: seq, when, bytes, the level it was drafted at
    /// (`None`: a refinement, which says nothing about drafts).
    out: VecDeque<(u64, Instant, usize, Option<usize>)>,
    /// Smoothed time to an ack, ms; smoothed bytes of a frame at the current level.
    delay: Option<f64>,
    bytes: Option<f64>,
    /// The earliest the next frame may go out (the budget), while remote.
    next_at: Option<Instant>,
    far: bool,
}

impl Drafting {
    /// The draft for the next frame's large rectangles.
    pub fn draft(&self) -> Draft {
        LEVELS[self.level]
    }

    /// The page acknowledges slowly: drafts, the budget, a lossy refinement.
    pub fn remote(&self) -> bool {
        self.far
    }

    /// The earliest the next drafted frame may go out (`None`: now).
    pub fn ready_at(&self) -> Option<Instant> {
        self.next_at
    }

    /// A frame went out: `drafted` false for a refinement (not paced, not measured).
    pub fn sent(&mut self, seq: u64, at: Instant, bytes: usize, drafted: bool) {
        self.out.push_back((seq, at, bytes, drafted.then_some(self.level)));
        while self.out.len() > REMEMBERED {
            self.out.pop_front();
        }
        if drafted {
            self.next_at = self.remote().then(|| at + Duration::from_secs_f64(bytes as f64 / BUDGET));
        }
    }

    /// The page acknowledged frame `seq` at `at` (when the ack came off the socket), having spent
    /// `decode_ms` of it decoding.
    pub fn acked(&mut self, seq: u64, at: Instant, decode_ms: f32) {
        let Some(i) = self.out.iter().position(|(s, ..)| *s == seq) else { return };
        let (_, sent, bytes, level) = self.out[i];
        self.out.drain(..=i);
        let Some(level) = level else { return };
        let ms = (at.saturating_duration_since(sent).as_secs_f64() * 1000.0 - f64::from(decode_ms.max(0.0))).max(0.0);
        let delay = self.delay.map_or(ms, |d| d * 0.7 + ms * 0.3);
        self.delay = Some(delay);
        self.far = if self.far { delay >= NEAR_MS } else { delay > LOCAL_MS };
        if level == self.level {
            self.bytes = Some(self.bytes.map_or(bytes as f64, |b| b * 0.7 + bytes as f64 * 0.3));
        }
        self.since_finer = self.since_finer.map(|n| n.saturating_add(1));
        if !self.remote() {
            self.next_at = None;
            self.toward_finer();
            return;
        }
        let heavy = self.bytes.is_some_and(|b| b > FRAME_TARGET);
        if ms > SLOW_MS || heavy {
            self.run = 0;
            if self.level + 1 < LEVELS.len() {
                self.level += 1;
                self.bytes = None;
                if self.since_finer.is_some_and(|n| n < 30) {
                    self.backoff = (self.backoff + 1).min(4);
                }
            }
        } else if self.bytes.is_some_and(|b| b * 5.0 < FRAME_TARGET) {
            // a finer level weighs about 2.5 to 4 times more: it still fits
            self.toward_finer();
        } else {
            self.run = 0;
        }
    }

    fn toward_finer(&mut self) {
        if self.level == 0 {
            self.backoff = 0;
            return;
        }
        self.run += 1;
        if self.run >= FINER_RUN << self.backoff {
            self.level -= 1;
            self.run = 0;
            self.bytes = None;
            self.since_finer = Some(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames 200 ms apart, each acknowledged after `delay_ms`, weighing `bytes(level)`.
    fn run(d: &mut Drafting, delays_ms: &[u64], bytes: impl Fn(u32) -> usize) -> Instant {
        let t0 = Instant::now();
        let mut at = t0;
        for (i, ms) in delays_ms.iter().enumerate() {
            let seq = i as u64 + 1;
            at = t0 + Duration::from_millis(i as u64 * 200);
            d.sent(seq, at, bytes(d.draft().scale), true);
            d.acked(seq, at + Duration::from_millis(*ms), 0.0);
        }
        at
    }

    /// About what 12-06 measured: 356 KB sharp, a quarter for each halving and less for quality.
    fn weight(scale: u32) -> usize {
        356_000 / (scale * scale) as usize * if scale > 1 { 2 } else { 3 } / 3
    }

    #[test]
    fn a_page_on_this_computer_keeps_every_frame_sharp_and_unpaced() {
        let mut d = Drafting::default();
        run(&mut d, &[6; 50], weight);
        assert_eq!(d.draft(), LEVELS[0]);
        assert!(!d.remote());
        assert_eq!(d.ready_at(), None);
    }

    #[test]
    fn a_remote_page_gets_drafts_that_fit_the_budget_and_paced_frames() {
        // 50 ms acks (a WireGuard round trip): sharp 356 KB frames are far over 1 MB/s
        let mut d = Drafting::default();
        let at = run(&mut d, &[50; 10], weight);
        assert!(d.remote());
        assert!(d.draft().scale >= 2 && weight(d.draft().scale) as f64 <= FRAME_TARGET, "{:?}", d.draft());
        let gap = d.ready_at().unwrap().saturating_duration_since(at);
        assert!(gap.as_millis() >= 10 && gap.as_millis() <= 30, "paced by its bytes: {gap:?}");
    }

    #[test]
    fn slow_acks_coarsen_and_a_page_that_turns_fast_comes_back_step_by_step() {
        let mut d = Drafting::default();
        run(&mut d, &[300, 300, 300], weight);
        assert_eq!(d.draft(), LEVELS[3]);
        run(&mut d, &[5; 30], weight);
        assert!(!d.remote());
        assert_eq!(d.draft(), LEVELS[0], "a level finer every six fast acks");
    }

    #[test]
    fn a_link_that_turns_slow_again_right_after_a_finer_step_waits_longer_next_time() {
        let light = |_: u32| 10_000usize;
        let mut d = Drafting::default();
        run(&mut d, &[300], light);
        run(&mut d, &[5; 13], light);
        assert_eq!(d.draft(), LEVELS[0]);
        run(&mut d, &[300], light);
        assert_eq!(d.draft(), LEVELS[1]);
        assert_eq!(d.backoff, 1);
        run(&mut d, &[5; 11], light);
        assert_eq!(d.draft(), LEVELS[1], "twelve fast acks now, not six");
    }

    #[test]
    fn a_refinement_neither_paces_nor_counts() {
        let mut d = Drafting::default();
        run(&mut d, &[50; 10], weight);
        let level = d.draft();
        let t = Instant::now();
        d.sent(1000, t, 2_000_000, false);
        d.acked(1000, t + Duration::from_secs(2), 0.0);
        assert_eq!(d.draft(), level);
    }

    #[test]
    fn the_page_decoding_a_large_frame_is_not_the_link() {
        let mut d = Drafting::default();
        let t = Instant::now();
        d.sent(1, t, 2_000_000, true);
        d.acked(1, t + Duration::from_millis(60), 55.0);
        assert!(!d.remote(), "60 ms to the ack, 55 of them decoding: near");
    }

    #[test]
    fn a_link_near_the_threshold_does_not_switch_every_frame() {
        let mut d = Drafting::default();
        run(&mut d, &[40, 40], |_| 10_000);
        assert!(d.remote());
        run(&mut d, &[30; 6], |_| 10_000);
        assert!(d.remote(), "30 ms: between the thresholds, still far");
        run(&mut d, &[5; 6], |_| 10_000);
        assert!(!d.remote());
    }

    #[test]
    fn an_ack_for_an_unknown_frame_changes_nothing() {
        let mut d = Drafting::default();
        d.acked(42, Instant::now(), 0.0);
        assert_eq!(d.draft(), LEVELS[0]);
    }
}
