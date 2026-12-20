//! A wallet collecting from hubs that serve their inbox as a head of the
//! latest entries and shared batches of the older, never by asking after
//! an entry: what it reads, what it takes, and where it stays.

#[allow(dead_code)]
mod net;
use licash_wallet::Msat;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use licash::{address::Address, spend::ChainProfile};
use licash_api::{
    inbox::{
        self,
        batches::{self, Batch, Head, FEATURE, RECENT, WIDTH},
        Entry, Feed,
    },
    Hex, Info, SpendFee,
};
use licash_wallet::{Response, Transport, Wallet};
use net::{Fault, Link, Net, HUB};

const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;

type Garble = fn(Vec<u8>) -> Vec<u8>;

/// What a hub serves of its inbox, as the test arranges it: entries by
/// the sequence numbers it gives them, a few of them real payments kept
/// at the hub in process.
#[derive(Default)]
struct Shelf {
    advertise: bool,
    entries: Vec<Entry>,
    net_seq: HashMap<u64, u64>,
    net_seen: u64,
    asked: Vec<String>,
    garbled: Vec<(String, Garble)>,
}

impl Shelf {
    fn push(&mut self, entry: Entry) {
        let last = self.entries.last().map_or(0, |e| e.seq);
        assert!(entry.seq > last, "entries are kept in order");
        self.entries.push(entry);
    }

    fn head(&self) -> Vec<u8> {
        let start = self.entries.len().saturating_sub(RECENT);
        let previous = start.checked_sub(1).map_or(0, |i| self.entries[i].seq);
        let entries = self.entries[start..].to_vec();
        Head { previous, entries }.encode().unwrap()
    }

    fn batch(&self, number: u64) -> Vec<u8> {
        let of = |e: &&Entry| e.seq / WIDTH == number;
        let entries = self.entries.iter().filter(of).cloned().collect();
        let mut next = self.entries.iter().map(|e| e.seq / WIDTH);
        let next = next.find(|n| *n > number).unwrap_or(0);
        Batch { next, entries }.encode(number).unwrap()
    }

    /// The answer at `path` of a hub serving batches, if it is one of them.
    fn local(&mut self, path: &str) -> Option<Vec<u8>> {
        if !self.advertise {
            return None;
        }
        let honest = if path == batches::HEAD {
            self.head()
        } else {
            let number = path.strip_prefix("/v1/inbox/batches/")?;
            self.batch(number.parse().ok()?)
        };
        Some(match self.garbled.iter().find(|(p, _)| p == path) {
            Some((_, garble)) => garble(honest),
            None => honest,
        })
    }

    /// `body` of a take, with its entries' numbers as the hub in process
    /// has them.
    fn translated(&self, path: &str, body: Option<Vec<u8>>) -> Option<Vec<u8>> {
        let body = body?;
        if path != inbox::TAKE {
            return Some(body);
        }
        let mut take: serde_json::Value = serde_json::from_slice(&body).unwrap();
        for payment in take["payments"].as_array_mut().unwrap() {
            let seq = payment["seq"].as_u64().unwrap();
            if let Some(real) = self.net_seq.get(&seq) {
                payment["seq"] = (*real).into();
            }
        }
        Some(serde_json::to_vec(&take).unwrap())
    }
}

/// A wallet's way onto the hub in process, which answers the inbox as
/// its [`Shelf`] says, and what else as [`Link`] does.
#[derive(Clone)]
struct Batched {
    net: Arc<Net>,
    shelf: Arc<Mutex<Shelf>>,
}

impl Transport for Batched {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let (this, url) = (self.clone(), url.to_owned());
        async move {
            let path = url.find("/v1/").map(|at| url[at..].to_owned());
            let Some(path) = path else {
                return Link(this.net.clone()).request(&url, body).await;
            };
            let (local, body, advertise) = {
                let mut shelf = this.shelf.lock().unwrap();
                shelf.asked.push(path.clone());
                (
                    shelf.local(&path),
                    shelf.translated(&path, body),
                    shelf.advertise,
                )
            };
            if let Some(body) = local {
                return Ok(Response { status: 200, body });
            }
            let mut response = Link(this.net.clone()).request(&url, body).await?;
            if path == licash_api::INFO && advertise && response.status == 200 {
                let mut info: Info = serde_json::from_slice(&response.body).unwrap();
                info.features.push(FEATURE.into());
                response.body = serde_json::to_vec(&info).unwrap();
            }
            Ok(response)
        }
    }
}

struct Rig {
    net: Arc<Net>,
    shelf: Arc<Mutex<Shelf>>,
    dir: tempfile::TempDir,
    bob: Wallet<Batched>,
}

/// Bob, at a hub that advertises batches if `advertise`.
async fn rig(advertise: bool) -> Rig {
    let net = Net::new();
    net.start(
        HUB,
        SpendFee {
            base: Msat::sats(1),
        },
    );
    let shelf = Arc::new(Mutex::new(Shelf {
        advertise,
        ..Shelf::default()
    }));
    let dir = tempfile::tempdir().unwrap();
    let transport = Batched {
        net: net.clone(),
        shelf: shelf.clone(),
    };
    let path = dir.path().join("bob.sqlite");
    let bob = Wallet::create(&path, &[2; 32], REGTEST, transport).unwrap();
    bob.add_hub(HUB).await.unwrap();
    Rig {
        net,
        shelf,
        dir,
        bob,
    }
}

fn stranger() -> Address {
    licash::address::OwnerKeys::from_seed(&[0xee; 32])
        .unwrap()
        .address()
}

impl Rig {
    fn new_wallet(&self) -> Wallet<Batched> {
        let transport = Batched {
            net: self.net.clone(),
            shelf: self.shelf.clone(),
        };
        Wallet::create(
            &self.dir.path().join("fresh.sqlite"),
            &[17; 32],
            REGTEST,
            transport,
        )
        .unwrap()
        .with_new_seed()
    }

    /// Entries `seqs`, nobody's: their tags and keys fit no payee.
    fn fill(&self, seqs: impl IntoIterator<Item = u64>) {
        let mut shelf = self.shelf.lock().unwrap();
        for seq in seqs {
            shelf.push(Entry {
                seq,
                ephemeral: Hex(vec![2; 33]),
                tag: Hex(vec![0; inbox::TAG]),
            });
        }
    }

    /// A payment of `sats` to `to` kept as entry `seq`.
    fn keep(&self, seq: u64, to: &Address, sats: u64) {
        self.net.pay_kept(HUB, to, sats, to);
        let mut shelf = self.shelf.lock().unwrap();
        let after = shelf.net_seen;
        let seen = self
            .net
            .serve(&format!("{HUB}{}", inbox::feed(after)), None);
        let feed: Feed = serde_json::from_slice(&seen.unwrap().body).unwrap();
        assert_eq!(feed.entries.len(), 1);
        let real = &feed.entries[0];
        shelf.net_seen = real.seq;
        shelf.net_seq.insert(seq, real.seq);
        shelf.push(Entry {
            seq,
            ephemeral: real.ephemeral.clone(),
            tag: real.tag.clone(),
        });
    }

    fn garble(&self, path: &str, garble: Garble) {
        let mut shelf = self.shelf.lock().unwrap();
        shelf.garbled.push((path.into(), garble));
    }

    fn heal(&self) {
        self.shelf.lock().unwrap().garbled.clear();
    }

    /// The inbox paths asked since the last time, none left.
    fn asked(&self) -> Vec<String> {
        let mut shelf = self.shelf.lock().unwrap();
        let asked = std::mem::take(&mut shelf.asked);
        asked
            .into_iter()
            .filter(|p| p.starts_with(inbox::INBOX))
            .collect()
    }

    /// Where Bob's inbox is looked through from.
    fn cursor(&self) -> i64 {
        let db = rusqlite::Connection::open(self.dir.path().join("bob.sqlite")).unwrap();
        let sql = "SELECT COALESCE(inbox_after, 0) FROM hubs";
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    }
}

fn takes(asked: &[String]) -> usize {
    asked.iter().filter(|p| *p == inbox::TAKE).count()
}

fn numbers(asked: &[String]) -> Vec<u64> {
    let read = |p: &String| p.strip_prefix("/v1/inbox/batches/")?.parse().ok();
    asked.iter().filter_map(read).collect()
}

fn precise(asked: &[String]) -> bool {
    asked.iter().any(|p| p.contains("?after="))
}

fn sats(amounts: &[u64]) -> Vec<Msat> {
    amounts.iter().map(|a| Msat::sats(*a)).collect()
}

fn amounts(collected: &licash_wallet::Inboxed) -> Vec<Msat> {
    let mut amounts: Vec<Msat> = collected.received.iter().map(|r| r.amount).collect();
    amounts.sort();
    amounts
}

#[tokio::test]
async fn a_new_seed_starts_at_the_head_and_keeps_its_place_after_reopening() {
    let rig = rig(true).await;
    rig.fill(1000..1020);
    let wallet = rig.new_wallet();
    wallet.add_hub(HUB).await.unwrap();
    assert_eq!(rig.asked(), [batches::HEAD]);
    rig.keep(1020, &wallet.address(), 4);
    drop(wallet);
    let wallet = Wallet::open(
        &rig.dir.path().join("fresh.sqlite"),
        Batched {
            net: rig.net.clone(),
            shelf: rig.shelf.clone(),
        },
    )
    .unwrap();
    wallet.add_hub(HUB).await.unwrap();
    assert_eq!(amounts(&wallet.collect_inbox().await.unwrap()), sats(&[4]));
    let asked = rig.asked();
    assert!(numbers(&asked).is_empty());
    assert_eq!(asked.iter().filter(|p| *p == batches::HEAD).count(), 1);
}

#[tokio::test]
async fn an_exposed_address_or_a_failed_initial_head_keeps_all_history() {
    for exposed in [true, false] {
        let rig = rig(true).await;
        let wallet = rig.new_wallet();
        if exposed {
            rig.keep(1000, &wallet.address(), 4);
        } else {
            rig.garble(batches::HEAD, truncated);
        }
        wallet.add_hub(HUB).await.unwrap();
        if !exposed {
            rig.heal();
            wallet.add_hub(HUB).await.unwrap();
            rig.keep(1000, &wallet.address(), 4);
        }
        assert_eq!(rig.asked().len(), usize::from(!exposed));
        rig.fill(1001..1020);
        assert_eq!(amounts(&wallet.collect_inbox().await.unwrap()), sats(&[4]));
    }
}

#[tokio::test]
async fn a_few_entries_are_read_from_the_head_alone() {
    let rig = rig(true).await;
    let bob = rig.bob.address();
    rig.keep(1000, &bob, 8);
    rig.fill([1001]);
    rig.keep(1002, &bob, 4);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.failed.is_empty(), "{collected:?}");
    assert_eq!(amounts(&collected), sats(&[4, 8]));
    let asked = rig.asked();
    assert_eq!(asked[0], batches::HEAD, "{asked:?}");
    assert!(numbers(&asked).is_empty(), "{asked:?}");
    assert!(!precise(&asked), "{asked:?}");
    assert_eq!(takes(&asked), 2);
    assert_eq!(rig.cursor(), 1002);

    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.received.is_empty() && collected.failed.is_empty());
    assert_eq!(rig.asked(), [batches::HEAD]);
}

#[tokio::test]
async fn entries_before_the_head_are_read_from_their_batch_and_taken_once() {
    let rig = rig(true).await;
    let bob = rig.bob.address();
    rig.keep(1001, &bob, 8);
    rig.fill([1002, 1003, 1004, 1005, 1006, 1007, 1008, 1009]);
    rig.keep(1010, &bob, 4);
    rig.fill([1011]);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.failed.is_empty(), "{collected:?}");
    assert_eq!(amounts(&collected), sats(&[4, 8]));
    let asked = rig.asked();
    assert!(numbers(&asked).contains(&1), "{asked:?}");
    assert!(!precise(&asked), "{asked:?}");
    assert_eq!(
        takes(&asked),
        2,
        "the entry in the batch and the head, once"
    );
    assert_eq!(rig.cursor(), 1011);
}

#[tokio::test]
async fn batches_are_followed_by_their_next_across_gaps() {
    let rig = rig(true).await;
    let bob = rig.bob.address();
    rig.keep(1000, &bob, 8);
    rig.keep(5001, &bob, 4);
    rig.fill(9000..9008);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.failed.is_empty(), "{collected:?}");
    assert_eq!(amounts(&collected), sats(&[4, 8]));
    let asked = rig.asked();
    let read = numbers(&asked);
    assert!(read.contains(&1) && read.contains(&5), "{asked:?}");
    for empty in [2, 3, 4, 6, 7, 8] {
        assert!(
            !read.contains(&empty),
            "batch {empty} is no one's: {asked:?}"
        );
    }
    assert!(!precise(&asked), "{asked:?}");
    assert_eq!(rig.cursor(), 9007);
}

#[tokio::test]
async fn what_is_not_the_wallets_is_filtered_without_asking_the_hub() {
    let rig = rig(true).await;
    rig.keep(1000, &stranger(), 4);
    rig.fill([1001]);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.received.is_empty() && collected.failed.is_empty());
    let asked = rig.asked();
    assert_eq!(takes(&asked), 0, "{asked:?}");
    assert_eq!(rig.cursor(), 1001, "passed");

    rig.keep(1002, &stranger(), 4);
    rig.keep(1003, &rig.bob.address(), 8);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert_eq!(amounts(&collected), sats(&[8]));
    assert_eq!(takes(&rig.asked()), 1, "only the wallet's own");
}

#[tokio::test]
async fn the_cursor_stays_while_a_take_or_an_ack_is_lost_and_moves_once_they_are_done() {
    let rig = rig(true).await;
    rig.keep(1000, &rig.bob.address(), 8);
    rig.net.fail(inbox::TAKE, Fault::Lost);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.received.is_empty());
    assert_eq!(collected.failed.len(), 1, "{collected:?}");
    assert_eq!(rig.cursor(), 0);
    assert_eq!(rig.net.kept(HUB), (1, 0));

    let collected = rig.bob.collect_inbox().await.unwrap();
    assert_eq!(amounts(&collected), sats(&[8]));
    assert_eq!(rig.cursor(), 1000);
    assert_eq!(rig.net.kept(HUB), (1, 1));

    rig.keep(1001, &rig.bob.address(), 4);
    rig.net.fail(inbox::ACK, Fault::Lost);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert_eq!(amounts(&collected), sats(&[4]));
    assert_eq!(collected.failed.len(), 1, "{collected:?}");
    assert_eq!(rig.net.kept(HUB), (2, 1));

    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.received.is_empty() && collected.failed.is_empty());
    assert_eq!(rig.net.kept(HUB), (2, 2));
    assert_eq!(rig.cursor(), 1001);
}

fn truncated(mut body: Vec<u8>) -> Vec<u8> {
    body.pop();
    body
}

fn empty(_: Vec<u8>) -> Vec<u8> {
    Vec::new()
}

fn counting_more(mut body: Vec<u8>) -> Vec<u8> {
    body[9] += 1;
    body
}

fn legacy(_: Vec<u8>) -> Vec<u8> {
    serde_json::to_vec(&Feed::default()).unwrap()
}

fn rows_swapped(mut body: Vec<u8>) -> Vec<u8> {
    let (first, second) = (body[10..55].to_vec(), body[55..100].to_vec());
    body[10..55].copy_from_slice(&second);
    body[55..100].copy_from_slice(&first);
    body
}

fn previous_without_a_full_head(body: Vec<u8>) -> Vec<u8> {
    let mut head = Head::decode(&body).unwrap();
    head.previous = 500;
    head.encode().unwrap()
}

fn another_number(_: Vec<u8>) -> Vec<u8> {
    Batch::default().encode(2).unwrap()
}

fn next_not_after(body: Vec<u8>) -> Vec<u8> {
    let batch = Batch::decode(1, &body).unwrap();
    Batch { next: 1, ..batch }.encode(1).unwrap()
}

async fn fails_closed(rig: &Rig, owed: &[u64]) {
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.received.is_empty(), "{collected:?}");
    assert!(!collected.failed.is_empty(), "{collected:?}");
    let asked = rig.asked();
    assert_eq!(takes(&asked), 0, "{asked:?}");
    assert!(!precise(&asked), "{asked:?}");
    assert_eq!(rig.cursor(), 0);
    rig.heal();
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.failed.is_empty(), "{collected:?}");
    assert_eq!(amounts(&collected), sats(owed));
}

#[tokio::test]
async fn a_malformed_head_fails_the_hub_without_moving_the_cursor() {
    let cases: [(&str, Garble); 6] = [
        ("truncated", truncated),
        ("empty", empty),
        ("counting more", counting_more),
        ("the feed of before", legacy),
        ("rows out of order", rows_swapped),
        (
            "a predecessor without a full head",
            previous_without_a_full_head,
        ),
    ];
    for (name, garble) in cases {
        let rig = rig(true).await;
        let bob = rig.bob.address();
        rig.keep(1000, &bob, 8);
        rig.keep(1001, &bob, 4);
        rig.garble(batches::HEAD, garble);
        println!("head: {name}");
        fails_closed(&rig, &[4, 8]).await;
    }
}

#[tokio::test]
async fn a_malformed_batch_fails_the_hub_without_moving_the_cursor() {
    let cases: [(&str, Garble); 5] = [
        ("truncated", truncated),
        ("empty", empty),
        ("another number", another_number),
        ("a next not after it", next_not_after),
        ("the feed of before", legacy),
    ];
    for (name, garble) in cases {
        let rig = rig(true).await;
        rig.keep(1000, &rig.bob.address(), 8);
        rig.fill(5000..5008);
        rig.garble(&batches::path(1), garble);
        println!("batch: {name}");
        fails_closed(&rig, &[8]).await;
    }
}

#[tokio::test]
async fn a_wallet_catching_up_reads_each_batch_once_and_then_only_the_head() {
    let rig = rig(true).await;
    let bob = rig.bob.address();
    rig.keep(1000, &bob, 8);
    rig.keep(2000, &bob, 4);
    rig.keep(3000, &bob, 2);
    rig.fill(4000..4008);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.failed.is_empty(), "{collected:?}");
    assert_eq!(amounts(&collected), sats(&[2, 4, 8]));
    let asked = rig.asked();
    let mut read = numbers(&asked);
    read.retain(|n| *n != 0);
    assert_eq!(read, [1, 2, 3], "{asked:?}");
    assert!(!precise(&asked), "{asked:?}");

    rig.keep(4008, &bob, 1);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert_eq!(amounts(&collected), sats(&[1]));
    assert_eq!(rig.asked()[0], batches::HEAD);
    rig.fill([4009]);
    rig.bob.collect_inbox().await.unwrap();
    assert_eq!(rig.asked(), [batches::HEAD], "live: the head alone");
    assert_eq!(rig.cursor(), 4009);
}

#[tokio::test]
async fn a_hub_restarting_with_numbers_far_on_leaves_no_batches_to_read_between() {
    let rig = rig(true).await;
    let bob = rig.bob.address();
    rig.keep(1000, &bob, 8);
    rig.fill(1001..1009);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert_eq!(amounts(&collected), sats(&[8]));
    assert_eq!(rig.cursor(), 1008);
    rig.asked();

    rig.net.restart(HUB);
    rig.keep(30000, &bob, 4);
    rig.fill(30001..30015);
    rig.keep(30015, &bob, 2);
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.failed.is_empty(), "{collected:?}");
    assert_eq!(amounts(&collected), sats(&[2, 4]));
    let asked = rig.asked();
    let mut read = numbers(&asked);
    read.sort();
    read.dedup();
    assert!(read.contains(&30), "{asked:?}");
    assert!(read.iter().all(|n| *n == 1 || *n == 30), "{asked:?}");
    assert!(!precise(&asked), "{asked:?}");
    assert_eq!(rig.cursor(), 30015);

    rig.fill(40000..40003);
    rig.bob.collect_inbox().await.unwrap();
    assert_eq!(rig.asked(), [batches::HEAD], "the head covers a short gap");
}

#[tokio::test]
async fn extra_codes_share_the_closed_batches_the_wallet_reads() {
    let rig = rig(true).await;
    let (shop, tips) = (
        rig.bob.add_code("shop").await.unwrap(),
        rig.bob.add_code("tips").await.unwrap(),
    );
    rig.keep(1000, &rig.bob.address(), 8);
    rig.keep(1001, &shop.address, 16);
    rig.keep(1002, &tips.address, 24);
    rig.fill(5000..5008);
    rig.asked();
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert!(collected.failed.is_empty(), "{collected:?}");
    assert!(collected.codes.failed.is_empty(), "{collected:?}");
    assert_eq!(amounts(&collected), sats(&[8]));
    let mut at: Vec<(u32, Msat)> = collected
        .codes
        .received
        .iter()
        .map(|(i, r)| (*i, r.amount))
        .collect();
    at.sort();
    assert_eq!(
        at,
        [(shop.index, Msat::sats(16)), (tips.index, Msat::sats(24))]
    );
    let asked = rig.asked();
    let once = numbers(&asked).iter().filter(|n| **n == 1).count();
    assert_eq!(once, 1, "the closed batch, once for all three: {asked:?}");
    assert!(!precise(&asked), "{asked:?}");
}

#[tokio::test]
async fn a_hub_not_advertising_batches_is_asked_after_entries_as_before() {
    let rig = rig(false).await;
    rig.net
        .pay_kept(HUB, &rig.bob.address(), 8, &rig.bob.address());
    let collected = rig.bob.collect_inbox().await.unwrap();
    assert_eq!(amounts(&collected), sats(&[8]));
    let asked = rig.asked();
    assert!(precise(&asked), "{asked:?}");
    assert!(!asked.iter().any(|p| p == batches::HEAD), "{asked:?}");
    assert!(numbers(&asked).is_empty(), "{asked:?}");
    assert_eq!(rig.cursor(), 1000);
}
