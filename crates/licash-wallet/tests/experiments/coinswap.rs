//! Client schedules lock ID delivery. The ingress and each payout provider
//! have wallets. The client has Bitcoin keys and a scalar only.
//! Run `cargo test -p licash-wallet --test point_locks coinswap -- --include-ignored --nocapture`.
//! Core and the test hub advance by the same block counts on separate chains.
//! Parties exchange messages in memory and simulate provider recovery coverage.

#[path = "adaptor.rs"]
mod adaptor;
#[path = "core.rs"]
mod regtest;

use super::*;
use adaptor::Adaptor;
use bitcoin::{
    consensus::deserialize,
    secp256k1::{Secp256k1, SecretKey},
    Amount, Denomination, FeeRate, Network, OutPoint, Transaction,
};
use k256::Scalar;
use licash::address::Address;
use licash::crypto::random_scalar;
use licash_onchain::deposit::Htlc;
use rand_core::{OsRng, RngCore};
use regtest::{destination, Core};
use serde_json::json;

const TOTAL: u64 = 200_000;
const PAYOUT_TIMEOUT: u32 = 160;
const LOCK_EXPIRY: u32 = 200;
const DEPOSIT_TIMEOUT: u32 = 240;
const FEE_SATS: u64 = 500;

struct Ticket {
    id: String,
    sats: u64,
    point: Point,
    offset: Scalar,
}

struct SplitRequest {
    base: Point,
    payments: Vec<(Address, u64)>,
}

fn request(providers: &[Party; 3], base: Point) -> SplitRequest {
    let a = 40_000 + OsRng.next_u64() % 40_000;
    let b = 40_000 + OsRng.next_u64() % 40_000;
    SplitRequest {
        base,
        payments: providers
            .iter()
            .map(|p| p.address())
            .zip([a, b, TOTAL - a - b])
            .collect(),
    }
}

async fn reserve(ingress: &Party, request: &SplitRequest) -> Result<Vec<Ticket>, Error> {
    let total = request
        .payments
        .iter()
        .try_fold(0u64, |sum, (_, sats)| sum.checked_add(*sats));
    if total != Some(TOTAL)
        || !(2..=8).contains(&request.payments.len())
        || request.payments.iter().any(|(_, sats)| *sats < 1_000)
    {
        return Err(Error::Invalid("invalid payout split".into()));
    }
    let base = request
        .base
        .to_projective()
        .map_err(|_| Error::Invalid("invalid deposit point".into()))?;
    let mut tickets = Vec::new();
    for (address, sats) in &request.payments {
        let offset = random_scalar();
        let point = Point::from_projective(&(base + generator_mul(&offset)));
        let lock = ingress
            .lock_point(HUB, address, Msat::sats(*sats), &point, Some(LOCK_EXPIRY))
            .await?;
        tickets.push(Ticket {
            id: lock.id,
            sats: *sats,
            point,
            offset,
        });
    }
    Ok(tickets)
}

async fn setup() -> (Arc<Net>, Party, [Party; 3]) {
    let net = Net::new();
    net.start_timed(
        HUB,
        FEE,
        licash_hub::Timing {
            window: 200,
            ..net::TIMING
        },
    );
    net.open_point_locks(HUB);
    net.mine(HUB, 100, None);
    let ingress = party(&net, 1).await;
    ingress
        .receive(&net.pay(HUB, &ingress.address(), 210_000))
        .unwrap();
    let providers = [
        party(&net, 2).await,
        party(&net, 3).await,
        party(&net, 4).await,
    ];
    for provider in &providers {
        protect(provider, &net, Protection::Claimable);
    }
    (net, ingress, providers)
}

async fn accepts(provider: &Party, id: &str, sats: u64, point: Point) -> bool {
    let Ok(incoming) = provider.incoming(HUB, id).await else {
        return false;
    };
    incoming.point == Some(point.0)
        && incoming.amount == Msat::sats(sats)
        && incoming.settled.is_none()
        && incoming.height + 12 < PAYOUT_TIMEOUT
        && incoming.expiry >= PAYOUT_TIMEOUT + 24
}

#[tokio::test]
async fn withheld_ids_emit_no_notice_and_unused_locks_refund() {
    let (net, ingress, providers) = setup().await;
    let mut split = request(&providers, point(&SCALAR));
    split.payments[0].1 += 1;
    assert!(reserve(&ingress, &split).await.is_err());
    assert!(ingress.locks().unwrap().is_empty());
    split.payments[0].1 -= 1;
    let tickets = reserve(&ingress, &split).await.unwrap();
    assert!(net.hub(HUB).lock_notices(0).unwrap().is_empty());
    assert_eq!(ingress.locks().unwrap().len(), 3);
    for provider in &providers {
        assert!(provider.owed_locks().unwrap().is_empty());
    }
    let t = &tickets[0];
    assert!(accepts(&providers[0], &t.id, t.sats, t.point).await);
    assert!(!accepts(&providers[1], &t.id, t.sats, t.point).await);
    assert!(!accepts(&providers[0], &t.id, t.sats + 1, t.point).await);
    assert!(!accepts(&providers[0], &t.id, t.sats, tickets[1].point).await);
    net.mine(HUB, 45, None);
    assert!(!accepts(&providers[0], &t.id, t.sats, t.point).await);
    net.mine(HUB, 54, None);
    for ticket in tickets {
        assert_eq!(
            ingress.follow_lock(&ticket.id).await.unwrap().state,
            LockState::Refunded
        );
    }
}

struct Coin {
    terms: Htlc,
    funding: OutPoint,
    value: Amount,
    adaptor: Adaptor,
    refund: Transaction,
}

impl Coin {
    fn fund(
        core: &Core,
        from: &str,
        to: bitcoin::ScriptBuf,
        sats: u64,
        timeout: u32,
        point: Point,
    ) -> Self {
        let key = || SecretKey::from_slice(&random_scalar().to_bytes()).unwrap();
        let (claim, refund) = (key(), key());
        let secp = Secp256k1::signing_only();
        let terms = Htlc {
            hash: [0; 32],
            claim: claim.x_only_public_key(&secp).0,
            refund: refund.x_only_public_key(&secp).0,
            timeout,
            sized: true,
        };
        let value = Amount::from_sat(sats);
        let txid = core.rpc(
            from,
            "sendtoaddress",
            &[
                &terms.address(Network::Regtest).to_string(),
                &value.to_string_in(Denomination::Bitcoin),
            ],
        );
        let raw = core.rpc(from, "getrawtransaction", &[txid.as_str().unwrap()]);
        let tx: Transaction = deserialize(&hex::decode(raw.as_str().unwrap()).unwrap()).unwrap();
        let index = tx
            .output
            .iter()
            .position(|o| o.script_pubkey == terms.script_pubkey() && o.value == value)
            .unwrap();
        let funding = OutPoint::new(tx.compute_txid(), index as u32);
        let unsigned = terms
            .key_claim_exact(funding, value, to, Amount::from_sat(sats - FEE_SATS))
            .unwrap();
        let adaptor = Adaptor::prepare(&terms, funding, value, unsigned, &claim, &refund, point.0);
        let refund = terms
            .refund_tx(
                funding,
                value,
                destination(core, from).script_pubkey(),
                FeeRate::from_sat_per_vb(3).unwrap(),
                &refund,
            )
            .unwrap();
        Self {
            terms,
            funding,
            value,
            adaptor,
            refund,
        }
    }

    fn confirmed(&self, core: &Core) -> bool {
        let utxo = core.rpc(
            "miner",
            "gettxout",
            &[
                &self.funding.txid.to_string(),
                &self.funding.vout.to_string(),
            ],
        );
        utxo["confirmations"].as_u64().unwrap_or_default() >= 2
            && utxo["value"] == json!(self.value.to_btc())
            && utxo["scriptPubKey"]["hex"] == hex::encode(self.terms.script_pubkey())
    }
}

fn prepare_all(
    core: &Core,
    split: &SplitRequest,
    destinations: &[bitcoin::ScriptBuf],
    tickets: &[Ticket],
    coins: &[Coin],
    secret: Scalar,
) -> Option<Vec<Transaction>> {
    let tip = core.rpc("miner", "getblockcount", &[]).as_u64()?;
    if coins.len() != split.payments.len()
        || tickets.len() != split.payments.len()
        || destinations.len() != coins.len()
    {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    tickets
        .iter()
        .zip(coins)
        .zip(&split.payments)
        .zip(destinations)
        .map(|(((ticket, coin), (_, sats)), destination)| {
            if !seen.insert(coin.funding)
                || coin.value != Amount::from_sat(*sats)
                || coin.terms.hash != [0; 32]
                || u64::from(coin.terms.timeout) <= tip + 18
                || !coin.confirmed(core)
            {
                return None;
            }
            let claim = coin
                .adaptor
                .complete((secret + ticket.offset).to_bytes().into())?;
            let expected = coin
                .terms
                .key_claim_exact(
                    coin.funding,
                    coin.value,
                    destination.clone(),
                    Amount::from_sat(sats - FEE_SATS),
                )
                .ok()?;
            (claim.compute_txid() == expected.compute_txid()).then_some(claim)
        })
        .collect()
}

#[tokio::test]
#[ignore = "requires Docker with bitcoin/bitcoin:32.1"]
async fn three_delayed_key_path_payouts() {
    run(false, false).await;
}

#[tokio::test]
#[ignore = "requires Docker with bitcoin/bitcoin:32.1"]
async fn missing_last_provider_refunds_bitcoin_and_notes() {
    run(true, false).await;
}

#[tokio::test]
#[ignore = "requires Docker with bitcoin/bitcoin:32.1"]
async fn private_split_delayed_payouts() {
    run(false, true).await;
}

#[tokio::test]
#[ignore = "requires Docker with bitcoin/bitcoin:32.1"]
async fn private_split_missing_provider_refunds_both_sides() {
    run(true, true).await;
}

async fn confidential(
    net: &Net,
    ingress: &Party,
    split: &SplitRequest,
    refund: [u8; 32],
) -> Vec<Ticket> {
    use licash_api::swaps::{private::Client, SplitPayment};
    let payments: Vec<_> = split
        .payments
        .iter()
        .map(|&(address, amount)| SplitPayment { address, amount })
        .collect();
    let hub = net.hub(HUB).info();
    let client = Client::new(
        &hub.keysets[0],
        hub.address,
        split.base,
        refund,
        LOCK_EXPIRY - net.view(HUB).height(),
        &payments,
    )
    .unwrap();
    let plan = client.plan();
    let draft = ingress
        .private_draft(HUB, plan, LOCK_EXPIRY, u32::MAX)
        .await
        .unwrap();
    let proof = client.prove(&draft.challenge).unwrap();
    let id = ingress
        .record_private_lock(HUB, plan, LOCK_EXPIRY, &draft, &proof)
        .unwrap();
    let lock = ingress
        .follow_lock(&hex::encode(id.as_bytes()))
        .await
        .unwrap();
    assert_eq!(lock.state, LockState::Locked);
    assert_eq!(lock.amount, Msat::sats(TOTAL));
    payments
        .iter()
        .map(|p| Ticket {
            id: lock.id.clone(),
            sats: p.amount,
            point: split.base,
            offset: Scalar::ZERO,
        })
        .collect()
}

async fn run(abort: bool, private: bool) {
    let core = Core::new();
    let (net, ingress, providers) = setup().await;
    let mine = |blocks| {
        core.mine(blocks);
        net.mine(HUB, blocks, None);
    };
    let names = ["a", "b", "c"];
    for name in ["user", "ingress", "a", "b", "c"] {
        core.rpc("miner", "createwallet", &[name]);
        if name != "ingress" {
            core.rpc(
                "miner",
                "sendtoaddress",
                &[&destination(&core, name).to_string(), "0.003"],
            );
        }
    }
    core.mine(2);
    let secret = random_scalar();
    let base = Point::from_projective(&generator_mul(&secret));
    let deposit = Coin::fund(
        &core,
        "user",
        destination(&core, "ingress").script_pubkey(),
        205_000,
        DEPOSIT_TIMEOUT,
        base,
    );
    mine(2);
    assert!(deposit.confirmed(&core));
    let split = request(&providers, base);
    let tickets = if private {
        confidential(&net, &ingress, &split, deposit.terms.refund.serialize()).await
    } else {
        reserve(&ingress, &split).await.unwrap()
    };
    assert!(net.hub(HUB).lock_notices(0).unwrap().is_empty());
    let mut coins = Vec::new();
    let mut destinations = names.map(|_| destination(&core, "user").script_pubkey());
    for (i, ticket) in tickets.iter().enumerate() {
        mine(1 + OsRng.next_u32() % 7);
        if abort && i == 2 {
            break;
        }
        assert!(accepts(&providers[i], &ticket.id, ticket.sats, ticket.point).await);
        println!(
            "height {}: client requests {} sat from {}",
            net.view(HUB).height(),
            ticket.sats,
            names[i]
        );
        coins.push(Coin::fund(
            &core,
            names[i],
            destinations[i].clone(),
            ticket.sats,
            PAYOUT_TIMEOUT,
            ticket.point,
        ));
        assert!(prepare_all(&core, &split, &destinations, &tickets, &coins, secret).is_none());
    }
    mine(2);
    if !abort {
        destinations.swap(0, 1);
        assert!(prepare_all(&core, &split, &destinations, &tickets, &coins, secret).is_none());
        destinations.swap(0, 1);
    }
    let claims = prepare_all(&core, &split, &destinations, &tickets, &coins, secret);
    if abort {
        assert!(claims.is_none());
        assert_eq!(core.check(&deposit.refund)["allowed"], false);
        mine(PAYOUT_TIMEOUT - net.view(HUB).height());
        for coin in coins {
            core.send(&coin.refund);
        }
        mine(DEPOSIT_TIMEOUT - PAYOUT_TIMEOUT);
        for ticket in tickets {
            assert_eq!(
                ingress.follow_lock(&ticket.id).await.unwrap().state,
                LockState::Refunded
            );
        }
        core.send(&deposit.refund);
        mine(1);
        let user = core.rpc("user", "listunspent", &[]);
        assert!(user
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["txid"] == deposit.refund.compute_txid().to_string()));
        return;
    }
    let claims = claims.unwrap();
    for (i, claim) in claims.iter().enumerate() {
        let ticket = &tickets[i];
        assert_eq!(claim.input[0].witness.len(), 1);
        assert_eq!(claim.input[0].witness.nth(0).unwrap().len(), 64);
        core.send(claim);
        let raw = core.rpc(
            "miner",
            "getrawtransaction",
            &[&claim.compute_txid().to_string()],
        );
        let observed = deserialize(&hex::decode(raw.as_str().unwrap()).unwrap()).unwrap();
        let scalar = coins[i].adaptor.reveal(&observed).unwrap();
        providers[i].claim(HUB, &ticket.id, &scalar).await.unwrap();
        assert_eq!(available(&providers[i]).0, Msat::sats(ticket.sats));
        let LockState::Paid(paid) = ingress.follow_lock(&ticket.id).await.unwrap().state else {
            panic!("unpaid provider")
        };
        if i == 0 {
            let recovered = *ScalarBytes(paid).to_nonzero().unwrap() - ticket.offset;
            let take = deposit
                .adaptor
                .complete(recovered.to_bytes().into())
                .unwrap();
            core.send(&take);
        }
        println!(
            "height {}: user broadcasts {}",
            net.view(HUB).height(),
            claim.compute_txid()
        );
        mine(1 + OsRng.next_u32() % 5);
    }
    let unspent = core.rpc("user", "listunspent", &[]);
    for claim in claims {
        assert!(unspent
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["txid"] == claim.compute_txid().to_string()
                && o["amount"] == json!(claim.output[0].value.to_btc())));
    }
    assert_eq!(core.rpc("ingress", "getbalance", &[]), json!(0.002045));
}
