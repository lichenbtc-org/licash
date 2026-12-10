//! How long opening a contract still takes, said once for every app: an
//! estimate that starts at [`FIRST_GUESS`], counts down with the time
//! passed, and turns to the upload's own speed once ten seconds of it are
//! seen, plus the wait for Bitcoin's next block. It only rises at a pace
//! ([`DOUBLING`]), so a swing of the speed is not a swing of the figure.
//! Kept in memory only, as the traffic it is told from.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What opening a contract is said to take before its upload says more, in
/// seconds: a tester's took under four minutes with the confirmation after
/// it, and over Tor ten.
pub const FIRST_GUESS: u64 = 15 * 60;

/// The seconds of upload after which its speed is believed.
const SPEED_AFTER: u64 = 10;

/// The seconds a speed is remembered for: a sample counts for half of it
/// that long after.
const SPEED_MEMORY: f64 = 10.0;

/// The shortest span a speed is sampled over, in seconds.
const SAMPLE: Duration = Duration::from_secs(1);

/// In how many seconds the figure may double, at most: it falls as fast as
/// it is told, and rises no faster.
const DOUBLING: f64 = 30.0;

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

/// The speed of an upload in bytes a second, smoothed: each span of at
/// least a second is blended into it by how long it lasted, so that a
/// stall pulls it down as it goes on and a burst does not set it.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    rate: Option<f64>,
    at: Instant,
    bytes: u64,
    total: u64,
}

impl Pace {
    /// A pace from `now`, `total` bytes in.
    pub fn new(now: Instant, total: u64) -> Self {
        Self {
            rate: None,
            at: now,
            bytes: total,
            total,
        }
    }

    /// `total` bytes are in at `now`.
    pub fn sample(&mut self, total: u64, now: Instant) {
        self.total = total;
        if now.saturating_duration_since(self.at) >= SAMPLE {
            self.rate = self.speed(now);
            self.at = now;
            self.bytes = total;
        }
    }

    /// The speed at `now`, the bytes since the last sample counting for the
    /// time since it: none before a first span has passed.
    pub fn speed(&self, now: Instant) -> Option<f64> {
        let span = now.saturating_duration_since(self.at).as_secs_f64();
        if span < SAMPLE.as_secs_f64() {
            return self.rate;
        }
        let latest = self.total.saturating_sub(self.bytes) as f64 / span;
        Some(match self.rate {
            None => latest,
            Some(rate) => rate + (latest - rate) * (1.0 - (-span / SPEED_MEMORY).exp()),
        })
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
/// than doubled for every [`DOUBLING`] seconds gone, and at least a second.
pub fn settle(previous: Option<Shown>, target: u64, elapsed: u64) -> Shown {
    let (limit, before) = match previous {
        None => (target, 0),
        Some(p) => {
            let gone = elapsed.saturating_sub(p.at);
            let counted = p.left.saturating_sub(gone);
            let grown = (p.left.max(60) as f64 * (gone as f64 / DOUBLING).exp2()) as u64;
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

static PACES: LazyLock<Mutex<HashMap<[u8; 32], Pace>>> = LazyLock::new(Mutex::default);
static SHOWN: LazyLock<Mutex<HashMap<[u8; 32], Shown>>> = LazyLock::new(Mutex::default);

/// Opening `id` has `total` bytes sent and got in all.
pub(super) fn counted(id: &[u8; 32], total: u64) {
    let now = Instant::now();
    let mut all = PACES.lock().unwrap_or_else(PoisonError::into_inner);
    let pace = all.entry(*id).or_insert_with(|| Pace::new(now, total));
    pace.sample(total, now);
}

/// The time left of opening `id`, asked for at `created_at` (seconds since
/// the Unix epoch), at `stage`, where a block takes `block_seconds`: what
/// its upload sends in all is `guess` until its hub says.
pub fn eta(id: &[u8; 32], created_at: i64, stage: Stage, block_seconds: u64, guess: u64) -> Eta {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let elapsed = now.saturating_sub(u64::try_from(created_at).unwrap_or(0));
    let upload = super::driver::traffic(id).map(|t| Upload {
        bytes: t.bytes,
        expected: t.expected.unwrap_or(guess).max(t.bytes),
        seconds: t.since.elapsed().as_secs(),
        speed: PACES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .and_then(|p| p.speed(Instant::now())),
    });
    let target = target(stage, elapsed, block_seconds, upload);
    let mut all = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let shown = settle(all.get(id).copied(), target, elapsed);
    all.insert(*id, shown);
    Eta {
        seconds_left: shown.left,
        permille: shown.permille,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// An upload of `size` MB at `rate` MB/s from second `start`, one
    /// second at a time to second `until`: what is shown each second.
    fn run(size: f64, rate: f64, start: u64, until: u64) -> Vec<Shown> {
        let t0 = Instant::now();
        let mut pace = Pace::new(t0, 0);
        let mut shown = None;
        let mut all = Vec::new();
        for second in 1..=until {
            let now = t0 + Duration::from_secs(second);
            let sent = (rate * MB * (second.saturating_sub(start)) as f64).min(size * MB);
            pace.sample(sent as u64, now);
            let (stage, up) = if second < start {
                (Stage::Early, None)
            } else if sent >= size * MB {
                (
                    Stage::Late,
                    Some(upload(sent, size * MB, second - start, pace.speed(now))),
                )
            } else {
                (
                    Stage::Uploading,
                    Some(upload(sent, size * MB, second - start, pace.speed(now))),
                )
            };
            let next = settle(shown, target(stage, second, BLOCK, up), second);
            shown = Some(next);
            all.push(next);
        }
        all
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
        // Ten seconds of upload in, the rest at 0.25 MB/s: about 1,000 s,
        // then the block.
        let near = |s: usize, want: u64| left(s).abs_diff(want) * 10 <= want;
        assert!(
            near(400, (253.0 - 0.25 * 340.0) as u64 * 4 + BLOCK),
            "{}",
            left(400)
        );
        assert!(
            near(
                1_000,
                (253.0_f64 - 0.25 * 940.0).max(0.0) as u64 * 4 + BLOCK
            ),
            "{}",
            left(1_000)
        );
        for pair in shown.windows(2) {
            assert!(
                pair[1].left <= (pair[0].left.max(60) as f64 * 1.03) as u64 + 1,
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
    fn a_stall_raises_it_no_faster_than_a_doubling_each_half_minute() {
        let t0 = Instant::now();
        let mut pace = Pace::new(t0, 0);
        let mut shown = None;
        let mut sent = 0.0;
        let mut seen: Vec<Shown> = Vec::new();
        for second in 1..=200u64 {
            let now = t0 + Duration::from_secs(second);
            if second <= 40 {
                sent += 5.0 * MB;
            }
            pace.sample(sent as u64, now);
            let up = upload(sent, 253.0 * MB, second, pace.speed(now));
            let next = settle(
                shown,
                target(Stage::Uploading, second, BLOCK, Some(up)),
                second,
            );
            shown = Some(next);
            seen.push(next);
        }
        let after_burst = seen[39].left;
        assert!(after_burst <= 160 + BLOCK, "{after_burst}");
        let end = seen[199].left;
        assert!(end > after_burst * 2, "{end} after {after_burst}");
        for (i, pair) in seen.windows(2).enumerate() {
            assert!(pair[1].left <= pair[0].left * 2 + 1, "{i} {pair:?}");
        }
        for pair in seen[40..].windows(31).map(|w| (w[0], w[30])) {
            assert!(pair.1.left <= pair.0.left.max(60) * 2 + 1, "{pair:?}");
        }
    }

    #[test]
    fn the_speed_blends_spans_by_their_length() {
        let t0 = Instant::now();
        let mut pace = Pace::new(t0, 0);
        assert_eq!(pace.speed(t0 + Duration::from_millis(500)), None);
        pace.sample(1_000_000, t0 + Duration::from_secs(1));
        assert_eq!(pace.speed(t0 + Duration::from_secs(1)), Some(1_000_000.0));
        pace.sample(1_000_000, t0 + Duration::from_secs(11));
        let slowed = pace.speed(t0 + Duration::from_secs(11)).unwrap();
        assert!(slowed < 370_000.0 && slowed > 365_000.0, "{slowed}");
        let pending = pace.speed(t0 + Duration::from_secs(41)).unwrap();
        assert!(pending < slowed, "{pending}");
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
