//! The notes a holder funds a contract with, issued by the hub's own lock
//! under a preimage of hers: her proofs are verified at the lock's context
//! against the commitments and amounts the contract's terms name, and
//! her wallet takes the notes it issued.

use std::sync::Arc;

use axum::{
    body::Body,
    http::{header, Method, Request},
    Router,
};
use http_body_util::BodyExt;
use licash::{note::Keyset, spend::FundedOutput};
use licash_contract::wire::FundedNotes;
use licash_contracts::{
    holder::funded::ask,
    hub::{Declined, FundedIssue},
    FundedAsk,
};
use licash_hub::{Hub, Policy, Timing};
use licash_hub_service::issue_funded;
use licash_wallet::{Response, Transport, Wallet};
use tower::ServiceExt;

mod chain;

const HUB: &str = "http://hub.test";

#[derive(Clone)]
struct Local(Router);

impl Transport for Local {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<Response, String>> + Send {
        let app = self.0.clone();
        let path = url.strip_prefix(HUB).unwrap_or(url).to_owned();
        async move {
            let request = match body {
                Some(body) => Request::builder()
                    .method(Method::POST)
                    .uri(path)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body)),
                None => Request::builder().uri(path).body(Body::empty()),
            };
            let response = app.oneshot(request.unwrap()).await.unwrap();
            let status = response.status().as_u16();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            Ok(Response {
                status,
                body: body.to_vec(),
            })
        }
    }
}

fn policy() -> Policy {
    Policy {
        timing: Timing {
            window: 144,
            reaction: 2,
            min_depth: 1,
            tx_min_depth: 1,
            max_headers: 4032,
            bury: 6,
            max_lag: 120,
        },
        ..Policy::default()
    }
}

/// A hub following a chain, a wallet at it, and the hub's keyset.
struct Net {
    _dir: tempfile::TempDir,
    hub: Arc<Hub>,
    wallet: Wallet<Local>,
    keyset: Keyset,
}

async fn net() -> Net {
    let dir = tempfile::tempdir().unwrap();
    let (seed, db) = (dir.path().join("seed"), dir.path().join("hub.sqlite"));
    Hub::init(&seed, &db).unwrap();
    let hub = Arc::new(Hub::open(&seed, &db, policy()).unwrap());
    let mut chain = chain::Chain::new();
    hub.add_checkpoint(&chain.checkpoint(0)).unwrap();
    for _ in 0..3 {
        let block = chain.mine(None).clone();
        hub.observe(chain.height(), &block).unwrap();
    }
    assert!(hub.synced(chain.height(), &chain.tip()).unwrap());
    let app = licash_hub_service::router(hub.clone(), Default::default());
    let regtest = licash::spend::ChainProfile::Core30DefaultRegtest;
    let wallet = Wallet::create(
        &dir.path().join("wallet.sqlite"),
        &[5; 32],
        regtest,
        Local(app),
    )
    .unwrap();
    wallet.add_hub(HUB).await.unwrap();
    let keyset = hub.info().keysets[0].clone();
    Net {
        _dir: dir,
        hub,
        wallet,
        keyset,
    }
}

impl Net {
    /// The notes a holder funds with `sat` sat, as her contract names them.
    fn funded(&self, sat: u64) -> FundedNotes {
        let (ephemeral, outputs) = self.wallet.funded_outputs(&self.keyset, sat).unwrap();
        FundedNotes { ephemeral, outputs }
    }

    /// Her ask for the notes of contract `id`, and what the hub issues of
    /// it given the outputs of `terms`.
    fn issue(&self, id: &[u8; 32], notes: &FundedNotes, terms: &[FundedOutput]) -> FundedIssue {
        self.issue_with(&[9; 32], id, notes, terms)
    }

    /// [`Net::issue`] of a holder whose seed is `seed`: another preimage.
    fn issue_with(
        &self,
        seed: &[u8; 32],
        id: &[u8; 32],
        notes: &FundedNotes,
        terms: &[FundedOutput],
    ) -> FundedIssue {
        let asked = ask(&self.wallet, &self.keyset, id, seed, notes).unwrap();
        // As the hub reads it off the wire.
        let asked = FundedAsk::decode(&asked.encode()).unwrap();
        FundedIssue {
            keyset: *self.keyset.id(),
            ephemeral: notes.ephemeral,
            outputs: (terms.iter().zip(asked.outputs))
                .map(|(output, (masked, proof))| (*output, masked, proof))
                .collect(),
            preimage: asked.preimage,
        }
    }
}

fn declined(issued: anyhow::Result<Option<[u8; 32]>>) -> String {
    let e = issued.unwrap_err();
    e.downcast_ref::<Declined>()
        .unwrap_or_else(|| panic!("not declined: {e:#}"))
        .0
        .clone()
}

#[tokio::test]
async fn a_contracts_funded_notes_issue_once_and_her_wallet_takes_them() {
    let net = net().await;
    let notes = net.funded(3_000);
    let issue = net.issue(&[1; 32], &notes, &notes.outputs);
    // Not issued by an ask that may not make a lock.
    assert_eq!(issue_funded(&net.hub, &issue, false).unwrap(), None);
    let lock = issue_funded(&net.hub, &issue, true).unwrap().unwrap();
    // The same ask, the same lock, whether or not it may make one.
    assert_eq!(issue_funded(&net.hub, &issue, true).unwrap(), Some(lock));
    assert_eq!(issue_funded(&net.hub, &issue, false).unwrap(), Some(lock));
    let again = net.issue(&[1; 32], &notes, &notes.outputs);
    assert_eq!(issue_funded(&net.hub, &again, true).unwrap(), Some(lock));

    assert_eq!(
        net.wallet
            .funded_held(&notes.ephemeral, &notes.outputs)
            .unwrap(),
        [false]
    );
    net.wallet
        .claim_issued(HUB, &hex::encode(lock), &issue.preimage)
        .await
        .unwrap();
    assert_eq!(
        net.wallet
            .funded_held(&notes.ephemeral, &notes.outputs)
            .unwrap(),
        [true]
    );
    let balance = net.wallet.balance().unwrap();
    assert_eq!(balance[0].available, licash::Msat::sats(3_000));
    // Issued at public amounts, the hub knows them: her wallet refreshes
    // them to unlink them.
    let notes = net.wallet.notes().unwrap();
    assert!(!notes.is_empty() && notes.iter().all(|n| n.known_to_hub));
}

#[tokio::test]
async fn a_proof_of_another_context_is_declined_and_nothing_issued() {
    let net = net().await;
    let notes = net.funded(3_000);
    // Her proofs for the lock of contract 1, offered under the preimage of
    // contract 2.
    let proven = net.issue(&[1; 32], &notes, &notes.outputs);
    let other = net.issue(&[2; 32], &notes, &notes.outputs);
    let swapped = FundedIssue {
        outputs: proven.outputs.clone(),
        preimage: other.preimage,
        ..other.clone()
    };
    let why = declined(issue_funded(&net.hub, &swapped, true));
    assert!(!why.is_empty());
    let hash = licash::spend::lock_hash(&other.preimage);
    assert!(net.hub.own_lock_of(&hash).unwrap().is_none());
    // Her own proofs for that lock are issued.
    assert!(issue_funded(&net.hub, &other, true).unwrap().is_some());
}

#[tokio::test]
async fn a_commitment_not_in_the_terms_is_declined_and_nothing_issued() {
    let net = net().await;
    let notes = net.funded(3_000);
    // Proofs of an output of her own, against the commitment the terms name
    // for another: they open nothing there.
    let foreign = net.funded(3_000);
    let issue = net.issue(&[3; 32], &foreign, &notes.outputs);
    declined(issue_funded(&net.hub, &issue, true));
    let hash = licash::spend::lock_hash(&issue.preimage);
    assert!(net.hub.own_lock_of(&hash).unwrap().is_none());
    // Nor does an amount the terms name differently pass: 3,001 sat
    // against a proof of 3,000.
    let more = net.funded(3_001);
    let issue = net.issue(&[4; 32], &notes, &more.outputs);
    declined(issue_funded(&net.hub, &issue, true));
}

#[tokio::test]
async fn an_ask_under_another_preimage_after_the_notes_issued_is_declined() {
    let net = net().await;
    let notes = net.funded(3_000);
    let issue = net.issue(&[1; 32], &notes, &notes.outputs);
    let lock = issue_funded(&net.hub, &issue, true).unwrap().unwrap();
    // Her proofs at the context of another preimage's hash: valid, yet the
    // notes of the contract are issued already.
    let other = net.issue_with(&[8; 32], &[1; 32], &notes, &notes.outputs);
    assert_ne!(other.preimage, issue.preimage);
    let why = declined(issue_funded(&net.hub, &other, true));
    assert!(!why.is_empty());
    let hash = licash::spend::lock_hash(&other.preimage);
    assert!(net.hub.own_lock_of(&hash).unwrap().is_none());
    // Nor does asking without leave to issue find another lock.
    assert_eq!(issue_funded(&net.hub, &other, false).unwrap(), None);
    // The first ask is still answered by its lock.
    assert_eq!(issue_funded(&net.hub, &issue, true).unwrap(), Some(lock));
}
