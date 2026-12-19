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
    recovery::{self, Evidence, Filing, Format, Publication, Witness},
    request::Request,
    spend::{lock_hash, ChainProfile},
};
use licash_api::{Code, SpendFee};
use licash_wallet::{Blocks, ClaimNote, ClaimSlot, Error, LockClaim, LockState, Msat, Wallet};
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
    let key =
        |n: u8| licash::crypto::x_only_pub(OwnerKeys::from_seed(&[n; 32]).unwrap().spend_secret());
    let party = |n: u8| Party {
        funding: key(n),
        payment: key(n + 1),
        delayed: key(n + 2),
        payout_script: [&[0x51, 0x20][..], &key(n + 3)[..]].concat(),
    };
    let id = recovery::TX_LOCK_FROM;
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
        .claim_with_locks(&CONTRACT, &[slot], view.height(), None, true)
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
