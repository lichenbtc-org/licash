//! What a client spends reading 1,000 inbox entries, as the feed's JSON
//! and as an inbox batch: decoding, then the ECDH and tag of each entry.
//! Run by hand: `cargo test --locked --release -p licash-wallet --test
//! inbox_performance -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use licash::{
    address::{Ephemeral, OwnerKeys},
    crypto::Point,
};
use licash_api::{
    inbox::{self, batches::Batch, Entry, Feed},
    Hex,
};

const ENTRIES: usize = 1000;
const ROUNDS: usize = 15;
const NUMBER: u64 = 1_790_000_000_000;
const MINE_EVERY: usize = 50;

fn entries(owner: &OwnerKeys) -> Vec<Entry> {
    let mine = owner.address();
    let others = OwnerKeys::from_seed(&[9; 32]).unwrap().address();
    (0..ENTRIES)
        .map(|i| {
            let ephemeral = Ephemeral::random();
            let to = if i % MINE_EVERY == 0 { &mine } else { &others };
            Entry {
                seq: NUMBER * inbox::batches::WIDTH + i as u64,
                ephemeral: Hex(ephemeral.public().0.to_vec()),
                tag: Hex(inbox::tag(&ephemeral.shared(to).unwrap()).to_vec()),
            }
        })
        .collect()
}

fn matching(owner: &OwnerKeys, entries: &[Entry]) -> Vec<u64> {
    let scan = owner.scan_key();
    entries
        .iter()
        .filter_map(|entry| {
            let (ephemeral, tag) = entry.decode().ok()?;
            let shared = scan.shared(&Point(ephemeral)).ok()?;
            (inbox::tag(&shared) == tag).then_some(entry.seq)
        })
        .collect()
}

fn legacy(owner: &OwnerKeys, body: &[u8]) -> (Duration, Duration, Vec<u64>) {
    let start = Instant::now();
    let feed: Feed = serde_json::from_slice(body).unwrap();
    let decoded = start.elapsed();
    let mine = matching(owner, &feed.entries);
    (decoded, start.elapsed(), mine)
}

fn batch(owner: &OwnerKeys, body: &[u8]) -> (Duration, Duration, Vec<u64>) {
    let start = Instant::now();
    let batch = Batch::decode(NUMBER, body).unwrap();
    let decoded = start.elapsed();
    let mine = matching(owner, &batch.entries);
    (decoded, start.elapsed(), mine)
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() / 2]
}

fn report(
    name: &str,
    bytes: usize,
    run: impl Fn() -> (Duration, Duration, Vec<u64>),
    expected: &[u64],
) {
    run();
    let mut decodes = Vec::new();
    let mut totals = Vec::new();
    for _ in 0..ROUNDS {
        let (decode, total, mine) = run();
        assert_eq!(mine, expected, "{name} found other entries");
        decodes.push(decode);
        totals.push(total);
    }
    let best = *totals.iter().min().unwrap();
    println!(
        "{name:8} bytes {bytes:6}  decode median {:>9.1?}  total median {:>9.1?}  total best {:>9.1?}",
        median(decodes),
        median(totals),
        best,
    );
}

#[test]
#[ignore = "a benchmark: run by hand, in release"]
fn legacy_feed_against_batch() {
    let owner = OwnerKeys::from_seed(&[1; 32]).unwrap();
    let entries = entries(&owner);
    let expected = matching(&owner, &entries);
    assert_eq!(expected.len(), ENTRIES / MINE_EVERY);

    let feed = serde_json::to_vec(&Feed {
        entries: entries.clone(),
        more: false,
    })
    .unwrap();
    let batched = Batch { next: 0, entries }.encode(NUMBER).unwrap();

    println!(
        "{ENTRIES} entries, {} of them the wallet's, {ROUNDS} rounds",
        expected.len()
    );
    report("legacy", feed.len(), || legacy(&owner, &feed), &expected);
    report(
        "batch",
        batched.len(),
        || batch(&owner, &batched),
        &expected,
    );
}
