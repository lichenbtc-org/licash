//! Locks of a transaction's terms on the stack of `apps/e2e/run.sh`, over
//! Bitcoin Core: a taker locks notes for three makers until a CoinJoin `X`
//! Core's wallets build and sign is buried, and the makers are paid, the
//! taker refunded or the makers paid by default as the chain shows. Each
//! maker keeps a contract of graph 20 at the hub that claims the lock on
//! Bitcoin should the hub fail it, as the wallet requires to accept one: one
//! forces hers closed on a hub that goes silent after `X` is buried, and
//! claims the lock. The gate they open also lets a spend make up to 64
//! notes.

use anyhow::{ensure, Context};
use bitcoin::{consensus::deserialize, FeeRate, OutPoint, Transaction};
use licash::Msat;
use licash_api::{Settled, FEATURE_TX_LOCKS};
use licash_contracts::holder::activation::{guard_reveals, see_chain};
use licash_contracts::holder::recovery::{self, Stage};
use licash_contracts::holder::{self, Ask, Contract, Fate, Node};
use licash_e2e::{until, Eco, Wallet};
use licash_wallet::{LockState, TxExpected, TxLockTerms, TxOwed};
use serde_json::json;

/// The depth `X` must be buried at: the hub's `--tx-lock-min-depth`, which
/// it does not advertise, so a wallet's default depth falls short of it.
const TX_DEPTH: u32 = 6;

/// What each maker is paid, in sat.
const PAID: [u64; 3] = [5_000, 4_000, 3_000];

/// What a CoinJoin's input is worth, in sat, and its equal outputs.
const COIN: u64 = 10_000_000;
const EQUAL: u64 = 5_000_000;
const MINERS: u64 = 10_000;

/// What each of the two coins that pay a forced close is worth, in sat.
const CLOSE_COIN: u64 = 100_000;

/// The notes past her part that the maker of the forced close has a
/// contract protect, hub-funded, so that a cap above what she holds leaves
/// room for the lock in her claim.
const INBOUND: u32 = 100_000;

/// The sat of a maker's coin for a contract: its price and her part.
const MAKER_COIN: u64 = 200_000;

/// The balance a wallet holds.
fn held(wallet: &Wallet) -> anyhow::Result<Msat> {
    Ok(wallet.balance()?.iter().map(|b| b.available).sum())
}

/// A CoinJoin of three makers and a taker, as Core's wallets build it:
/// inputs of each, equal outputs for each and one change for the taker, all
/// native segwit.
struct Join {
    /// Without witnesses, as a lock names it.
    unsigned: Vec<u8>,
    txid: [u8; 32],
    /// Signed by the four wallets, for Core's mempool.
    signed: String,
    /// What the taker spends in it, and its wallet.
    taker: (OutPoint, String),
}

impl Join {
    async fn new(eco: &Eco) -> anyhow::Result<Self> {
        let mut wallets = Vec::new();
        for who in ["taker", "maker1", "maker2", "maker3"] {
            let (name, _) = eco.core_wallet(who, "wpkh").await?;
            let address = eco.in_wallet(&name, "getnewaddress", json!([])).await?;
            let address = address.as_str().context("an address")?.to_owned();
            eco.send_to(&address, COIN).await?;
            wallets.push(name);
        }
        eco.mine(1).await?;
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        for name in &wallets {
            let coins = eco.in_wallet(name, "listunspent", json!([1])).await?;
            let coin = coins.get(0).context("the wallet's coin")?;
            inputs.push(json!({ "txid": coin["txid"], "vout": coin["vout"] }));
            let address = eco.in_wallet(name, "getnewaddress", json!([])).await?;
            outputs.push(json!({ address.as_str().context("an address")?: btc(EQUAL) }));
        }
        let change = eco
            .in_wallet(&wallets[0], "getnewaddress", json!([]))
            .await?;
        let aggregate = 4 * COIN - 4 * EQUAL - MINERS;
        outputs.push(json!({ change.as_str().context("an address")?: btc(aggregate) }));
        let raw = eco
            .core("createrawtransaction", json!([inputs, outputs]))
            .await?;
        let raw = raw.as_str().context("a raw transaction")?.to_owned();
        let unsigned = hex::decode(&raw)?;
        let parsed: Transaction = deserialize(&unsigned)?;
        let mut signed = raw;
        for name in &wallets {
            let done = eco
                .in_wallet(name, "signrawtransactionwithwallet", json!([signed]))
                .await?;
            signed = done["hex"]
                .as_str()
                .context("a signed transaction")?
                .to_owned();
        }
        let whole: Transaction = deserialize(&hex::decode(&signed)?)?;
        ensure!(
            whole.input.iter().all(|i| !i.witness.is_empty()),
            "unsigned"
        );
        ensure!(whole.compute_txid() == parsed.compute_txid());
        let txid = *parsed.compute_txid().as_ref();
        let taker = parsed.input[0].previous_output;
        Ok(Self {
            unsigned,
            txid,
            signed,
            taker: (taker, wallets[0].clone()),
        })
    }

    /// A transaction of the taker's that spends what the join does of hers
    /// and nothing else: a conflict of it.
    async fn conflict(&self, eco: &Eco) -> anyhow::Result<String> {
        let (coin, wallet) = &self.taker;
        let to = eco.in_wallet(wallet, "getnewaddress", json!([])).await?;
        let inputs = json!([{ "txid": coin.txid.to_string(), "vout": coin.vout }]);
        let outputs = json!([{ to.as_str().context("an address")?: btc(COIN - MINERS) }]);
        let raw = eco
            .core("createrawtransaction", json!([inputs, outputs]))
            .await?;
        let signed = eco
            .in_wallet(wallet, "signrawtransactionwithwallet", json!([raw]))
            .await?;
        ensure!(signed["complete"] == true, "{signed}");
        Ok(signed["hex"].as_str().context("a signed spend")?.to_owned())
    }

    fn expected(&self, sat: u64) -> TxExpected {
        TxExpected {
            txid: self.txid,
            amount: Msat::sats(sat),
            min_depth: 1,
            latest_expiry: u32::MAX,
        }
    }
}

/// `sat` in bitcoin, as Core's RPC takes an amount.
fn btc(sat: u64) -> f64 {
    sat as f64 / 1e8
}

async fn send_raw(eco: &Eco, hex: &str) -> anyhow::Result<()> {
    eco.core("sendrawtransaction", json!([hex])).await?;
    Ok(())
}

/// A maker with a contract of graph 20 at `hub`, opened on a coin of hers
/// on Bitcoin, live, and her wallet told to accept a lock only as the
/// contract claims it.
async fn maker(
    eco: &Eco,
    hub: &str,
    name: &str,
    inbound: u32,
) -> anyhow::Result<(Wallet, Contract)> {
    let wallet = eco.wallet(name)?;
    wallet.add_hub(hub).await?;
    let path = wallet.path().to_owned();
    let node = Node(eco.chain().parse()?);
    wallet.watch_silent(None, eco.height().await?)?;
    let to = wallet.fallback_address()?.to_string();
    eco.send_to(&to, MAKER_COIN).await?;
    eco.mine(1).await?;
    until("her coin found", 60, || async {
        wallet.scan_silent(None, &node, 10_000).await?;
        Ok((!wallet.silent_coins()?.is_empty()).then_some(()))
    })
    .await?;
    let offered = eco.info(hub).await?.contracts.context("no contracts")?;
    let ask = Ask {
        blocks: offered.range.max_blocks.min(1_000),
        max_price: MAKER_COIN / 2,
        cap: None,
        inbound,
        deposit: None,
        setup: None,
    };
    let opened = holder::open_with(&wallet, &node, &path, hub, ask).await?;
    let live = until("her contract live", 600, || async {
        eco.mine(1).await?;
        let contracts = holder::resume(&wallet, &node, &path).await?;
        let found = contracts.into_iter().find(|c| c.id == opened.id);
        Ok(found.filter(|c| c.fate == Some(Fate::Live)))
    })
    .await?;
    guard_reveals(&wallet, &path);
    see_chain(&wallet, node);
    Ok((wallet, live))
}

/// The lock `id` as each maker's wallet follows it until the hub decides
/// it, mining nothing: what it settled on, with the notes it paid.
async fn settled(makers: &[(Wallet, Contract)], id: &str) -> anyhow::Result<Vec<TxOwed>> {
    until("the makers' lock decided", 120, || async {
        let mut all = Vec::new();
        for (wallet, _) in makers {
            let owed = wallet.follow_owed_tx_lock(id).await?;
            if owed.settled.is_none() {
                return Ok(None);
            }
            all.push(owed);
        }
        Ok(Some(all))
    })
    .await
}

/// `taker`'s lock at the first hub paying `payees` until `join`, expiring
/// `soon` blocks after the block the hub scanned, where its window begins:
/// the lock, and each payee's handover.
async fn locked(
    eco: &Eco,
    taker: &Wallet,
    payees: &[(licash::address::Address, Msat)],
    join: &Join,
    soon: u32,
) -> anyhow::Result<(licash_wallet::Lock, Vec<licash_wallet::TxHandover>)> {
    let hub = eco.hub(1);
    let locks = eco.info(hub).await?.locks.context("no locks")?;
    let terms = TxLockTerms {
        expiry: Some(locks.height + soon),
        depth: Some(TX_DEPTH),
        ..TxLockTerms::default()
    };
    Ok(taker.lock_tx(hub, payees, &join.unsigned, terms).await?)
}

/// Each maker's handover accepted, paying what it expects.
async fn accepted(
    makers: &[(Wallet, Contract)],
    join: &Join,
    handovers: &[licash_wallet::TxHandover],
) -> anyhow::Result<Vec<TxOwed>> {
    let mut owed = Vec::new();
    for (((wallet, _), handover), sat) in makers.iter().zip(handovers).zip(PAID) {
        let taken = wallet
            .accept_tx_lock(&handover.to_bytes(), &join.expected(sat))
            .await?;
        assert_eq!(taken.amount, Msat::sats(sat));
        owed.push(taken);
    }
    Ok(owed)
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn a_hub_of_graph_20_takes_transaction_locks_and_up_to_64_notes_in_a_spend(
) -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    let hub = eco.hub(1);
    let info = until("the gate open", 120, || async {
        let info = eco.info(hub).await?;
        Ok(info
            .features
            .iter()
            .any(|f| f == FEATURE_TX_LOCKS)
            .then_some(info))
    })
    .await?;
    assert_eq!(info.outputs_allowed(), 64, "{:?}", info.max_outputs);
    let locks = info.locks.context("the hub follows a chain")?;
    assert!(locks.min_depth >= 1);

    // A payment of 40 notes and the change: more than 16 a spend made.
    let alice = eco.wallet("splitter")?;
    eco.pay_in(&alice, hub, 20_000).await?;
    let amounts = vec![Msat::sats(100); 40];
    alice.reshape(hub, &amounts).await?;
    let notes = until("the 40 notes of the payment", 60, || async {
        alice.resume().await?;
        let notes = alice.notes()?;
        Ok((notes.len() == 41).then_some(notes))
    })
    .await?;
    assert_eq!(
        notes.iter().filter(|n| n.amount == Msat::sats(100)).count(),
        40
    );
    // 64 notes and the change are 65: more than a spend may make.
    let more = alice.reshape(hub, &[Msat::sats(1); 64]).await;
    assert!(
        matches!(more, Err(licash_wallet::Error::Invalid(_))),
        "{more:?}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn a_transaction_lock_on_a_coinjoin_pays_its_makers_refunds_its_taker_or_pays_by_default(
) -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    let hub = eco.hub(1);
    // The hub's wallet, funding the contracts' reserves, learned once a
    // minute.
    until("hub1's wallet funding a contract", 150, || async {
        let offered = eco.info(hub).await?.contracts.context("no contracts")?;
        Ok(offered
            .funds
            .is_none_or(|most| most >= offered.range.min_cap)
            .then_some(()))
    })
    .await?;
    let taker = eco.wallet("taker")?;
    eco.pay_in(&taker, hub, 60_000).await?;
    let start = held(&taker)?;
    let mut makers = Vec::new();
    for n in 1..=3 {
        makers.push(maker(&eco, hub, &format!("maker{n}"), 0).await?);
    }
    let payees: Vec<_> = makers
        .iter()
        .zip(PAID)
        .map(|((w, _), sat)| (w.address(), Msat::sats(sat)))
        .collect();
    let total = Msat::sats(PAID.iter().sum());

    // The CoinJoin seen at depth: each maker paid, the taker's lock paid.
    let join = Join::new(&eco).await?;
    let (first, handovers) = locked(&eco, &taker, &payees, &join, 40).await?;
    let owed = accepted(&makers, &join, &handovers).await?;
    assert!(owed
        .iter()
        .all(|o| o.txid == join.txid && o.settled.is_none()));
    assert!(held(&taker)? < start, "the lock holds none of her notes");
    send_raw(&eco, &join.signed).await?;
    eco.mine(1).await?;
    let depth = owed[0].depth;
    eco.mine(depth).await?;
    let decided = settled(&makers, &first.id).await?;
    assert!(decided.iter().all(|o| o.settled == Some(Settled::Pay)));
    for ((wallet, _), sat) in makers.iter().zip(PAID) {
        assert_eq!(held(wallet)?, Msat::sats(sat));
    }
    let paid = taker.follow_lock(&first.id).await?;
    assert_eq!(paid.state, LockState::Paid(join.txid), "{paid:?}");
    let after_pay = held(&taker)?;
    assert!(
        after_pay < start.saturating_sub(total),
        "{after_pay} of {start}"
    );

    // A conflict of a CoinJoin never mined, seen at depth: the taker
    // refunded all but the refund's fee, no maker paid.
    let join = Join::new(&eco).await?;
    let (second, handovers) = locked(&eco, &taker, &payees, &join, 40).await?;
    accepted(&makers, &join, &handovers).await?;
    send_raw(&eco, &join.conflict(&eco).await?).await?;
    eco.mine(1 + depth).await?;
    let decided = settled(&makers, &second.id).await?;
    assert!(decided.iter().all(|o| o.settled == Some(Settled::Refund)));
    let refunded = until("the taker refunded", 120, || async {
        let lock = taker.follow_lock(&second.id).await?;
        Ok((lock.state == LockState::Refunded).then_some(lock))
    })
    .await?;
    assert_eq!(refunded.state, LockState::Refunded);
    let after_refund = held(&taker)?;
    let lost = after_pay.saturating_sub(after_refund);
    assert!(lost < Msat::sats(100), "the refund cost {lost}");
    for ((wallet, _), sat) in makers.iter().zip(PAID) {
        assert_eq!(held(wallet)?, Msat::sats(sat), "a maker paid again");
    }

    // Neither seen: the makers are paid once the lock expired at depth.
    let join = Join::new(&eco).await?;
    let (third, handovers) = locked(&eco, &taker, &payees, &join, 12).await?;
    let owed = accepted(&makers, &join, &handovers).await?;
    let hub_height = eco.info(hub).await?.locks.context("no locks")?.height;
    let owed_at = owed[0].expiry + owed[0].depth;
    let early = settled_now(&makers, &third.id).await?;
    assert!(early.iter().all(|o| o.settled.is_none()));
    eco.mine(owed_at.saturating_sub(hub_height) + 1).await?;
    let decided = settled(&makers, &third.id).await?;
    assert!(decided.iter().all(|o| o.settled == Some(Settled::Pay)));
    for ((wallet, _), sat) in makers.iter().zip(PAID) {
        assert_eq!(held(wallet)?, Msat::sats(2 * sat));
    }
    let paid = taker.follow_lock(&third.id).await?;
    assert_eq!(paid.state, LockState::Paid(join.txid), "{paid:?}");
    Ok(())
}

/// Each maker's lock `id` as it stands now, undecided or not.
async fn settled_now(makers: &[(Wallet, Contract)], id: &str) -> anyhow::Result<Vec<TxOwed>> {
    let mut all = Vec::new();
    for (wallet, _) in makers {
        all.push(wallet.follow_owed_tx_lock(id).await?);
    }
    Ok(all)
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn a_maker_whose_hub_goes_silent_claims_a_transaction_lock_on_bitcoin() -> anyhow::Result<()>
{
    let eco = Eco::up().await?;
    let hub = eco.hub(1);
    until("hub1's wallet funding a contract", 150, || async {
        let offered = eco.info(hub).await?.contracts.context("no contracts")?;
        Ok(offered
            .funds
            .is_none_or(|most| most >= offered.range.min_cap)
            .then_some(()))
    })
    .await?;
    let taker = eco.wallet("taker")?;
    eco.pay_in(&taker, hub, 20_000).await?;
    let makers = [maker(&eco, hub, "maker", INBOUND).await?];
    let payees = [(makers[0].0.address(), Msat::sats(PAID[0]))];
    let join = Join::new(&eco).await?;
    let (lock, handovers) = locked(&eco, &taker, &payees, &join, 40).await?;
    let owed = accepted(&makers, &join, &handovers).await?;
    send_raw(&eco, &join.signed).await?;
    eco.mine(1 + owed[0].depth).await?;
    assert_eq!(lock.id, owed[0].id);

    // Two coins of hers on Bitcoin pay the close: one its fees, another a
    // challenge's.
    let node = Node(eco.chain().parse()?);
    let to = makers[0].0.fallback_address()?.to_string();
    for _ in 0..2 {
        eco.send_to(&to, CLOSE_COIN).await?;
    }
    eco.mine(1).await?;
    until("her coins found", 60, || async {
        makers[0].0.scan_silent(None, &node, 10_000).await?;
        Ok((makers[0].0.silent_coins()?.len() >= 2).then_some(()))
    })
    .await?;

    // The hub goes silent before it issues her notes, and stays so.
    eco.stop("hub1").await?;
    let forced = force_closed(&eco, &makers[0]).await;
    eco.start("hub1").await?;
    let (claimed, paid) = forced?;
    let funded = makers[0].1.funded;
    assert_eq!(claimed, funded + PAID[0], "she claimed {claimed} sat");
    assert!(paid >= claimed, "Bitcoin paid her {paid} sat of {claimed}");
    Ok(())
}

/// Mine `blocks` without waiting for the hubs, one of which is stopped.
async fn mine_silently(eco: &Eco, blocks: u32) -> anyhow::Result<()> {
    let to = eco.miner_address("bech32").await?;
    eco.core("generatetoaddress", json!([blocks, to])).await?;
    Ok(())
}

/// The forced close of `maker`'s contract, driven block by block to her
/// timeout's confirmation: what she claimed and what it paid, in sat.
async fn force_closed(eco: &Eco, maker: &(Wallet, Contract)) -> anyhow::Result<(u64, u64)> {
    let (wallet, contract) = maker;
    let file = wallet.path().to_owned();
    let node = Node(eco.chain().parse()?);
    let rate = FeeRate::from_sat_per_vb_u32(2);
    let mut now = recovery::force_close(wallet, &node, &file, &contract.id, rate).await?;
    for _ in 0..40 {
        ensure!(now.error.is_none(), "{now:?}");
        if matches!(now.stage, Stage::TimedOut | Stage::Sweeping | Stage::Done) {
            break;
        }
        let tip = eco.height().await?;
        let blocks = now
            .next_at
            .map_or(1, |at| at.saturating_sub(1 + tip).max(1));
        mine_silently(eco, blocks).await?;
        now = recovery::advance(wallet, &node, &file, rate)
            .await?
            .into_iter()
            .find(|r| r.id == contract.id)
            .context("her recovery")?;
    }
    let timeout = now.timeout.context("no timeout")?;
    let at = now.timed_out_at.context("not in a block")?;
    let block = eco.core("getblockhash", json!([at])).await?;
    let found = eco
        .core(
            "getrawtransaction",
            json!([timeout.to_string(), true, block]),
        )
        .await?;
    let paid: f64 = found["vout"]
        .as_array()
        .context("outputs")?
        .iter()
        .filter_map(|o| o["value"].as_f64())
        .sum();
    Ok((now.claimed, (paid * 1e8).round() as u64))
}
