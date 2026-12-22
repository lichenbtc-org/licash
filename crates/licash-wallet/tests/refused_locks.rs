//! A lock request or a signed send its hub refused may be at the hub, with
//! its owners' signatures: the wallet keeps its notes reserved, asks the
//! hub to void the request, and a recovery that claims what remains is
//! owed it in full whatever the hub cites.

#[allow(dead_code)]
mod net;

use std::sync::{Arc, Mutex};

use licash::{
    address::OwnerKeys,
    authorization::SignedProposal,
    base::{Base, ChainTerms, Close, Fees, GraphTerms, Limits, Parts as BaseParts, Party, Recipe},
    chain::{Chain as Headers, Checkpoint},
    claim::{Context, Item, Parts, Source, UnsignedClaim},
    note::Keyset,
    recovery::{self, Evidence, Filing, Format, Publication, SourceWitness, Witness},
    request::Request,
    spend::{lock_hash, ChainProfile},
};
use licash_api::{Code, SpendFee};
use licash_wallet::{
    Blocks, ClaimNote, ClaimSlot, Error, LockClaim, LockState, Msat, Uncertified, Wallet,
};
use net::{Fault, Link, Net, View, HUB};
use std::sync::atomic::Ordering::SeqCst;

const FEE: SpendFee = SpendFee {
    base: Msat::sats(2),
};
const PREIMAGE: [u8; 32] = [7; 32];
const CONTRACT: [u8; 32] = [7; 32];

struct Party_ {
    dir: tempfile::TempDir,
    wallet: Wallet<Link>,
}

async fn party(net: &Arc<Net>, seed: u8) -> Party_ {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("w.sqlite"),
        &[seed; 32],
        ChainProfile::Core30DefaultRegtest,
        Link(net.clone()),
    )
    .unwrap();
    wallet.add_hub(HUB).await.unwrap();
    Party_ { dir, wallet }
}

/// Alice holding one note of 12, which a lock of 10 (fee 2) spends whole.
async fn setup() -> (Arc<Net>, Party_, Party_) {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    alice
        .wallet
        .receive(&net.pay(HUB, &alice.wallet.address(), 12))
        .unwrap();
    (net, alice, bob)
}

fn available(wallet: &Wallet<Link>) -> Msat {
    wallet.balance().unwrap()[0].available
}

/// How often the hub was asked for `path`.
fn asked(net: &Net, path: &str) -> usize {
    let url = format!("{HUB}{path}");
    net.asked
        .lock()
        .unwrap()
        .iter()
        .filter(|(u, _)| *u == url)
        .count()
}

fn base(keyset: Keyset, checkpoint: Checkpoint) -> Base {
    base_of(recovery::TX_LOCK_FROM, keyset, checkpoint)
}

fn base_of(id: u32, keyset: Keyset, checkpoint: Checkpoint) -> Base {
    let key =
        |n: u8| licash::crypto::x_only_pub(OwnerKeys::from_seed(&[n; 32]).unwrap().spend_secret());
    let party = |n: u8| Party {
        funding: key(n),
        payment: key(n + 1),
        delayed: key(n + 2),
        payout_script: [&[0x51, 0x20][..], &key(n + 3)[..]].concat(),
    };
    assert!(recovery::reserve_free(id));
    let mut deposit = [31; 36];
    deposit[32..].copy_from_slice(&7u32.to_le_bytes());
    Base::new(BaseParts {
        nonce: [53; 32],
        holder_wots: [5; 32],
        funded: [1; 32],
        claim_key: key(30),
        keyset,
        deposit,
        cap: 1_000,
        parties: [party(10), party(20)],
        graph: GraphTerms {
            id,
            unit_sats: 1,
            bits: 21,
            low_bits: 9,
            deposit_units: 4,
            close_height: 1_000,
            reserve_alice: 0,
            reserve_hub: 100_000,
            to_self_delay: 6,
            commit_fee: 1_000,
            presign_fee: 1_000,
            dust: 330,
            delta: 6,
            delta_prime: 6,
            deadline_margin: 8,
            request_height: 800,
            response_window: 12,
            publication_window: 3,
            contest_window: 12,
            assert_window: 12,
            challenge_window: 24,
            answer_window: 12,
        },
        recipe: Recipe {
            graph_version: 3,
            program: [11; 32],
            setup: [13; 32],
            instances: 4,
            kept: 2,
        },
        chain: ChainTerms {
            checkpoint,
            funding_depth: 1,
            work_depth: 6,
            max_headers: 1_000,
        },
        limits: Limits {
            max_transaction_bytes: 100_000,
            max_publication_bytes: 64_000,
            max_authorizations: 128,
            max_source_inputs: 128,
        },
        fees: Fees {
            max_rate_sat_per_kvb: 10_000,
            opening_fee_quote: 3_000,
        },
        close: Close {
            script: vec![],
            fee: 0,
        },
    })
    .unwrap()
}

/// The filing the holder's recovery builds of `notes` and `locks`, as
/// `apps/contracts/src/holder/recovery.rs` `build_filing` builds it.
fn filing(
    wallet: &Wallet<Link>,
    base: &Base,
    notes: &[ClaimNote],
    locks: &[LockClaim],
) -> (Request, Vec<u8>, UnsignedClaim) {
    let p = base.parts();
    let limit = p.limits.max_authorizations as usize;
    let mut locks = locks.to_vec();
    locks.sort_by_key(|r| r.id);
    let mut keys = wallet.hold_keys(notes).unwrap();
    keys.extend(locks.iter().flat_map(|r| r.keys.iter().cloned()));
    let mut authorizations: Vec<_> = keys.iter().map(|(m, _)| m.clone()).collect();
    authorizations.sort();
    let items: Vec<Item> = (notes.iter().map(|n| Item::Settled {
        message: n.note.message().clone(),
        amount: n.note.amount(),
        blinding: *n.note.blinding(),
    }))
    .chain(locks.iter().flat_map(|r| r.items.iter().cloned()))
    .collect();
    let held: Msat = (notes.iter().map(|n| n.note.amount()))
        .chain(locks.iter().map(|r| r.value))
        .fold(Msat::ZERO, Msat::saturating_add);
    let amount = p.cap.min(u32::try_from(held.sat_floor()).unwrap());
    let claim = UnsignedClaim::with_tx(
        Context {
            base: base.digest(),
            deposit: p.deposit,
            cap: p.cap,
        },
        &p.keyset,
        amount,
        Parts {
            items,
            sources: locks.iter().map(|r| r.source.clone()).collect(),
            activations: vec![],
            authorizations,
        },
        vec![],
        limit,
    )
    .unwrap();
    let publication = Publication::sign(claim, &keys, limit).unwrap();
    let filing = Filing::with_tx(
        publication,
        Witness {
            notes: notes.iter().map(|n| n.note.clone()).collect(),
            sources: locks.iter().map(|r| r.witness.clone()).collect(),
            activations: vec![],
            funded: vec![],
        },
        vec![],
    )
    .unwrap();
    let request = Request {
        amount,
        claim_digest: *filing.publication().claim().digest(),
    };
    let claim = filing.publication().claim().clone();
    (request, filing.to_bytes(Format::of(base)), claim)
}

/// The hub's chain from its checkpoint 0, as the statement reads it.
async fn read(view: &View) -> Headers {
    let tip = view.height();
    let mut headers = Vec::new();
    for h in 1..=tip {
        let hash = Blocks::hash(view, h).await.unwrap();
        let block = Blocks::block(view, &hash).await.unwrap();
        headers.push(
            bitcoin::consensus::serialize(&block.header)
                .try_into()
                .unwrap(),
        );
    }
    let checkpoint = view.checkpoint(0);
    Headers::verify(checkpoint.clone(), &checkpoint.commitment(), headers, 1_000).unwrap()
}

/// The signed lock the wallet sent, read back from its own store: what a
/// hub that refused it without recording it kept of the request.
fn sent_lock(dir: &tempfile::TempDir, keysets: &[Keyset]) -> SignedProposal {
    let db = rusqlite::Connection::open(dir.path().join("w.sqlite")).unwrap();
    let request: String = db
        .query_row("SELECT request FROM locks", [], |r| r.get(0))
        .unwrap();
    let request: licash_api::Lock = serde_json::from_str(&request).unwrap();
    let (signed, _) = request
        .decode(|id| keysets.iter().find(|k| k.id() == id))
        .unwrap();
    signed
}

/// What a recovery of `alice` claims once the hub is `blocks` deeper: its
/// notes and lock branches, and what the statement owes that claim without
/// evidence and with each of the evidence the hub finds against it and
/// `extra`.
struct Recovered {
    notes: Vec<ClaimNote>,
    locks: Vec<LockClaim>,
    clean: u32,
    /// What it owes with each of that evidence alone that the statement
    /// takes: evidence that voids nothing is refused.
    cited: Vec<u32>,
}

async fn recover(net: &Arc<Net>, alice: &Party_, blocks: u32, extra: &[Evidence]) -> Recovered {
    net.mine(HUB, blocks, None);
    let keyset = net.hub(HUB).info().keysets[0].clone();
    let view = net.view(HUB);
    let base = base(keyset.clone(), view.checkpoint(0));
    let slot = ClaimSlot {
        id: CONTRACT,
        keyset: *keyset.id(),
        cap: 1_000,
        max: 32,
    };
    let (notes, locks) = alice
        .wallet
        .claim_with_locks(&CONTRACT, &[slot], view.height(), None, Uncertified::Whole)
        .unwrap();
    let (request, filed, claim) = filing(&alice.wallet, &base, &notes, &locks);
    let mut found = net.hub(HUB).found(&claim).unwrap().evidence;
    found.extend(extra.iter().cloned());
    let read = read(&view).await;
    let clean = recovery::owed(&base, &request, &filed, &[], &read)
        .unwrap()
        .owed;
    let cited = found
        .iter()
        .filter_map(|e| {
            recovery::owed(&base, &request, &filed, std::slice::from_ref(e), &read).ok()
        })
        .map(|o| o.owed)
        .collect();
    Recovered {
        notes,
        locks,
        clean,
        cited,
    }
}

fn lock_of(alice: &Party_, hash: [u8; 32]) -> licash_wallet::Lock {
    let locks = alice.wallet.locks().unwrap();
    locks.into_iter().find(|l| l.hash == hash).unwrap()
}

/// A hub that refused a lock request and kept it, at a hub that voids none:
/// the wallet keeps the inputs the lock's, never asks it again, and a
/// recovery after its expiry claims its refund in full, whatever the hub
/// cites of the request it kept.
#[tokio::test]
async fn a_refused_lock_the_hub_kept_is_recovered_as_its_refund_in_full() {
    let (net, alice, bob) = setup().await;
    net.without_lock_void.store(true, SeqCst);
    net.fail(licash_api::LOCK, Fault::Belied(Code::Timing));
    let refused = alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(10),
            lock_hash(&PREIMAGE),
            None,
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Refused { .. })),
        "{refused:?}"
    );
    let lock = lock_of(&alice, lock_hash(&PREIMAGE));
    assert!(
        matches!(lock.state, LockState::Refused(_)),
        "{:?}",
        lock.state
    );
    assert_eq!(available(&alice.wallet), Msat::ZERO);
    assert_eq!(asked(&net, "/v1/lock"), 1);
    assert_eq!(asked(&net, "/v1/lock/void"), 0);
    alice.wallet.resume().await.unwrap();
    assert_eq!(
        asked(&net, "/v1/lock"),
        1,
        "a refused lock is not asked again"
    );

    let recovered = recover(&net, &alice, 30, &[]).await;
    assert!(recovered.notes.is_empty());
    assert_eq!(recovered.locks.len(), 1);
    assert!(matches!(
        recovered.locks[0].source,
        Source::OwnInputs { .. }
    ));
    assert_eq!(recovered.clean, 10);
    assert!(
        recovered.cited.iter().all(|owed| *owed == 10),
        "{:?}",
        recovered.cited
    );
}

/// Control: the lock refused as unserved is kept the same.
#[tokio::test]
async fn a_refused_lock_the_hub_never_recorded_keeps_its_inputs_and_is_recovered() {
    let (net, alice, bob) = setup().await;
    net.without_lock_void.store(true, SeqCst);
    net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let refused = alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(10),
            lock_hash(&PREIMAGE),
            None,
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Refused { .. })),
        "{refused:?}"
    );
    let sent = alice
        .wallet
        .send(HUB, &bob.wallet.address(), Msat::sats(5))
        .await;
    assert!(matches!(&sent, Err(Error::Insufficient { .. })), "{sent:?}");
    let keysets = net.hub(HUB).info().keysets;
    let kept = sent_lock(&alice.dir, &keysets);
    let cites = Evidence::Spend {
        signed: kept,
        unlock: None,
    };
    let recovered = recover(&net, &alice, 30, &[cites]).await;
    assert_eq!(recovered.locks.len(), 1);
    assert_eq!(recovered.clean, 10);
    assert!(
        recovered.cited.iter().all(|owed| *owed == 10),
        "{:?}",
        recovered.cited
    );
}

/// A signed send whose hub forgot its offer and refuses it again keeps its
/// input and its fallbacks, claimed and owed whatever the hub's ledger
/// cites of the release it holds.
#[tokio::test]
async fn a_signed_send_refused_again_keeps_its_fallbacks_claimable_and_owed() {
    let (net, alice, bob) = setup().await;
    net.fail(licash_api::RELEASE, Fault::Dropped);
    let sent = alice
        .wallet
        .send(HUB, &bob.wallet.address(), Msat::sats(5))
        .await;
    assert!(matches!(&sent, Err(Error::Pending { .. })), "{sent:?}");
    net.fail(licash_api::RELEASE, Fault::Refused(Code::UnknownOffer));
    net.fail(licash_api::OFFER, Fault::Refused(Code::Fee));
    let resumed = alice.wallet.resume().await.unwrap();
    assert_eq!(
        (resumed.abandoned.len(), resumed.pending.len()),
        (0, 1),
        "{resumed:?}"
    );
    assert_eq!(available(&alice.wallet), Msat::ZERO);

    let recovered = recover(&net, &alice, 5, &[]).await;
    assert_eq!(recovered.notes.len(), 1);
    assert_eq!(recovered.locks.len(), 1);
    assert!(matches!(recovered.locks[0].source, Source::Plain { .. }));
    // The hub's ledger shows the send released: the change is owed, the
    // payment's 7 of the input is the payee's.
    assert_eq!(recovered.clean, 12);
    assert_eq!(recovered.cited, [5]);
}

/// What a hub that cites the request of the wallet's own lock as a compact
/// signature answers an inquiry with ([`Fault::Tampered`]).
static OWN_REQUEST: Mutex<Option<Evidence>> = Mutex::new(None);

fn cites_own_request(_: &[u8]) -> Vec<u8> {
    let evidence = OWN_REQUEST.lock().unwrap().clone().unwrap();
    serde_json::to_vec(&licash_api::Evidenced::new(&[vec![evidence]])).unwrap()
}

/// A hub that refuses a lock as spent and shows the lock's own request
/// signing its input proves nothing against it: the lock is kept refused,
/// its notes not given up nor dropped.
#[tokio::test]
async fn a_refused_lock_shown_spent_by_its_own_request_signature_frees_nothing() {
    let (net, alice, bob) = setup().await;
    net.without_lock_void.store(true, SeqCst);
    let refused = {
        net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
        alice
            .wallet
            .lock(
                HUB,
                &bob.wallet.address(),
                Msat::sats(10),
                lock_hash(&[9; 32]),
                None,
            )
            .await
    };
    assert!(
        matches!(&refused, Err(Error::Refused { .. })),
        "{refused:?}"
    );
    let first = lock_of(&alice, lock_hash(&[9; 32]));
    let signed = sent_lock(&alice.dir, &net.hub(HUB).info().keysets);
    let compact = recovery::by_signature(&signed, None, &[0].into()).unwrap();
    *OWN_REQUEST.lock().unwrap() = Some(compact);
    // Refused as spent again, on a retry of the same request: a lock made
    // afresh, its answer shown as the request's own signature.
    let db = rusqlite::Connection::open(alice.dir.path().join("w.sqlite")).unwrap();
    db.execute("UPDATE locks SET refused = NULL, void_refused = NULL", [])
        .unwrap();
    net.fail(licash_api::LOCK, Fault::Refused(Code::Spent));
    net.fail(licash_api::INQUIRE, Fault::Tampered(cites_own_request));
    let again = alice.wallet.follow_lock(&first.id).await;
    assert!(matches!(&again, Err(Error::Refused { .. })), "{again:?}");
    assert_eq!(asked(&net, licash_api::INQUIRE), 1);
    let lock = lock_of(&alice, lock_hash(&[9; 32]));
    assert!(
        matches!(lock.state, LockState::Refused(_)),
        "{:?}",
        lock.state
    );
    let spent = alice.wallet.operation_notes(&lock.id).unwrap().spent;
    assert!(spent.iter().all(|n| !n.gone), "{spent:?}");
    assert_eq!(available(&alice.wallet), Msat::ZERO);
}

/// Once the hub voided the request, citing it voids no note of the refund
/// the wallet holds, and a recovery of it is owed that refund in full.
#[tokio::test]
async fn a_voided_locks_refund_is_not_voided_by_citing_its_request() {
    let (net, alice, bob) = setup().await;
    net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let refused = alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(10),
            lock_hash(&PREIMAGE),
            None,
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Refused { .. })),
        "{refused:?}"
    );
    assert!(matches!(
        lock_of(&alice, lock_hash(&PREIMAGE)).state,
        LockState::Voided(_)
    ));
    assert_eq!(available(&alice.wallet), Msat::sats(10));
    let keysets = net.hub(HUB).info().keysets;
    let cites = Evidence::Spend {
        signed: sent_lock(&alice.dir, &keysets),
        unlock: None,
    };
    let recovered = recover(&net, &alice, 30, &[cites]).await;
    assert_eq!((recovered.notes.len(), recovered.locks.len()), (1, 0));
    assert_eq!(recovered.clean, 10);
    assert!(
        recovered.cited.iter().all(|owed| *owed == 10),
        "{:?}",
        recovered.cited
    );
}

/// A hub that admitted the request it refused answers its void so, and the
/// lock goes on from the certificate it stored.
#[tokio::test]
async fn a_hub_that_admitted_the_refused_lock_leads_to_its_certificate() {
    let (net, alice, bob) = setup().await;
    net.fail(licash_api::LOCK, Fault::Belied(Code::Timing));
    let refused = alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(10),
            lock_hash(&PREIMAGE),
            None,
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Pending { .. })),
        "{refused:?}"
    );
    let lock = lock_of(&alice, lock_hash(&PREIMAGE));
    assert_eq!(lock.state, LockState::Locked);
    assert_eq!(
        bob.wallet
            .claim(HUB, &lock.id, &PREIMAGE)
            .await
            .unwrap()
            .amount,
        Msat::sats(10)
    );
    assert_eq!(
        alice.wallet.follow_lock(&lock.id).await.unwrap().state,
        LockState::Paid(PREIMAGE)
    );
}

/// A hub that refuses the void keeps the lock refused, its notes reserved,
/// and is asked nothing more.
#[tokio::test]
async fn a_void_the_hub_refuses_is_recorded_and_not_asked_again() {
    let (net, alice, bob) = setup().await;
    net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    net.fail(licash_api::LOCK_VOID, Fault::Refused(Code::Fee));
    let refused = alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(10),
            lock_hash(&PREIMAGE),
            None,
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Refused { .. })),
        "{refused:?}"
    );
    let lock = lock_of(&alice, lock_hash(&PREIMAGE));
    assert!(
        matches!(&lock.state, LockState::Refused(why) if why.contains("its void")),
        "{:?}",
        lock.state
    );
    alice.wallet.resume().await.unwrap();
    alice.wallet.follow_lock(&lock.id).await.unwrap();
    assert_eq!(asked(&net, "/v1/lock"), 1);
    assert_eq!(asked(&net, "/v1/lock/void"), 1);
    assert_eq!(available(&alice.wallet), Msat::ZERO);
}

/// A stop between the refusal and the hub's answer to the void resumes with
/// the void, and a hub that names the feature later is asked then.
#[tokio::test]
async fn an_interrupted_or_unavailable_void_is_asked_again_on_resume() {
    for lost in [true, false] {
        let (net, alice, bob) = setup().await;
        net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
        match lost {
            true => net.fail(licash_api::LOCK_VOID, Fault::Lost),
            false => net.without_lock_void.store(true, SeqCst),
        }
        let refused = alice
            .wallet
            .lock(
                HUB,
                &bob.wallet.address(),
                Msat::sats(10),
                lock_hash(&PREIMAGE),
                None,
            )
            .await;
        assert!(
            matches!(&refused, Err(Error::Refused { .. })),
            "{refused:?}"
        );
        let id = lock_of(&alice, lock_hash(&PREIMAGE)).id;
        assert!(matches!(
            lock_of(&alice, lock_hash(&PREIMAGE)).state,
            LockState::Refused(_)
        ));
        net.without_lock_void.store(false, SeqCst);
        let resumed = alice.wallet.resume().await.unwrap();
        assert!(
            matches!(resumed.locks[0].state, LockState::Voided(_)),
            "{resumed:?}"
        );
        assert_eq!(asked(&net, "/v1/lock"), 1);
        assert_eq!(
            alice.wallet.follow_lock(&id).await.unwrap().state,
            resumed.locks[0].state
        );
        assert_eq!(available(&alice.wallet), Msat::sats(10));
    }
}

/// No lock is made under the secret of one its hub refused and may hold: a
/// public preimage would void that lock's refund. A voided one is free.
#[tokio::test]
async fn a_lock_under_the_secret_of_a_refused_lock_is_refused() {
    let (net, alice, bob) = setup().await;
    net.without_lock_void.store(true, SeqCst);
    net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    let refused = alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(10),
            lock_hash(&PREIMAGE),
            None,
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Refused { .. })),
        "{refused:?}"
    );
    alice
        .wallet
        .receive(&net.pay(HUB, &alice.wallet.address(), 12))
        .unwrap();
    let again = alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(10),
            lock_hash(&PREIMAGE),
            None,
        )
        .await;
    assert!(matches!(&again, Err(Error::Invalid(_))), "{again:?}");
    assert_eq!(alice.wallet.locks().unwrap().len(), 1);
    assert_eq!(available(&alice.wallet), Msat::sats(12));

    net.without_lock_void.store(false, SeqCst);
    alice.wallet.resume().await.unwrap();
    assert!(matches!(
        lock_of(&alice, lock_hash(&PREIMAGE)).state,
        LockState::Voided(_)
    ));
    let made = alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(10),
            lock_hash(&PREIMAGE),
            None,
        )
        .await
        .unwrap();
    assert_eq!(made.state, LockState::Locked);
}

/// The lock marks of the only lock of `alice`: given up, refused, its void
/// refused, `legacy`, claimed.
type Marks = (Option<String>, Option<String>, Option<String>, i64, bool);

fn marks(alice: &Party_) -> Marks {
    let db = rusqlite::Connection::open(alice.dir.path().join("w.sqlite")).unwrap();
    db.query_row(
        "SELECT abandoned, refused, void_refused, legacy, claimed_by IS NOT NULL FROM locks",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )
    .unwrap()
}

fn sql(alice: &Party_, statements: &str) {
    let db = rusqlite::Connection::open(alice.dir.path().join("w.sqlite")).unwrap();
    db.execute_batch(statements).unwrap();
}

/// A lock of 10 that the hub refused with `fault`, then given up by an
/// earlier version, its notes freed: a hub that voids nothing meanwhile,
/// its flag left set.
async fn given_up(net: &Arc<Net>, alice: &Party_, bob: &Party_, fault: Fault) -> String {
    given_up_of(net, alice, bob, fault, PREIMAGE, Msat::sats(12)).await
}

/// [`given_up`] of the lock to `preimage`, `alice` holding `held`.
async fn given_up_of(
    net: &Arc<Net>,
    alice: &Party_,
    bob: &Party_,
    fault: Fault,
    preimage: [u8; 32],
    held: Msat,
) -> String {
    net.without_lock_void.store(true, SeqCst);
    net.fail(licash_api::LOCK, fault);
    let refused = alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(10),
            lock_hash(&preimage),
            None,
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Refused { .. })),
        "{refused:?}"
    );
    sql(
        alice,
        "UPDATE locks SET abandoned = refused, refused = NULL WHERE abandoned IS NULL;
         UPDATE notes SET spent_by = NULL, spent_kind = NULL WHERE spent_kind = 'lock';",
    );
    let lock = lock_of(alice, lock_hash(&preimage));
    assert!(matches!(lock.state, LockState::Abandoned(_)));
    assert_eq!(available(&alice.wallet), held);
    lock.id
}

/// A lock an earlier version gave up is taken on again at a hub that
/// voids requests, and the void issues its refund: its notes are spent
/// for it, the balance short of the refund's fee.
#[tokio::test]
async fn a_lock_given_up_by_an_earlier_version_is_voided_on_resume() {
    let (net, alice, bob) = setup().await;
    let id = given_up(&net, &alice, &bob, Fault::Refused(Code::Timing)).await;
    net.without_lock_void.store(false, SeqCst);
    let resumed = alice.wallet.resume().await.unwrap();
    assert!(
        matches!(resumed.locks[0].state, LockState::Voided(_)),
        "{resumed:?}"
    );
    assert_eq!(asked(&net, "/v1/lock/void"), 1);
    assert_eq!(available(&alice.wallet), Msat::sats(10));
    let notes = alice.wallet.operation_notes(&id).unwrap();
    assert_eq!(notes.spent.len(), 1);
    assert_eq!(marks(&alice).3, 1);
    alice.wallet.resume().await.unwrap();
    assert_eq!(asked(&net, "/v1/lock/void"), 1);
}

/// A void the hub refuses frees the notes again, as before, and the lock
/// is never revived nor its void asked again.
#[tokio::test]
async fn a_lock_given_up_by_an_earlier_version_whose_void_is_refused_is_freed_again() {
    let (net, alice, bob) = setup().await;
    let id = given_up(&net, &alice, &bob, Fault::Refused(Code::Timing)).await;
    net.without_lock_void.store(false, SeqCst);
    net.fail(licash_api::LOCK_VOID, Fault::Refused(Code::Fee));
    let resumed = alice.wallet.resume().await.unwrap();
    assert_eq!(resumed.abandoned.len(), 1, "{resumed:?}");
    assert_eq!(resumed.abandoned[0].0, id);
    assert!(resumed.abandoned[0].1.contains("Timing"), "{resumed:?}");
    assert_eq!(asked(&net, "/v1/lock/void"), 1);
    assert!(matches!(
        lock_of(&alice, lock_hash(&PREIMAGE)).state,
        LockState::Abandoned(_)
    ));
    assert_eq!(available(&alice.wallet), Msat::sats(12));
    let (abandoned, refused, void_refused, legacy, claimed) = marks(&alice);
    assert!(abandoned.is_some() && refused.is_none() && void_refused.is_some());
    assert_eq!((legacy, claimed), (1, false));
    alice.wallet.resume().await.unwrap();
    assert_eq!(asked(&net, "/v1/lock/void"), 1);
    assert_eq!(available(&alice.wallet), Msat::sats(12));
}

/// A hub that does not void requests leaves the lock as it was, now or on
/// any resume, until it names the feature.
#[tokio::test]
async fn a_lock_given_up_by_an_earlier_version_is_left_at_a_hub_that_voids_nothing() {
    let (net, alice, bob) = setup().await;
    given_up(&net, &alice, &bob, Fault::Refused(Code::Timing)).await;
    let before = marks(&alice);
    let resumed = alice.wallet.resume().await.unwrap();
    assert!(resumed.locks.is_empty() && resumed.abandoned.is_empty());
    assert_eq!(marks(&alice), before);
    assert_eq!(asked(&net, "/v1/lock/void"), 0);
    assert_eq!(available(&alice.wallet), Msat::sats(12));
    net.without_lock_void.store(false, SeqCst);
    alice.wallet.resume().await.unwrap();
    assert!(matches!(
        lock_of(&alice, lock_hash(&PREIMAGE)).state,
        LockState::Voided(_)
    ));
}

/// With an input gone or spent elsewhere the lock is left exactly as it
/// is: two signatures would be outstanding.
#[tokio::test]
async fn a_lock_given_up_with_an_input_gone_or_spent_is_left_as_it_is() {
    for statement in [
        "UPDATE notes SET gone_at = 1",
        "UPDATE notes SET spent_by = x'01', spent_kind = 'send'",
    ] {
        let (net, alice, bob) = setup().await;
        given_up(&net, &alice, &bob, Fault::Refused(Code::Timing)).await;
        net.without_lock_void.store(false, SeqCst);
        sql(&alice, statement);
        let before = marks(&alice);
        alice.wallet.resume().await.unwrap();
        assert_eq!(marks(&alice), before, "{statement}");
        assert_eq!(asked(&net, "/v1/lock/void"), 0, "{statement}");
        assert!(matches!(
            lock_of(&alice, lock_hash(&PREIMAGE)).state,
            LockState::Abandoned(_)
        ));
    }
}

/// A stop after the lock was taken on again, before the hub answered the
/// void, resumes with the void.
#[tokio::test]
async fn an_interrupted_void_of_a_lock_given_up_earlier_is_asked_again() {
    let (net, alice, bob) = setup().await;
    given_up(&net, &alice, &bob, Fault::Refused(Code::Timing)).await;
    net.without_lock_void.store(false, SeqCst);
    net.fail(licash_api::LOCK_VOID, Fault::Lost);
    let resumed = alice.wallet.resume().await.unwrap();
    assert_eq!(resumed.pending.len(), 1, "{resumed:?}");
    assert!(matches!(
        lock_of(&alice, lock_hash(&PREIMAGE)).state,
        LockState::Refused(_)
    ));
    assert_eq!(marks(&alice).3, 1);
    assert_eq!(available(&alice.wallet), Msat::ZERO);
    alice.wallet.resume().await.unwrap();
    assert!(matches!(
        lock_of(&alice, lock_hash(&PREIMAGE)).state,
        LockState::Voided(_)
    ));
    assert_eq!(available(&alice.wallet), Msat::sats(10));
}

/// A recovery after the lock's expiry claims the refund of a lock given
/// up earlier, whose hub may hold its request: owed in full whatever the
/// hub cites of it.
#[tokio::test]
async fn a_lock_given_up_earlier_is_claimed_as_its_refund_once_due() {
    let (net, alice, bob) = setup().await;
    given_up(&net, &alice, &bob, Fault::Belied(Code::Timing)).await;
    let kept = sent_lock(&alice.dir, &net.hub(HUB).info().keysets);
    let cites = Evidence::Spend {
        signed: kept,
        unlock: None,
    };
    let recovered = recover(&net, &alice, 30, &[cites]).await;
    assert!(recovered.notes.is_empty());
    assert_eq!(recovered.locks.len(), 1);
    assert!(matches!(
        recovered.locks[0].source,
        Source::OwnInputs { .. }
    ));
    assert_eq!(recovered.clean, 10);
    assert!(
        recovered.cited.iter().all(|owed| *owed == 10),
        "{:?}",
        recovered.cited
    );
    let (abandoned, refused, _, legacy, claimed) = marks(&alice);
    assert!(abandoned.is_none() && refused.is_some());
    assert_eq!((legacy, claimed), (2, true));
}

/// A lock given up whose refund is not due is not taken on again: its
/// notes are claimed plain, as before, and what its request cited voids
/// them.
#[tokio::test]
async fn a_lock_given_up_earlier_not_yet_due_is_claimed_as_plain_notes() {
    let (net, alice, bob) = setup().await;
    given_up(&net, &alice, &bob, Fault::Belied(Code::Timing)).await;
    let before = marks(&alice);
    let kept = sent_lock(&alice.dir, &net.hub(HUB).info().keysets);
    let cites = Evidence::Spend {
        signed: kept,
        unlock: None,
    };
    let recovered = recover(&net, &alice, 0, &[cites]).await;
    assert_eq!(recovered.clean, 12);
    assert!(
        !recovered.cited.is_empty() && recovered.cited.iter().all(|owed| *owed == 0),
        "its notes plain, what the request cited voids them: {:?}",
        recovered.cited
    );
    assert!(recovered.locks.is_empty());
    assert_eq!(recovered.notes.len(), 1);
    assert_eq!(marks(&alice), before);
}

/// A claim narrowed to notes alone gives the revived lock back as given
/// up, its notes free for the claim of them that follows.
#[tokio::test]
async fn a_claim_given_back_returns_a_revived_lock_to_given_up() {
    let (net, alice, bob) = setup().await;
    given_up(&net, &alice, &bob, Fault::Belied(Code::Timing)).await;
    let before = marks(&alice);
    let recovered = recover(&net, &alice, 30, &[]).await;
    assert_eq!(recovered.locks.len(), 1);
    assert_eq!(available(&alice.wallet), Msat::ZERO);
    alice.wallet.unclaim_notes(&CONTRACT).unwrap();
    let (abandoned, refused, _, legacy, claimed) = marks(&alice);
    assert!(abandoned.is_some() && refused.is_none());
    assert_eq!((legacy, claimed), (0, false));
    assert_eq!(marks(&alice), before);
    assert_eq!(available(&alice.wallet), Msat::sats(12));
    let keyset = net.hub(HUB).info().keysets[0].clone();
    let slot = ClaimSlot {
        id: CONTRACT,
        keyset: *keyset.id(),
        cap: 1_000,
        max: 32,
    };
    let tip = net.view(HUB).height();
    let (notes, locks) = alice
        .wallet
        .claim_with_locks(&CONTRACT, &[slot], tip, None, Uncertified::No)
        .unwrap();
    assert_eq!((notes.len(), locks.len()), (1, 0));
}

/// A lock revived for a claim and given back is marked as before, so a
/// resume at a hub that voids requests still voids it later.
#[tokio::test]
async fn a_lock_given_back_is_voided_on_a_later_resume() {
    let (net, alice, bob) = setup().await;
    given_up(&net, &alice, &bob, Fault::Refused(Code::Timing)).await;
    recover(&net, &alice, 30, &[]).await;
    assert_eq!(marks(&alice).3, 2);
    alice.wallet.unclaim_notes(&CONTRACT).unwrap();
    assert_eq!(marks(&alice).3, 0);
    net.without_lock_void.store(false, SeqCst);
    alice.wallet.resume().await.unwrap();
    assert!(matches!(
        lock_of(&alice, lock_hash(&PREIMAGE)).state,
        LockState::Voided(_)
    ));
    assert_eq!(asked(&net, "/v1/lock/void"), 1);
}

/// One whose void its hub refused stays so when given back: never asked
/// again.
#[tokio::test]
async fn a_lock_given_back_whose_void_was_refused_stays_marked() {
    let (net, alice, bob) = setup().await;
    given_up(&net, &alice, &bob, Fault::Belied(Code::Timing)).await;
    net.without_lock_void.store(false, SeqCst);
    net.fail(licash_api::LOCK_VOID, Fault::Refused(Code::Fee));
    alice.wallet.resume().await.unwrap();
    let before = marks(&alice);
    assert_eq!((before.2.is_some(), before.3), (true, 1));
    recover(&net, &alice, 30, &[]).await;
    assert_eq!(marks(&alice).3, 2);
    alice.wallet.unclaim_notes(&CONTRACT).unwrap();
    assert_eq!(marks(&alice), before);
    alice.wallet.resume().await.unwrap();
    assert_eq!(asked(&net, "/v1/lock/void"), 1);
    assert_eq!(available(&alice.wallet), Msat::sats(12));
}

/// Alice holding notes of 8 and 4, which a lock of 10 (fee 2) spends whole.
async fn setup_two() -> (Arc<Net>, Party_, Party_) {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    for amount in [8, 4] {
        alice
            .wallet
            .receive(&net.pay(HUB, &alice.wallet.address(), amount))
            .unwrap();
    }
    (net, alice, bob)
}

/// A lock over both notes of `setup_two`, given up, whose request the hub
/// kept and cited: with `refused`, its refusal and its void's kept, as a
/// lock given up on proof of a spend elsewhere.
async fn given_up_two(
    net: &Arc<Net>,
    alice: &Party_,
    bob: &Party_,
    refused: bool,
    preimage: [u8; 32],
) {
    given_up_of(
        net,
        alice,
        bob,
        Fault::Belied(Code::Timing),
        preimage,
        Msat::sats(12),
    )
    .await;
    if refused {
        sql(
            alice,
            "UPDATE locks SET refused = 'refused', void_refused = 'void refused'
             WHERE refused IS NULL",
        );
    }
}

fn gone(alice: &Party_, sats: u64) {
    sql(
        alice,
        &format!(
            "UPDATE notes SET gone_at = 1 WHERE amount = {}",
            sats * 1_000
        ),
    );
}

/// The amounts, in satoshis, of the notes reserved to a lock.
fn reserved(alice: &Party_) -> Vec<u64> {
    let db = rusqlite::Connection::open(alice.dir.path().join("w.sqlite")).unwrap();
    let mut stmt = db
        .prepare("SELECT amount FROM notes WHERE spent_kind = 'lock' ORDER BY amount")
        .unwrap();
    let rows = stmt.query_map([], |r| r.get::<_, i64>(0)).unwrap();
    rows.map(|r| r.unwrap() as u64 / 1_000).collect()
}

fn claim_at(
    net: &Arc<Net>,
    alice: &Party_,
    blocks: u32,
    uncertified: Uncertified,
) -> (Vec<ClaimNote>, Vec<LockClaim>) {
    net.mine(HUB, blocks, None);
    let keyset = net.hub(HUB).info().keysets[0].clone();
    let slot = ClaimSlot {
        id: CONTRACT,
        keyset: *keyset.id(),
        cap: 1_000,
        max: 32,
    };
    let tip = net.view(HUB).height();
    alice
        .wallet
        .claim_with_locks(&CONTRACT, &[slot], tip, None, uncertified)
        .unwrap()
}

/// What a lock claimed in part is worth: its outputs, or what its inputs
/// that are not gone are worth, less its refund's fee, if less.
fn kept_value(lock: &LockClaim, kept: Msat) -> (Msat, Msat) {
    let SourceWitness::Signed { signed, .. } = &lock.witness else {
        panic!("a lock of own inputs is witnessed by its body");
    };
    let fee = signed.proposal().lock().unwrap().fee();
    let outputs: Msat = lock.items.iter().map(Item::amount).sum();
    (outputs, outputs.min(kept.saturating_sub(fee)))
}

/// A given up lock one input of which is gone, expired at depth, is
/// claimed as its refund on all its inputs, for what its other inputs are
/// worth less its fee, the others reserved to it: whichever way it was
/// given up and whichever input is gone.
#[tokio::test]
async fn a_lock_given_up_with_an_input_gone_is_claimed_in_part_once_due() {
    for (refused, gone_sats) in [(false, 4), (true, 4), (false, 8), (true, 8)] {
        let (net, alice, bob) = setup_two().await;
        given_up_two(&net, &alice, &bob, refused, PREIMAGE).await;
        gone(&alice, gone_sats);
        let before = marks(&alice);
        let (notes, locks) = claim_at(&net, &alice, 30, Uncertified::Partial);
        let case = format!("refused {refused}, gone {gone_sats}");
        assert!(notes.is_empty(), "{case}");
        assert_eq!(locks.len(), 1, "{case}");
        let lock = &locks[0];
        let Source::OwnInputs { inputs, .. } = &lock.source else {
            panic!("{case}: not a lock of own inputs");
        };
        assert_eq!(inputs.len(), 2, "{case}");
        let SourceWitness::Signed { notes, .. } = &lock.witness else {
            panic!("{case}");
        };
        assert_eq!(notes.len(), 2, "{case}");
        assert_eq!(lock.keys.len(), lock.items.len() + 2, "{case}");
        for note in notes {
            assert!(
                lock.keys.iter().any(|(m, _)| m == note.message()),
                "{case}: a hold key of each input"
            );
        }
        let kept = Msat::sats(12 - gone_sats);
        let (outputs, value) = kept_value(lock, kept);
        assert!(value < outputs && !value.is_zero(), "{case}");
        assert_eq!(lock.value, value, "{case}");
        assert_eq!(reserved(&alice), vec![12 - gone_sats], "{case}");
        let (abandoned, kept_refused, kept_void, legacy, claimed) = marks(&alice);
        assert_eq!(
            (abandoned, kept_refused, kept_void, legacy),
            (before.0, before.1, before.2, before.3),
            "{case}"
        );
        assert!(claimed, "{case}");
        let keyset = net.hub(HUB).info().keysets[0].clone();
        let again = alice.wallet.claimed_locks(&CONTRACT, keyset.id()).unwrap();
        assert_eq!(again.len(), 1, "{case}");
        assert_eq!(
            (again[0].id, again[0].value, again[0].items.len()),
            (lock.id, lock.value, lock.items.len()),
            "{case}"
        );
    }
}

/// Claimed whole, the same lock is not claimed, and its free input is
/// taken as a plain note, as before.
#[tokio::test]
async fn a_lock_given_up_with_an_input_gone_is_not_claimed_whole() {
    let (net, alice, bob) = setup_two().await;
    given_up_two(&net, &alice, &bob, false, PREIMAGE).await;
    gone(&alice, 4);
    let before = marks(&alice);
    let (notes, locks) = claim_at(&net, &alice, 30, Uncertified::Whole);
    assert!(locks.is_empty());
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].note.amount(), Msat::sats(8));
    assert_eq!(marks(&alice), before);
    assert!(reserved(&alice).is_empty());
}

/// Given back, the claim frees the inputs it reserved and leaves the lock
/// as it was given up, to be claimed again.
#[tokio::test]
async fn a_lock_claimed_in_part_and_given_back_is_as_it_was() {
    for refused in [false, true] {
        let (net, alice, bob) = setup_two().await;
        given_up_two(&net, &alice, &bob, refused, PREIMAGE).await;
        gone(&alice, 4);
        let before = marks(&alice);
        let (_, locks) = claim_at(&net, &alice, 30, Uncertified::Partial);
        assert_eq!(locks.len(), 1);
        alice.wallet.unclaim_notes(&CONTRACT).unwrap();
        assert!(reserved(&alice).is_empty());
        assert_eq!(marks(&alice), before);
        assert_eq!(available(&alice.wallet), Msat::sats(8));
        let (notes, again) = claim_at(&net, &alice, 0, Uncertified::Partial);
        assert!(notes.is_empty());
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].value, locks[0].value);
        assert_eq!(reserved(&alice), vec![8]);
    }
}

/// Nothing is reserved nor claimed of a lock not yet due, with every input
/// gone, or with an input spent elsewhere, gone or not: its free inputs
/// stay the wallet's to claim as plain notes.
#[tokio::test]
async fn a_lock_given_up_not_claimable_in_part_is_left_as_it_is() {
    let cases = [
        (
            "not due",
            0,
            "UPDATE notes SET gone_at = 1 WHERE amount = 4000",
            1,
        ),
        ("all gone", 30, "UPDATE notes SET gone_at = 1", 0),
        (
            "a free input spent elsewhere",
            30,
            "UPDATE notes SET gone_at = 1 WHERE amount = 4000;
             UPDATE notes SET spent_by = x'01', spent_kind = 'send' WHERE amount = 8000",
            0,
        ),
        (
            "the gone input spent elsewhere",
            30,
            "UPDATE notes SET gone_at = 1, spent_by = x'01', spent_kind = 'send'
             WHERE amount = 4000",
            1,
        ),
    ];
    for (case, blocks, statement, plain) in cases {
        let (net, alice, bob) = setup_two().await;
        given_up_two(&net, &alice, &bob, false, PREIMAGE).await;
        sql(&alice, statement);
        let before = marks(&alice);
        let (notes, locks) = claim_at(&net, &alice, blocks, Uncertified::Partial);
        assert!(locks.is_empty(), "{case}");
        assert_eq!(notes.len(), plain, "{case}");
        assert!(reserved(&alice).is_empty(), "{case}");
        assert_eq!(marks(&alice), before, "{case}");
    }
}

/// Two locks given up over the same inputs are both left: neither is
/// claimed in part.
#[tokio::test]
async fn locks_given_up_over_the_same_input_are_not_claimed_in_part() {
    let (net, alice, bob) = setup_two().await;
    for preimage in [PREIMAGE, [8; 32]] {
        let fault = Fault::Refused(Code::Timing);
        given_up_of(&net, &alice, &bob, fault, preimage, Msat::sats(12)).await;
    }
    gone(&alice, 4);
    let db = rusqlite::Connection::open(alice.dir.path().join("w.sqlite")).unwrap();
    let given_up: i64 = (db.query_row(
        "SELECT COUNT(*) FROM locks WHERE abandoned IS NOT NULL",
        [],
        |r| r.get(0),
    ))
    .unwrap();
    assert_eq!(given_up, 2);
    let (notes, locks) = claim_at(&net, &alice, 30, Uncertified::Partial);
    assert!(locks.is_empty());
    assert_eq!(notes.len(), 1);
    assert!(reserved(&alice).is_empty());
}

/// A lock the hub shows made, taken on again from a given up one, is a
/// lock of this version: refused again, it stays reserved though its
/// hub refuses to void it.
#[tokio::test]
async fn a_lock_shown_made_and_refused_again_stays_reserved() {
    let (net, alice, bob) = setup().await;
    let id = given_up(&net, &alice, &bob, Fault::Belied(Code::Timing)).await;
    sql(&alice, "UPDATE locks SET legacy = 1");
    alice.wallet.check().await.unwrap();
    assert_eq!(
        lock_of(&alice, lock_hash(&PREIMAGE)).state,
        LockState::Requested
    );
    assert_eq!(marks(&alice).3, 0);
    net.without_lock_void.store(false, SeqCst);
    net.fail(licash_api::LOCK, Fault::Refused(Code::Timing));
    net.fail(licash_api::LOCK_VOID, Fault::Refused(Code::Fee));
    let again = alice.wallet.follow_lock(&id).await;
    assert!(matches!(&again, Err(Error::Refused { .. })), "{again:?}");
    assert!(matches!(
        lock_of(&alice, lock_hash(&PREIMAGE)).state,
        LockState::Refused(_)
    ));
    assert_eq!(available(&alice.wallet), Msat::ZERO);
}

/// Alice holding notes of `amounts`, and a copy of her wallet taken before
/// they were spent that sends 3 and is granted: one of her notes is spent
/// by a proposal she no longer remembers.
async fn stale_pair(amounts: &[u64]) -> (Arc<Net>, Party_, Party_) {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    for amount in amounts {
        alice
            .wallet
            .receive(&net.pay(HUB, &alice.wallet.address(), *amount))
            .unwrap();
    }
    let copies = tempfile::tempdir().unwrap();
    let path = copies.path().join("w.sqlite");
    rusqlite::Connection::open(alice.dir.path().join("w.sqlite"))
        .unwrap()
        .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
        .unwrap();
    let copy: Wallet<Link> = Wallet::open_with_seed(&path, &[1; 32], Link(net.clone())).unwrap();
    copy.send(HUB, &bob.wallet.address(), Msat::sats(3))
        .await
        .unwrap();
    (net, alice, bob)
}

async fn lock_ten(alice: &Party_, bob: &Party_) -> Result<licash_wallet::Lock, Error> {
    alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(10),
            lock_hash(&PREIMAGE),
            None,
        )
        .await
}

fn gone_notes(alice: &Party_) -> i64 {
    let db = rusqlite::Connection::open(alice.dir.path().join("w.sqlite")).unwrap();
    db.query_row(
        "SELECT COUNT(*) FROM notes WHERE gone_at IS NOT NULL",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

/// A lock over several notes is asked about once at the hub before it is
/// signed, and proceeds when none is shown spent.
#[tokio::test]
async fn a_lock_of_several_notes_asks_the_hub_once_before_it_is_signed() {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    for _ in 0..2 {
        alice
            .wallet
            .receive(&net.pay(HUB, &alice.wallet.address(), 6))
            .unwrap();
    }
    let lock = lock_ten(&alice, &bob).await.unwrap();
    assert_eq!(lock.state, LockState::Locked);
    assert_eq!(asked(&net, licash_api::INQUIRE), 1);
    assert_eq!(asked(&net, licash_api::LOCK), 1);
}

/// A lock of one note is not asked about.
#[tokio::test]
async fn a_lock_of_one_note_is_not_asked_about() {
    let (net, alice, bob) = setup().await;
    let lock = lock_ten(&alice, &bob).await.unwrap();
    assert_eq!(lock.state, LockState::Locked);
    assert_eq!(asked(&net, licash_api::INQUIRE), 0);
}

/// A note the hub shows spent by another proposal is dropped before the
/// lock is signed: with nothing else to lock, nothing reaches the hub.
#[tokio::test]
async fn a_lock_over_a_note_spent_elsewhere_is_not_signed() {
    let (net, alice, bob) = stale_pair(&[6, 6]).await;
    let lock = lock_ten(&alice, &bob).await;
    assert!(matches!(&lock, Err(Error::Insufficient { .. })), "{lock:?}");
    assert_eq!(asked(&net, licash_api::LOCK), 0);
    assert!(alice.wallet.locks().unwrap().is_empty());
    assert_eq!(gone_notes(&alice), 1);
    assert_eq!(available(&alice.wallet), Msat::sats(7));
}

/// The note dropped, the lock is made over notes that remain, and the hub
/// is never asked to lock the one spent elsewhere.
#[tokio::test]
async fn a_lock_over_a_note_spent_elsewhere_is_made_over_the_others() {
    let (net, alice, bob) = stale_pair(&[7, 6, 6]).await;
    let lock = lock_ten(&alice, &bob).await.unwrap();
    assert_eq!(lock.state, LockState::Locked);
    assert_eq!(gone_notes(&alice), 1);
    assert_eq!(asked(&net, licash_api::LOCK), 1);
    let spent = alice.wallet.operation_notes(&lock.id).unwrap().spent;
    assert!(spent.iter().all(|n| !n.gone), "{spent:?}");
}

/// An inquiry that fails leaves the lock unmade, its notes free: nothing
/// was signed.
#[tokio::test]
async fn a_failing_inquiry_before_a_lock_of_several_notes_signs_nothing() {
    let (net, alice, bob) = stale_pair(&[6, 6]).await;
    for fault in [Fault::Lost, Fault::Refused(Code::Invalid)] {
        net.fail(licash_api::INQUIRE, fault);
        let lock = lock_ten(&alice, &bob).await;
        assert!(
            matches!(&lock, Err(Error::Unavailable { .. })),
            "{fault:?}: {lock:?}"
        );
        assert_eq!(asked(&net, licash_api::LOCK), 0);
        assert!(alice.wallet.locks().unwrap().is_empty());
        assert_eq!(available(&alice.wallet), Msat::sats(12));
    }
}

/// Alice's lock of 10 over a note spent elsewhere, a hub silent at the
/// inquiry before it and failing at the refusal (the inquiries it answers
/// are those of `then`, in order), which then refuses to void the request
/// as spent: the lock is stuck, both notes reserved, until a hub proves the
/// spent one.
async fn stuck_lock(net: &Arc<Net>, alice: &Party_, bob: &Party_, then: &[Fault]) {
    net.fail(licash_api::INQUIRE, Fault::Hushed);
    net.fail(licash_api::INQUIRE, Fault::Lost);
    for fault in then {
        net.fail(licash_api::INQUIRE, *fault);
    }
    let refused = lock_ten(alice, bob).await;
    assert!(
        matches!(&refused, Err(Error::Refused { problem, .. }) if problem.code == Code::Spent),
        "{refused:?}"
    );
}

/// The void refused as spent, the hub proves the other input spent by
/// another proposal: the lock is given up, its other input free, the one
/// spent dropped.
#[tokio::test]
async fn a_refused_lock_whose_void_is_refused_as_spent_is_given_up_on_the_hubs_proof() {
    let (net, alice, bob) = stale_pair(&[6, 6]).await;
    stuck_lock(&net, &alice, &bob, &[]).await;
    let (abandoned, refused, void_refused, ..) = marks(&alice);
    assert!(abandoned.is_some_and(|why| why.contains("its void: Spent")));
    assert!(refused.is_some() && void_refused.is_some_and(|v| v.starts_with("Spent: ")));
    assert_eq!(asked(&net, licash_api::LOCK_VOID), 1);
    assert_eq!(asked(&net, licash_api::INQUIRE), 3);
    assert_eq!(gone_notes(&alice), 1);
    assert_eq!(available(&alice.wallet), Msat::sats(6));
    assert!(matches!(
        lock_of(&alice, lock_hash(&PREIMAGE)).state,
        LockState::Abandoned(_)
    ));
}

/// The hub silent or failing at the recheck leaves the lock as it was:
/// nothing is given up on missing data.
#[tokio::test]
async fn a_refused_lock_whose_void_is_refused_as_spent_stays_without_the_hubs_proof() {
    for fault in [Fault::Hushed, Fault::Lost] {
        let (net, alice, bob) = stale_pair(&[6, 6]).await;
        stuck_lock(&net, &alice, &bob, &[fault]).await;
        assert_eq!(asked(&net, licash_api::INQUIRE), 3);
        assert!(marks(&alice).0.is_none());
        assert_eq!(gone_notes(&alice), 0);
        assert_eq!(available(&alice.wallet), Msat::ZERO);
        assert!(matches!(
            lock_of(&alice, lock_hash(&PREIMAGE)).state,
            LockState::Refused(_)
        ));
    }
}

/// A lock stuck so, found on resume, is asked about once per resume: still
/// stuck while the hub shows nothing, given up when it proves the spent
/// note, and not asked about again after.
#[tokio::test]
async fn a_stuck_lock_is_given_up_on_resume_once_the_hub_proves_it() {
    let (net, alice, bob) = stale_pair(&[6, 6]).await;
    stuck_lock(&net, &alice, &bob, &[Fault::Hushed, Fault::Hushed]).await;
    assert!(marks(&alice).2.is_some_and(|v| v.starts_with("Spent: ")));
    assert_eq!(asked(&net, licash_api::INQUIRE), 3);
    alice.wallet.resume().await.unwrap();
    assert_eq!(asked(&net, licash_api::INQUIRE), 4);
    assert!(marks(&alice).0.is_none());
    assert_eq!(available(&alice.wallet), Msat::ZERO);
    let resumed = alice.wallet.resume().await.unwrap();
    assert_eq!(asked(&net, licash_api::INQUIRE), 5);
    assert_eq!(resumed.abandoned.len(), 1, "{resumed:?}");
    assert!(marks(&alice).0.is_some());
    assert_eq!(gone_notes(&alice), 1);
    assert_eq!(available(&alice.wallet), Msat::sats(6));
    alice.wallet.resume().await.unwrap();
    assert_eq!(asked(&net, licash_api::INQUIRE), 5);
    assert_eq!(asked(&net, licash_api::LOCK_VOID), 1);
}

/// A void refused for another reason is asked about nothing on resume.
#[tokio::test]
async fn a_lock_whose_void_is_refused_for_another_reason_is_not_asked_about_on_resume() {
    let (net, alice, bob) = stale_pair(&[6, 6]).await;
    net.fail(licash_api::INQUIRE, Fault::Hushed);
    net.fail(licash_api::INQUIRE, Fault::Lost);
    net.fail(licash_api::LOCK_VOID, Fault::Refused(Code::Fee));
    let refused = lock_ten(&alice, &bob).await;
    assert!(
        matches!(&refused, Err(Error::Refused { .. })),
        "{refused:?}"
    );
    assert!(marks(&alice).2.is_some_and(|v| v.starts_with("Fee: ")));
    assert_eq!(asked(&net, licash_api::INQUIRE), 2);
    alice.wallet.resume().await.unwrap();
    assert_eq!(asked(&net, licash_api::INQUIRE), 2);
    assert!(marks(&alice).0.is_none());
    assert_eq!(gone_notes(&alice), 0);
    assert_eq!(available(&alice.wallet), Msat::ZERO);
}

/// A row an earlier version left, its void refused as spent in the
/// recorded text, is read the same.
#[tokio::test]
async fn a_row_recorded_with_a_void_refused_as_spent_is_given_up_on_resume() {
    let (net, alice, bob) = stale_pair(&[6, 6]).await;
    net.fail(licash_api::INQUIRE, Fault::Hushed);
    net.fail(licash_api::INQUIRE, Fault::Lost);
    net.fail(licash_api::LOCK_VOID, Fault::Refused(Code::Fee));
    lock_ten(&alice, &bob).await.unwrap_err();
    sql(
        &alice,
        "UPDATE locks SET void_refused = 'Spent: refused: an input is already spent'",
    );
    alice.wallet.resume().await.unwrap();
    assert!(marks(&alice).0.is_some());
    assert_eq!(gone_notes(&alice), 1);
    assert_eq!(available(&alice.wallet), Msat::sats(6));
}

/// Alice holding 5, 5 and 20, whose lock over all three never reached the
/// hub, given up on the hub's proof that a copy of her wallet spent both
/// notes of 5: in one send, or in two.
async fn copy_spent_two(sends: &[u64]) -> (Arc<Net>, Party_) {
    let net = Net::new();
    net.start(HUB, FEE);
    let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
    for amount in [5, 5, 20] {
        alice
            .wallet
            .receive(&net.pay(HUB, &alice.wallet.address(), amount))
            .unwrap();
    }
    let copies = tempfile::tempdir().unwrap();
    let path = copies.path().join("w.sqlite");
    rusqlite::Connection::open(alice.dir.path().join("w.sqlite"))
        .unwrap()
        .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
        .unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE notes SET spent_by = x'01', spent_kind = 'send' WHERE amount = 20000",
            [],
        )
        .unwrap();
    let copy: Wallet<Link> = Wallet::open_with_seed(&path, &[1; 32], Link(net.clone())).unwrap();
    for _ in 0..4 {
        net.fail(licash_api::LOCK, Fault::Lost);
    }
    let lost = alice
        .wallet
        .lock(
            HUB,
            &bob.wallet.address(),
            Msat::sats(28),
            lock_hash(&PREIMAGE),
            None,
        )
        .await;
    assert!(lost.is_err());
    assert_eq!(available(&alice.wallet), Msat::ZERO);
    for sats in sends {
        copy.send(HUB, &bob.wallet.address(), Msat::sats(*sats))
            .await
            .unwrap();
    }
    for _ in 0..5 {
        if marks(&alice).0.is_some() {
            break;
        }
        let _ = alice.wallet.resume().await;
    }
    assert!(marks(&alice).0.is_some());
    assert_eq!(gone_notes(&alice), 2);
    assert_eq!(available(&alice.wallet), Msat::sats(20));
    (net, alice)
}

/// What the statement owes a claim of `notes` and `locks` on all the
/// evidence the hub finds against it.
async fn owed_on_evidence(
    net: &Arc<Net>,
    alice: &Party_,
    notes: &[ClaimNote],
    locks: &[LockClaim],
) -> u32 {
    let keyset = net.hub(HUB).info().keysets[0].clone();
    let view = net.view(HUB);
    let id = recovery::PARTIAL_OWN_FROM;
    let base = base_of(id, keyset, view.checkpoint(0));
    let (request, filed, claim) = filing(&alice.wallet, &base, notes, locks);
    let read = read(&view).await;
    let owed = |evidence: &[Evidence]| recovery::owed(&base, &request, &filed, evidence, &read);
    assert!(owed(&[]).unwrap().ineligible.is_none());
    let mut kept = Vec::new();
    for evidence in net.hub(HUB).found(&claim).unwrap().evidence {
        kept.push(recovery::cite(id, &claim, evidence).unwrap());
        if owed(&kept).is_err() {
            kept.pop();
        }
    }
    owed(&kept).unwrap().owed
}

/// Two spends that share a lock's inputs void it whole, so a lock whose
/// inputs two sends took is not claimed in part: its free note is claimed
/// plainly, and owed in full.
#[tokio::test]
async fn a_lock_whose_inputs_two_sends_took_is_claimed_as_its_free_notes() {
    let (net, alice) = copy_spent_two(&[3, 3]).await;
    let (notes, locks) = claim_at(&net, &alice, 30, Uncertified::Partial);
    assert_eq!((notes.len(), locks.len()), (1, 0));
    assert_eq!(owed_on_evidence(&net, &alice, &notes, &locks).await, 20);
}

/// One send that took two of a lock's inputs voids only those.
#[tokio::test]
async fn a_lock_whose_inputs_one_send_took_is_claimed_in_part() {
    let (net, alice) = copy_spent_two(&[8]).await;
    let (notes, locks) = claim_at(&net, &alice, 30, Uncertified::Partial);
    assert_eq!((notes.len(), locks.len()), (0, 1));
    assert_eq!(owed_on_evidence(&net, &alice, &notes, &locks).await, 18);
}

/// Two inputs gone with no record of what took them, as an earlier version
/// left them, may have gone to two spends.
#[tokio::test]
async fn a_lock_whose_gone_inputs_have_no_record_is_claimed_as_its_free_notes() {
    let (net, alice) = copy_spent_two(&[8]).await;
    sql(
        &alice,
        "DROP TABLE note_spends; DELETE FROM schema_versions WHERE component = 'note_spends'",
    );
    let (notes, locks) = claim_at(&net, &alice, 30, Uncertified::Partial);
    assert_eq!((notes.len(), locks.len()), (1, 0));
}

fn sends(alice: &Party_) -> usize {
    alice.wallet.sends().unwrap().len()
}

/// A payment of several notes is asked about once at the hub before it is
/// signed, and one of a single note is not.
#[tokio::test]
async fn a_send_asks_the_hub_about_several_notes_and_not_about_one() {
    for (amounts, inquiries) in [(&[6, 6][..], 1), (&[12], 0)] {
        let net = Net::new();
        net.start(HUB, FEE);
        let (alice, bob) = (party(&net, 1).await, party(&net, 2).await);
        for amount in amounts {
            alice
                .wallet
                .receive(&net.pay(HUB, &alice.wallet.address(), *amount))
                .unwrap();
        }
        alice
            .wallet
            .send(HUB, &bob.wallet.address(), Msat::sats(8))
            .await
            .unwrap();
        assert_eq!(asked(&net, licash_api::INQUIRE), inquiries);
    }
}

/// A note the hub shows spent by another proposal is dropped before the
/// payment is signed, which is made over the notes that remain or not at
/// all.
#[tokio::test]
async fn a_send_over_a_note_spent_elsewhere_signs_only_the_others() {
    let (net, alice, bob) = stale_pair(&[6, 6]).await;
    let before = asked(&net, licash_api::RELEASE);
    let sent = alice
        .wallet
        .send(HUB, &bob.wallet.address(), Msat::sats(8))
        .await;
    assert!(matches!(&sent, Err(Error::Insufficient { .. })), "{sent:?}");
    assert_eq!(asked(&net, licash_api::RELEASE), before);
    assert_eq!((sends(&alice), gone_notes(&alice)), (0, 1));

    let (_net, alice, bob) = stale_pair(&[7, 6, 6]).await;
    alice
        .wallet
        .send(HUB, &bob.wallet.address(), Msat::sats(10))
        .await
        .unwrap();
    assert_eq!((sends(&alice), gone_notes(&alice)), (1, 1));
}

/// An inquiry that fails leaves the payment unmade, its notes free.
#[tokio::test]
async fn a_failing_inquiry_before_a_send_of_several_notes_signs_nothing() {
    let (net, alice, bob) = stale_pair(&[6, 6]).await;
    for fault in [Fault::Lost, Fault::Refused(Code::Invalid)] {
        net.fail(licash_api::INQUIRE, fault);
        let sent = alice
            .wallet
            .send(HUB, &bob.wallet.address(), Msat::sats(8))
            .await;
        assert!(
            matches!(&sent, Err(Error::Unavailable { .. })),
            "{fault:?}: {sent:?}"
        );
        assert_eq!(sends(&alice), 0);
        assert_eq!(available(&alice.wallet), Msat::sats(12));
    }
}

/// Notes split for a lock are signed into one payment too.
#[tokio::test]
async fn a_split_over_a_note_spent_elsewhere_is_not_signed() {
    let (_net, alice, _bob) = stale_pair(&[6, 6]).await;
    let split = alice
        .wallet
        .reshape(HUB, &[Msat::sats(3), Msat::sats(5)])
        .await;
    assert!(
        matches!(&split, Err(Error::Insufficient { .. })),
        "{split:?}"
    );
    assert_eq!((sends(&alice), gone_notes(&alice)), (0, 1));
}
