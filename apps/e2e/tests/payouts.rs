//! Notes paid out to an address on Bitcoin through the stack's swap
//! provider, which pays its coins on Bitcoin Core, on the stack of
//! `apps/e2e/run.sh`, which runs these: Core's mempool and blocks take the
//! provider's coin, the wallet's claim and the provider's claim of the lock.

use anyhow::Context;
use bitcoin::FeeRate;
use licash::Msat;
use licash_api::swaps::State;
use licash_e2e::{until, Eco};
use licash_nostr::{wallet::payout_providers, Route};
use licash_wallet::{LockState, PayoutState};
use serde_json::json;

/// What the provider holds on chain for the tests.
const COINS: u64 = 300_000;

/// The provider funded on chain with `COINS`, once: what it pays out now.
async fn funded(eco: &Eco, amount: u64) -> anyhow::Result<()> {
    let max = || async {
        let info = eco.swaps_info().await?;
        let chain = info
            .chain
            .context("the provider pays nothing out on Bitcoin")?;
        anyhow::Ok(chain.max)
    };
    if max().await? >= amount {
        return Ok(());
    }
    let address = eco.exec("swaps", &["licash-swaps", "address"]).await?;
    let address = String::from_utf8(address)?;
    eco.send_to(address.trim(), COINS).await?;
    eco.mine(1).await?;
    until("the provider's coins found", 120, || async {
        Ok((max().await? >= amount).then_some(()))
    })
    .await
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn notes_are_paid_out_to_a_bitcoin_address_through_the_provider() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    let hub1 = eco.hub(1);
    funded(&eco, 20_000).await?;
    let info = eco.swaps_info().await?.chain.unwrap();
    // As docker-compose.yml sets it.
    assert_eq!((info.min, info.margin), (1_000, 36), "{info:?}");

    let alice = eco.wallet("payer")?;
    eco.pay_in(&alice, hub1, 30_000).await?;
    let payee = eco.miner_address("bech32m").await?;
    let rate = FeeRate::from_sat_per_vb_u32(1);
    // Found on the relay it announces itself on, as the app finds it.
    let relays = [eco.relay().to_owned()];
    let found = payout_providers(
        &alice,
        &relays,
        &Route::Direct,
        (hub1, &payee),
        10_000,
        (Msat::sats(3_000), rate),
    )
    .await?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].url.as_str(), eco.swaps());
    // Proven already, in any kind of service: alice was paid in through
    // it (`Eco::pay_in` receives through the stack's provider).
    assert!(
        alice.proven_providers()?.contains(&found[0].url),
        "{found:?}"
    );
    let quote = alice
        .payout_quote(eco.swaps(), hub1, &payee, 10_000, Msat::sats(3_000), rate)
        .await?;
    // As asked, each under a ticket of its own.
    let asked =
        |q: &licash_wallet::PayoutQuote| (q.info.clone(), q.amount, q.budget, q.fee, q.lock_fee);
    assert_eq!(asked(&found[0].quote), asked(&quote));
    assert_ne!(found[0].quote.ticket, quote.ticket);
    let payout = alice.payout(&quote).await?;
    assert_eq!(payout.hash, quote.ticket);
    assert_eq!(payout.state, PayoutState::Open, "{payout:?}");
    assert_eq!((payout.budget, payout.fee), (quote.budget, quote.fee));
    let lock = payout.lock.clone().context("a lock")?;
    let theirs = eco.payout_state(&lock).await?;
    assert_eq!(theirs.value, 10_000 + payout.budget);

    // Claimed once the provider's coin confirmed, the claim broadcast.
    eco.mine(1).await?;
    let claimed = until("the payout claimed", 120, || async {
        let followed = alice.follow_payout(&payout.hash, &eco).await;
        for claim in alice.payout_claims()? {
            eco.broadcast(&claim).await?;
        }
        match followed {
            Ok(p) if p.state == PayoutState::Claimed => Ok(Some(p)),
            Ok(p) if p.state == PayoutState::Open => Ok(None),
            Ok(p) => anyhow::bail!("{p:?}"),
            Err(licash_wallet::Error::Pending { .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    })
    .await?;
    let funding = claimed.funding.context("the provider's coin")?;
    let claim = claimed.claim.context("the claim")?;
    assert_eq!(theirs.refund.0.len(), 32);

    // The payee gets exactly the amount once the claim confirms.
    let height = eco.mine(1).await?;
    let done = alice.follow_payout(&payout.hash, &eco).await?;
    assert_eq!(done.state, PayoutState::Done, "{done:?}");
    let block = eco.core("getblockhash", json!([height])).await?;
    let tx = eco
        .core("getrawtransaction", json!([claim.to_string(), 1, block]))
        .await?;
    assert_eq!(tx["vin"][0]["txid"], funding.txid.to_string());
    // By the coin's key path, signed with the provider told the preimage:
    // a signature alone, none of the lock's script, hash or preimage.
    let witness = tx["vin"][0]["txinwitness"]
        .as_array()
        .context("a witness")?;
    assert_eq!(witness.len(), 1, "{tx}");
    assert_eq!(witness[0].as_str().map(str::len), Some(128), "{tx}");
    let outputs = tx["vout"].as_array().context("outputs")?;
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0]["scriptPubKey"]["address"], payee.as_str());
    assert_eq!(outputs[0]["value"].as_f64(), Some(10_000.0 / 1e8));

    // The provider, told the preimage, claimed the lock.
    until("the provider paid", 120, || async {
        Ok((eco.payout_state(&lock).await?.state == State::Done).then_some(()))
    })
    .await?;
    alice.resume().await?;
    let ours = alice.locks()?.into_iter().find(|l| l.id == lock).unwrap();
    assert!(matches!(ours.state, LockState::Paid(_)), "{ours:?}");
    let status = eco
        .exec("swaps", &["licash-swaps", "status", "--json"])
        .await?;
    let status: serde_json::Value = serde_json::from_slice(&status)?;
    let swaps = status["swaps"].as_array().context("swaps")?;
    let ours = swaps
        .iter()
        .find(|s| s["id"] == lock.as_str())
        .context("ours")?;
    assert_eq!(
        (&ours["stage"], &ours["to"]),
        (&json!("done"), &json!("bitcoin:regtest"))
    );
    assert!(status["onchain"]["free"].as_u64() > Some(0), "{status}");

    // Beyond what it pays out (its largest coin less the claim's fee): Alice
    // locks nothing.
    let max = eco.swaps_info().await?.chain.unwrap().max;
    let e = alice
        .payout_quote(eco.swaps(), hub1, &payee, max, Msat::sats(3_000), rate)
        .await
        .unwrap_err();
    assert!(
        matches!(&e, licash_wallet::Error::OutsideRange { most, asked, .. } if most < asked && *asked == max),
        "{e}"
    );
    assert_eq!(alice.payouts()?.len(), 1);
    // Paid out through before: found first from now on, once the provider
    // found its change again (told the preimage, it is done before any
    // claim confirms, its wallet's scan perhaps not caught up).
    until("the provider's change found", 120, || async {
        let max = eco.swaps_info().await?.chain.map_or(0, |c| c.max);
        Ok((max >= 10_000).then_some(()))
    })
    .await?;
    let found = payout_providers(
        &alice,
        &relays,
        &Route::Direct,
        (hub1, &payee),
        10_000,
        (Msat::sats(3_000), rate),
    )
    .await?;
    // A payout served too: proven still.
    assert!(
        alice.proven_providers()?.contains(&found[0].url),
        "{found:?}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn fee_spike_after_the_provider_learns_the_preimage() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    funded(&eco, 20_000).await?;
    let alice = eco.wallet("stuck")?;
    let hub = eco.hub(1);
    eco.pay_in(&alice, hub, 30_000).await?;
    let payee = eco.miner_address("bech32m").await?;
    let rate = FeeRate::from_sat_per_vb_u32(2);
    let quote = alice
        .payout_quote(eco.swaps(), hub, &payee, 10_000, Msat::sats(3_000), rate)
        .await?;
    let payout = alice.payout(&quote).await?;
    let lock = payout.lock.context("the payout lock")?;
    eco.mine(1).await?;
    let mut claim = until("the cosigned claim", 120, || async {
        match alice.follow_payout(&payout.hash, &eco).await {
            Ok(_) | Err(licash_wallet::Error::Pending { .. }) => Ok(alice.payout_claims()?.pop()),
            Err(e) => Err(e.into()),
        }
    })
    .await?;
    assert_eq!(claim.input[0].witness.len(), 1);
    assert_eq!(claim.output[0].value.to_sat(), payout.amount);
    eco.broadcast(&claim).await?;
    let timeout = until("the provider paid before confirmation", 120, || async {
        let swap = eco.payout_state(&lock).await?;
        Ok((swap.state == State::Done).then_some(swap.timeout))
    })
    .await?;

    let mut tip = eco.height().await?;
    assert!(tip < timeout - licash_wallet::CLAIM_ROOM);
    let miner = eco.miner_address("bech32m").await?;
    for (left, multiple) in [(12, 1), (11, 2), (8, 4), (5, 8), (2, 16)] {
        while tip < timeout - left {
            eco.core("generateblock", json!([miner, []])).await?;
            tip += 1;
        }
        assert!(matches!(
            alice.follow_payout(&payout.hash, &eco).await,
            Err(licash_wallet::Error::Pending { .. })
        ));
        let next = alice.payout_claims()?.pop().context("claim lost")?;
        if left == licash_wallet::CLAIM_ROOM {
            assert_eq!(next, claim);
            continue;
        }
        assert_eq!(
            next.input[0].previous_output,
            claim.input[0].previous_output
        );
        assert!(next.input[0].witness.len() > 1);
        assert_eq!(next.output.len(), 1);
        assert_eq!(next.output[0].script_pubkey, claim.output[0].script_pubkey);
        assert!(next.output[0].value < claim.output[0].value);
        assert!(next.output[0].value.to_sat() >= quote.least_amount);
        let fee = payout.amount + payout.budget - next.output[0].value.to_sat();
        let expected = multiple * payout.budget;
        let dust = next.output[0].script_pubkey.minimal_non_dust();
        if expected >= payout.amount + payout.budget - dust.to_sat() {
            assert_eq!(next.output[0].value, dust);
        } else {
            assert!((expected - multiple..=expected).contains(&fee), "{fee}");
        }
        eco.broadcast(&next).await?;
        let pool = eco.core("getrawmempool", json!([])).await?;
        let ids = pool.as_array().context("mempool")?;
        assert!(!ids.contains(&json!(claim.compute_txid())));
        assert!(ids.contains(&json!(next.compute_txid())));
        claim = next;
    }
    assert!(eco.mine(1).await? < timeout);
    let done = alice.follow_payout(&payout.hash, &eco).await?;
    assert_eq!(done.state, PayoutState::Done);
    assert_eq!(done.claim, Some(claim.compute_txid()));
    let settlement = done.settlement.context("missing confirmed payout")?;
    assert_eq!(settlement.amount, claim.output[0].value.to_sat());
    assert!(settlement.amount >= quote.least_amount);
    assert_eq!(
        settlement.fee + settlement.amount,
        payout.amount + payout.budget
    );
    assert_eq!(settlement.miner_fee, settlement.fee);
    let paid = eco
        .core("gettxout", json!([claim.compute_txid(), 0]))
        .await?;
    assert_eq!(paid["scriptPubKey"]["address"], payee);
    assert_eq!(paid["value"].as_f64(), Some(claim.output[0].value.to_btc()));
    assert!(alice.payout_claims()?.is_empty());
    assert_eq!(eco.payout_state(&lock).await?.state, State::Done);
    Ok(())
}

/// A mempool filled (Core's `-maxmempool`, docker-compose.yml) at a rate
/// between the claim's first and four times it: the claim, in it already,
/// is evicted, and made again is refused until its rate, rising to the
/// timeout, beats the mempool's minimum. Then a block of Core's own mines
/// it before the filler, the payee paid no less than quoted.
#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn a_congested_mempool_evicts_the_claim_until_its_fee_rises_past_it() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    let filled = congested(&eco).await;
    let cleared = eco.uncongest().await;
    filled?;
    cleared
}

async fn congested(eco: &Eco) -> anyhow::Result<()> {
    funded(eco, 20_000).await?;
    let coins = eco.filler_coins(80).await?;
    let alice = eco.wallet("congested")?;
    let hub = eco.hub(1);
    eco.pay_in(&alice, hub, 30_000).await?;
    let payee = eco.miner_address("bech32m").await?;
    let rate = FeeRate::from_sat_per_vb_u32(2);
    let quote = alice
        .payout_quote(eco.swaps(), hub, &payee, 10_000, Msat::sats(3_000), rate)
        .await?;
    let payout = alice.payout(&quote).await?;
    let lock = payout.lock.context("the payout lock")?;
    eco.mine(1).await?;
    let claim = until("the cosigned claim", 120, || async {
        match alice.follow_payout(&payout.hash, eco).await {
            Ok(_) | Err(licash_wallet::Error::Pending { .. }) => Ok(alice.payout_claims()?.pop()),
            Err(e) => Err(e.into()),
        }
    })
    .await?;
    eco.broadcast(&claim).await?;
    let timeout = until("the provider paid before confirmation", 120, || async {
        let swap = eco.payout_state(&lock).await?;
        Ok((swap.state == State::Done).then_some(swap.timeout))
    })
    .await?;
    let first = quote.budget * 1000 / claim.vsize() as u64;
    let flood = first * 22 / 10;
    let least = eco
        .evict(&coins, flood, (claim.compute_txid(), first))
        .await?;

    let mut tip = eco.height().await?;
    let miner = eco.miner_address("bech32m").await?;
    let (mut refused, mut taken) = (0, None);
    for left in (1..licash_wallet::CLAIM_ROOM).rev() {
        while tip < timeout - left {
            eco.core("generateblock", json!([miner, []])).await?;
            tip += 1;
        }
        assert!(matches!(
            alice.follow_payout(&payout.hash, eco).await,
            Err(licash_wallet::Error::Pending { .. })
        ));
        let next = alice.payout_claims()?.pop().context("claim lost")?;
        let paid = payout.amount + payout.budget - next.output[0].value.to_sat();
        let rate = paid * 1000 / next.vsize() as u64;
        match eco.broadcast(&next).await {
            Ok(_) => {
                assert!(rate > least, "{rate} taken under {least}");
                taken = Some(next);
                break;
            }
            Err(e) => {
                assert!(rate <= least + 1_000, "{rate} refused over {least}: {e:#}");
                assert!(format!("{e:#}").contains("min fee not met"), "{e:#}");
                refused += 1;
            }
        }
    }
    let taken = taken.context("no claim beat the mempool's minimum")?;
    assert!(refused > 0, "no claim was refused");
    assert!(eco.mine(1).await? < timeout);
    let done = alice.follow_payout(&payout.hash, eco).await?;
    assert_eq!(done.state, PayoutState::Done);
    assert_eq!(done.claim, Some(taken.compute_txid()));
    let settlement = done.settlement.context("missing confirmed payout")?;
    assert_eq!(settlement.amount, taken.output[0].value.to_sat());
    assert!(settlement.amount >= quote.least_amount);
    assert!(!eco.holds(taken.compute_txid()).await);
    Ok(())
}

/// Notes paid out to a silent payment address: the provider's coin claimed
/// to the output only its payee finds, by the tweak its hub serves of the
/// claim as of any spend.
#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn notes_are_paid_out_to_a_silent_payment_address() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    let hub1 = eco.hub(1);
    funded(&eco, 20_000).await?;
    let alice = eco.wallet("silent-payer")?;
    eco.pay_in(&alice, hub1, 30_000).await?;
    let bob = eco.wallet("silent-payee")?;
    bob.add_hub(hub1).await?;
    let from = eco.height().await?;
    bob.watch_silent(hub1, from)?;
    let to = bob.silent_keys().address().to_string();
    let rate = FeeRate::from_sat_per_vb_u32(1);
    let quote = alice
        .payout_quote(eco.swaps(), hub1, &to, 10_000, Msat::sats(3_000), rate)
        .await?;
    let payout = alice.payout(&quote).await?;
    assert_eq!(payout.address, to);
    let lock = payout.lock.clone().context("a lock")?;

    eco.mine(1).await?;
    until("the payout claimed", 120, || async {
        let followed = alice.follow_payout(&payout.hash, &eco).await;
        for claim in alice.payout_claims()? {
            eco.broadcast(&claim).await?;
        }
        match followed {
            Ok(p) if p.state == PayoutState::Claimed => Ok(Some(p)),
            Ok(p) if p.state == PayoutState::Open => Ok(None),
            Ok(p) => anyhow::bail!("{p:?}"),
            Err(licash_wallet::Error::Pending { .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    })
    .await?;
    eco.mine(1).await?;
    let done = alice.follow_payout(&payout.hash, &eco).await?;
    assert_eq!(done.state, PayoutState::Done, "{done:?}");

    // Bob finds exactly the amount, of his hub's tweaks.
    let found = until("the payee's coin found", 120, || async {
        let scanned = bob.scan_silent(hub1, &eco, u32::MAX).await?;
        Ok((!scanned.found.is_empty()).then_some(scanned.found))
    })
    .await?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].value, 10_000);
    until("the provider paid", 120, || async {
        Ok((eco.payout_state(&lock).await?.state == State::Done).then_some(()))
    })
    .await?;
    Ok(())
}

/// Whether Bitcoin Core's mempool takes a claim of a coin locked to the
/// claim leaf of a payout's HTLC, `sized` or not, by a preimage of `len`
/// bytes: the coin paid, mined, and the claim signed by the claim key.
async fn claim_taken(eco: &Eco, sized: bool, len: usize) -> anyhow::Result<bool> {
    use bitcoin::{
        consensus::encode::serialize_hex,
        hashes::{sha256, Hash},
        key::{Keypair, Secp256k1},
        secp256k1::{Message, SecretKey},
        sighash::{Prevouts, SighashCache},
        taproot::LeafVersion,
        transaction, Amount, Network, OutPoint, ScriptBuf, Sequence, TapLeafHash, TapSighashType,
        Transaction, TxIn, TxOut, Txid, Witness,
    };
    use licash_onchain::deposit::Htlc;

    let secp = Secp256k1::new();
    let claim = SecretKey::from_slice(&[0x31; 32])?;
    let refund = SecretKey::from_slice(&[0x32; 32])?;
    let preimage = vec![7; len];
    let htlc = Htlc {
        hash: sha256::Hash::hash(&preimage).to_byte_array(),
        claim: claim.x_only_public_key(&secp).0,
        refund: refund.x_only_public_key(&secp).0,
        timeout: 100_000,
        sized,
    };
    let value = Amount::from_sat(100_000);
    let address = htlc.address(Network::Regtest).to_string();
    let txid = eco.send_to(&address, value.to_sat()).await?;
    let paid = eco.core("getrawtransaction", json!([txid, true])).await?;
    let vout = paid["vout"]
        .as_array()
        .context("outputs")?
        .iter()
        .find(|o| o["scriptPubKey"]["address"] == address.as_str())
        .and_then(|o| o["n"].as_u64())
        .context("the coin's output")?;
    eco.mine(1).await?;
    let script = htlc.claim_script();
    let control = htlc
        .spend_info()
        .control_block(&(script.clone(), LeafVersion::TapScript))
        .context("the claim leaf")?;
    let mut tx = Transaction {
        version: transaction::Version::TWO,
        lock_time: bitcoin::absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint::new(txid.parse::<Txid>()?, vout as u32),
            script_sig: ScriptBuf::new(),
            sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
            witness: Witness::new(),
        }],
        output: vec![TxOut {
            value: value - Amount::from_sat(1_000),
            script_pubkey: htlc.script_pubkey(),
        }],
    };
    let prevout = TxOut {
        value,
        script_pubkey: htlc.script_pubkey(),
    };
    let sighash = SighashCache::new(&tx).taproot_script_spend_signature_hash(
        0,
        &Prevouts::All(&[prevout]),
        TapLeafHash::from_script(&script, LeafVersion::TapScript),
        TapSighashType::Default,
    )?;
    let keypair = Keypair::from_secret_key(&secp, &claim);
    let signature =
        secp.sign_schnorr_no_aux_rand(&Message::from_digest(sighash.to_byte_array()), &keypair);
    let mut witness = Witness::new();
    witness.push(signature.as_ref());
    witness.push(&preimage);
    witness.push(script.as_bytes());
    witness.push(control.serialize());
    tx.input[0].witness = witness;
    let tested = eco
        .core("testmempoolaccept", json!([[serialize_hex(&tx)]]))
        .await?;
    tested[0]["allowed"].as_bool().context("a verdict")
}

/// A payout's coin is claimed with a preimage of 32 bytes only once its
/// claim is sized: an unsized claim leaf lets a client who chose the hash
/// claim with a longer preimage, one no lock takes.
#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn a_sized_claim_takes_a_preimage_of_32_bytes_only() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    assert!(claim_taken(&eco, false, 33).await?);
    assert!(!claim_taken(&eco, true, 33).await?);
    assert!(!claim_taken(&eco, true, 31).await?);
    assert!(claim_taken(&eco, true, 32).await?);
    Ok(())
}
