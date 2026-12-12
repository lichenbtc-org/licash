//! How long opening a contract still takes, said once for every app: an
//! estimate that starts at [`FIRST_GUESS`] and counts down with the time
//! passed, and once the upload begins turns to its own speed, plus the wait
//! for Bitcoin's next block. The speed starts as the one that keeps the
//! first guess true and gives way to the measured one as the upload goes,
//! so a slow start or a lull between two instances does not swing it. The
//! figure rises at a pace ([`GROWTH`]) only. Kept in memory only, as the
//! traffic it is told from.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use web_time::{Instant, SystemTime, UNIX_EPOCH};

/// What opening a contract is said to take before its upload says more, in
/// seconds: a tester's took under four minutes with the confirmation after
/// it, and over Tor ten.
pub const FIRST_GUESS: u64 = 15 * 60;

/// The seconds of upload after which its speed is believed.
const SPEED_AFTER: u64 = 10;

/// The seconds of upload the first guess counts for, at the speed it
/// implies, against what is measured: the guess is half the say after this
/// long an upload.
const PRIOR_SECONDS: f64 = 60.0;

/// The seconds of an upload the first guess is spread over at least.
const MIN_UPLOAD: u64 = 300;

/// The seconds between two instances done that are not yet a stall: the
/// ones in flight are sent meanwhile, at the speed so far.
const GRACE: f64 = 90.0;

/// How much the figure may grow in a minute, at most: it falls as fast as
/// it is told, and rises no faster.
const GROWTH: f64 = 1.2;

/// How many blocks bury the funding: one is enough.
const BLOCKS: u64 = 1;

/// Where an opening is, as far as its time left is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Its terms, its preparation and the hub's choice: before it sends.
    Early,
    /// Its instances going to the hub.
    Uploading,
    /// The hub's and her signatures: the upload is done.
    Late,
    /// The funding broadcast, `confirmations` deep.
    Confirming { confirmations: u32 },
}

/// What an opening still takes, and how far along it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Eta {
    /// At least 1 while anything remains.
    pub seconds_left: u64,
    /// How far it is, in thousandths: never back, never all.
    pub permille: u32,
    /// Its funding has waited on a block longer than a block takes: the
    /// time left is then no figure but "any minute", said so.
    pub overdue: bool,
}

/// What its upload has done: `bytes` of about `expected` in `seconds`, at
/// `speed` bytes a second, smoothed, once it has one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Upload {
    pub bytes: u64,
    pub expected: u64,
    pub seconds: u64,
    pub speed: Option<f64>,
}

/// How an upload's speed is told, in bytes a second: the first guess's own
/// speed, blended with the measured one by how long the upload has gone,
/// seconds counted up to the last instance done. An instance is whole when
/// it is counted, so those in flight, up to [`GRACE`] seconds of them, are
/// counted as sent at that speed; past it the silence slows it.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    start: Instant,
    bytes: u64,
    prior: f64,
}

impl Pace {
    /// An upload begun at `now` with `bytes` in, of `expected` in all, that
    /// the first guess has `budget` seconds for.
    pub fn new(now: Instant, bytes: u64, expected: u64, budget: u64) -> Self {
        let seconds = budget.max(MIN_UPLOAD) as f64;
        Self {
            start: now,
            bytes,
            prior: expected.saturating_sub(bytes) as f64 / seconds,
        }
    }

    /// The seconds since it began.
    pub fn seconds(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.start).as_secs()
    }

    /// The bytes in all sent at `now`, those in flight counted, and the
    /// speed, with `total` bytes in, the last counted `last`.
    pub fn read(&self, total: u64, last: Instant, now: Instant) -> (u64, f64) {
        let since = |t: Instant| t.saturating_duration_since(self.start).as_secs_f64();
        let (counted, silent) = (since(last), (since(now) - since(last)).max(0.0));
        let sent = total.saturating_sub(self.bytes) as f64;
        let at = |seconds: f64| (self.prior * PRIOR_SECONDS + sent) / (PRIOR_SECONDS + seconds);
        let flying = at(counted) * silent.min(GRACE);
        let speed = at(counted + (silent - GRACE).max(0.0));
        (total.saturating_add(flying as u64), speed)
    }
}

/// The seconds an opening at `stage` takes still, `elapsed` seconds after
/// it was asked for: the first guess counted down, never under the wait for
/// a block, until the upload's speed is believed.
pub fn target(stage: Stage, elapsed: u64, block_seconds: u64, upload: Option<Upload>) -> u64 {
    let blocks = match stage {
        Stage::Confirming { confirmations } => BLOCKS.saturating_sub(u64::from(confirmations)),
        _ => BLOCKS,
    };
    let wait = blocks * block_seconds;
    let known = upload.filter(|u| u.seconds >= SPEED_AFTER);
    match (stage, known) {
        (
            Stage::Uploading,
            Some(Upload {
                bytes,
                expected,
                speed: Some(speed),
                ..
            }),
        ) if speed > 0.0 => {
            let rest = expected.saturating_sub(bytes) as f64 / speed;
            rest.ceil() as u64 + wait
        }
        (Stage::Early | Stage::Uploading, _) => FIRST_GUESS.saturating_sub(elapsed).max(wait),
        (Stage::Late | Stage::Confirming { .. }, _) => wait,
    }
}

/// What was shown last: the figure, `at` how many seconds after the
/// opening was asked for, and its progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    left: u64,
    at: u64,
    permille: u32,
}

/// What to show at `elapsed` seconds for the `target`, after `previous`:
/// the target, but not more than the last figure counted down, nor more
/// than grown by [`GROWTH`] for every minute gone, and at least a second.
pub fn settle(previous: Option<Shown>, target: u64, elapsed: u64) -> Shown {
    let (limit, before) = match previous {
        None => (target, 0),
        Some(p) => {
            let gone = elapsed.saturating_sub(p.at);
            let counted = p.left.saturating_sub(gone);
            let grown = (p.left.max(60) as f64 * GROWTH.powf(gone as f64 / 60.0)) as u64;
            (target.min(grown.max(counted)), p.permille)
        }
    };
    let left = limit.max(1);
    let done = (elapsed.saturating_mul(1000) / elapsed.saturating_add(left)).min(990) as u32;
    Shown {
        left,
        at: elapsed,
        permille: done.max(before),
    }
}

/// What is known of an opening's time left.
#[derive(Default)]
struct Track {
    last: Option<Instant>,
    pace: Option<Pace>,
    shown: Option<Shown>,
    /// When the funding was first seen waiting on its block.
    confirming: Option<Instant>,
}

impl Track {
    /// The time left `elapsed` seconds after the opening was asked for, at
    /// `now`, at `stage`, where a block takes `block_seconds`: with its
    /// `traffic`, bytes sent and got and what it is expected to send in
    /// all, if known, else `guess`.
    fn eta(
        &mut self,
        (now, elapsed): (Instant, u64),
        stage: Stage,
        block_seconds: u64,
        traffic: Option<(u64, Option<u64>)>,
        guess: u64,
    ) -> Eta {
        let upload = traffic
            .filter(|_| stage == Stage::Uploading)
            .map(|(bytes, expected)| {
                let expected = expected.unwrap_or(guess).max(bytes);
                let budget = FIRST_GUESS.saturating_sub(elapsed + block_seconds);
                let pace = self
                    .pace
                    .get_or_insert_with(|| Pace::new(now, bytes, expected, budget));
                let (sent, speed) = pace.read(bytes, self.last.unwrap_or(now), now);
                Upload {
                    bytes: sent.min(expected - expected / 20).max(bytes),
                    expected,
                    seconds: pace.seconds(now),
                    speed: Some(speed),
                }
            });
        let waiting = matches!(stage, Stage::Confirming { confirmations } if u64::from(confirmations) < BLOCKS);
        let waited = match waiting {
            true => {
                let since = *self.confirming.get_or_insert(now);
                now.saturating_duration_since(since).as_secs()
            }
            false => {
                self.confirming = None;
                0
            }
        };
        let target = target(stage, elapsed, block_seconds, upload).saturating_sub(waited);
        let shown = settle(self.shown, target, elapsed);
        self.shown = Some(shown);
        let overdue = waiting && waited > block_seconds;
        Eta {
            seconds_left: shown.left,
            permille: shown.permille,
            overdue,
        }
    }
}

static TRACKS: LazyLock<Mutex<HashMap<[u8; 32], Track>>> = LazyLock::new(Mutex::default);

/// Opening `id` has bytes sent and got in just now.
pub(super) fn counted(id: &[u8; 32]) {
    let mut all = TRACKS.lock().unwrap_or_else(PoisonError::into_inner);
    all.entry(*id).or_default().last = Some(Instant::now());
}

/// The time left of opening `id`, asked for at `created_at` (seconds since
/// the Unix epoch), at `stage`, where a block takes `block_seconds`: what
/// its upload sends in all is `guess` until its hub says.
pub fn eta(id: &[u8; 32], created_at: i64, stage: Stage, block_seconds: u64, guess: u64) -> Eta {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let elapsed = now.saturating_sub(u64::try_from(created_at).unwrap_or(0));
    let traffic = super::driver::traffic(id).map(|t| (t.bytes, t.expected));
    let mut all = TRACKS.lock().unwrap_or_else(PoisonError::into_inner);
    all.entry(*id).or_default().eta(
        (Instant::now(), elapsed),
        stage,
        block_seconds,
        traffic,
        guess,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use web_time::Duration;

    const MB: f64 = 1_000_000.0;
    const BLOCK: u64 = 600;

    fn upload(bytes: f64, expected: f64, seconds: u64, speed: Option<f64>) -> Upload {
        Upload {
            bytes: bytes as u64,
            expected: expected as u64,
            seconds,
            speed,
        }
    }

    /// An opening of `expected` bytes to upload, `block` seconds to a
    /// block, seen each second to second `until`, `sent` being the bytes
    /// counted by then and `stage` where it is: what is shown each second.
    fn play(
        expected: u64,
        block: u64,
        until: u64,
        stage: impl Fn(u64) -> Stage,
        sent: impl Fn(u64) -> u64,
    ) -> Vec<Shown> {
        let t0 = Instant::now();
        let mut track = Track::default();
        let mut seen = 0;
        let mut all = Vec::new();
        for second in 1..=until {
            let now = t0 + Duration::from_secs(second);
            let bytes = sent(second);
            if bytes != seen {
                seen = bytes;
                track.last = Some(now);
            }
            track.eta(
                (now, second),
                stage(second),
                block,
                Some((bytes, Some(expected))),
                expected,
            );
            all.push(track.shown.unwrap());
        }
        all
    }

    /// An upload of `size` MB at `rate` MB/s from second `start`, counted
    /// every second.
    fn run(size: f64, rate: f64, start: u64, until: u64) -> Vec<Shown> {
        let expected = (size * MB) as u64;
        let sent = move |second: u64| {
            ((rate * MB * second.saturating_sub(start) as f64) as u64).min(expected)
        };
        let stage = move |second: u64| match second {
            s if s < start => Stage::Early,
            s if sent(s) >= expected => Stage::Late,
            _ => Stage::Uploading,
        };
        play(expected, BLOCK, until, stage, sent)
    }

    /// The seconds after asking and the bytes in then of the opening on
    /// Mutinynet over Tor that took 670 s, and showed 64, 80, 5, 3, 1 and
    /// 4 minutes: chosen at 126, an instance of 25.1 MB home at each time
    /// of the list, F broadcast at 563, its funding in at 670.
    const INSTANCES: [u64; 10] = [180, 234, 280, 296, 320, 367, 398, 454, 492, 543];

    fn mutinynet() -> Vec<Shown> {
        let expected = 10 * 25_100_000 + 5_000;
        let sent = |second: u64| {
            let done = INSTANCES.iter().filter(|&&at| at <= second).count() as u64;
            5_000 + done * 25_100_000
        };
        let stage = |second: u64| match second {
            0..=125 => Stage::Early,
            126..=542 => Stage::Uploading,
            543..=562 => Stage::Late,
            563..=669 => Stage::Confirming { confirmations: 0 },
            _ => Stage::Confirming { confirmations: 1 },
        };
        play(expected, 30, 670, stage, sent)
    }

    #[test]
    fn it_starts_at_fifteen_minutes_and_counts_down_to_the_block_wait() {
        assert_eq!(target(Stage::Early, 0, BLOCK, None), 900);
        assert_eq!(target(Stage::Early, 100, BLOCK, None), 800);
        assert_eq!(target(Stage::Early, 800, BLOCK, None), BLOCK);
        assert_eq!(target(Stage::Early, 5_000, BLOCK, None), BLOCK);
        assert_eq!(settle(None, 900, 0).left, 900);
    }

    #[test]
    fn it_waits_on_one_block_and_none_once_it_is_in() {
        let late = Stage::Late;
        assert_eq!(target(late, 300, BLOCK, None), BLOCK);
        let fresh = Stage::Confirming { confirmations: 0 };
        assert_eq!(target(fresh, 300, BLOCK, None), BLOCK);
        let buried = Stage::Confirming { confirmations: 1 };
        assert_eq!(target(buried, 300, BLOCK, None), 0);
        assert_eq!(settle(None, 0, 300).left, 1);
        assert_eq!(target(fresh, 300, 30, None), 30);
    }

    #[test]
    fn a_speed_is_believed_after_ten_seconds_of_upload_only() {
        let fast = |seconds| Some(upload(MB * 10.0, 100.0 * MB, seconds, Some(MB)));
        assert_eq!(target(Stage::Uploading, 60, BLOCK, fast(9)), 840);
        assert_eq!(target(Stage::Uploading, 60, BLOCK, fast(10)), 90 + BLOCK);
        let none = Some(upload(MB, 100.0 * MB, 30, None));
        assert_eq!(target(Stage::Uploading, 60, BLOCK, none), 840);
        let stuck = Some(upload(MB, 100.0 * MB, 30, Some(0.0)));
        assert_eq!(target(Stage::Uploading, 60, BLOCK, stuck), 840);
    }

    #[test]
    fn over_tor_it_turns_to_the_speed_and_stays_steady() {
        let shown = run(253.0, 0.25, 60, 1_400);
        let left = |s: usize| shown[s - 1].left;
        assert!(left(1) >= 898 && left(1) <= 900);
        assert!(left(60) <= 840);
        let near = |s: usize, want: u64| left(s).abs_diff(want) * 5 <= want;
        let truth = |s: f64| (253.0_f64 - 0.25 * (s - 60.0)).max(0.0) as u64 * 4 + BLOCK;
        assert!(near(400, truth(400.0)), "{}", left(400));
        assert!(near(1_000, truth(1_000.0)), "{}", left(1_000));
        for pair in shown.windows(2) {
            assert!(
                pair[1].left <= (pair[0].left.max(60) as f64 * 1.003) as u64 + 1,
                "{pair:?}"
            );
            assert!(pair[1].permille >= pair[0].permille);
        }
    }

    #[test]
    fn on_a_fast_network_it_is_the_block_that_is_waited_for() {
        let shown = run(253.0, 25.0, 5, 120);
        let last = shown.last().unwrap();
        assert!(
            last.left >= BLOCK && last.left <= BLOCK + 1,
            "{}",
            last.left
        );
        assert!(last.permille < 1000);
    }

    #[test]
    fn a_stall_raises_it_no_faster_than_a_fifth_a_minute() {
        let size = (253.0 * MB) as u64;
        let sent = |second: u64| ((5.0 * MB) as u64 * second.min(40)).min(size);
        let seen = play(size, BLOCK, 600, |_| Stage::Uploading, sent);
        let after_burst = seen[39].left;
        assert!(after_burst <= 160 + BLOCK, "{after_burst}");
        let end = seen[599].left;
        assert!(end > after_burst, "{end} after {after_burst}");
        for (i, pair) in seen.windows(61).map(|w| (w[0], w[60])).enumerate() {
            assert!(
                pair.1.left <= (pair.0.left.max(60) as f64 * 1.21) as u64 + 1,
                "{i} {pair:?}"
            );
        }
    }

    #[test]
    fn the_speed_is_the_guess_first_and_the_measure_by_and_by() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let pace = Pace::new(t0, 0, 300_000_000, 600);
        let (sent, speed) = pace.read(0, t0, at(0));
        assert_eq!((sent, speed), (0, 500_000.0));
        let (sent, speed) = pace.read(0, t0, at(60));
        assert_eq!(sent, 30_000_000);
        assert_eq!(speed, 500_000.0);
        let (sent, speed) = pace.read(0, t0, at(190));
        assert_eq!(sent, 45_000_000);
        assert!(
            speed < 500_000.0 / 2.0 && speed > 500_000.0 / 3.0,
            "{speed}"
        );
        let (_, fast) = pace.read(1_000_000_000, at(600), at(600));
        assert!(fast > 1_400_000.0 && fast < 1_600_000.0, "{fast}");
    }

    #[test]
    fn the_first_guess_spreads_over_five_minutes_at_least() {
        let t0 = Instant::now();
        let (_, speed) = Pace::new(t0, 0, 300_000_000, 10).read(0, t0, t0);
        assert_eq!(speed, 1_000_000.0);
    }

    #[test]
    fn on_mutinynet_over_tor_it_falls_steadily_from_fifteen_minutes() {
        let shown = mutinynet();
        let left = |s: usize| shown[s - 1].left;
        assert!(left(1) >= 898 && left(1) <= 900);
        assert!(shown.iter().all(|s| s.left <= 900));
        for (i, w) in shown.windows(61).enumerate() {
            let (before, after) = (w[0].left.max(60), w[60].left);
            assert!(
                after * 100 <= before * 125 + 100,
                "{i}: {before} then {after}"
            );
        }
        for second in [130, 200, 300, 400, 500] {
            let truth = 670 - second as u64;
            let said = left(second);
            assert!(
                said <= truth * 2 + 60 && said * 2 + 60 >= truth,
                "{second}: said {said}, took {truth}"
            );
        }
        assert!(left(660) <= 60, "{}", left(660));
        for pair in shown.windows(2) {
            assert!(pair[1].permille >= pair[0].permille);
        }
    }

    #[test]
    fn a_funding_waiting_past_a_block_is_overdue_not_a_frozen_figure() {
        let t0 = Instant::now();
        let mut track = Track::default();
        let mut at = |second: u64, confirmations: u32| {
            let now = t0 + Duration::from_secs(second);
            let stage = Stage::Confirming { confirmations };
            track.eta((now, 700 + second), stage, 30, None, 0)
        };
        let fresh = at(0, 0);
        assert!(!fresh.overdue);
        assert_eq!(fresh.seconds_left, 30);
        assert_eq!(at(10, 0).seconds_left, 20);
        assert!(!at(30, 0).overdue);
        let late = at(31, 0);
        assert!(late.overdue);
        assert_eq!(late.seconds_left, 1);
        assert!(at(500, 0).overdue);
        let buried = at(501, 1);
        assert!(!buried.overdue);
        assert!(!at(520, 0).overdue);
    }

    #[test]
    fn the_bar_never_goes_back_nor_fills() {
        let mut shown = None;
        let mut last = 0;
        for (elapsed, target) in [
            (0, 900),
            (30, 870),
            (60, 4_000),
            (90, 100),
            (120, 1),
            (900, 0),
        ] {
            let next = settle(shown, target, elapsed);
            assert!(next.permille >= last && next.permille <= 990, "{next:?}");
            last = next.permille;
            shown = Some(next);
        }
    }
}
