//! A wallet holding notes at both hubs, neither enough alone, pays a
//! Lightning invoice through the swap provider from both at once, on the
//! stack of `apps/e2e/run.sh`, which runs these.

use anyhow::Context;
use licash::Msat;
use licash_api::swaps::State;
use licash_e2e::{until, Eco, Wallet, OUTSIDE};
use licash_wallet::{Lock, LockState};

/// What `wallet` can spend at `hub`.
fn available_at(wallet: &Wallet, hub: &str) -> Msat {
    let balance = wallet.balance().unwrap();
    balance
        .iter()
        .find(|b| b.hub == hub)
        .map_or(Msat::ZERO, |b| b.available)
}

/// What `wallet` paid its hubs on its payments to itself, which make the
/// exact notes a lock to a hub locks.
fn exact_fees(wallet: &Wallet) -> Msat {
    let me = wallet.address();
    let sends = wallet.sends().unwrap();
    sends.iter().filter(|s| s.payee == me).map(|s| s.fee).sum()
}

/// The locks of `wallet` under `hash`, one at each hub, by hub.
fn locks_under(wallet: &Wallet, hash: &str) -> Vec<Lock> {
    let mut locks: Vec<Lock> = (wallet.locks().unwrap().into_iter())
        .filter(|l| hex::encode(l.hash) == hash)
        .collect();
    locks.sort_by(|a, b| a.hub.cmp(&b.hub));
    locks
}

/// Follow every lock under `hash` until each is `done`.
async fn until_all(
    wallet: &Wallet,
    hash: &str,
    done: impl Fn(&LockState) -> bool,
) -> anyhow::Result<Vec<Lock>> {
    until(&format!("the locks under {hash}"), 180, || async {
        let mut followed = Vec::new();
        for lock in locks_under(wallet, hash) {
            match wallet.follow_lock(&lock.id).await {
                Ok(lock) => followed.push(lock),
                Err(licash_wallet::Error::Pending { .. }) => return Ok(None),
                Err(e) => return Err(e.into()),
            }
        }
        let all = followed.len() == 2 && followed.iter().all(|l| done(&l.state));
        Ok(all.then_some(followed))
    })
    .await
}

/// An invoice of the outside node for `sat`, its final delta short enough
/// for the provider's slack and it to fit hub2's locks of 144 blocks.
async fn short_invoice(eco: &Eco, sat: u64) -> anyhow::Result<(String, String)> {
    let args = [
        "addinvoice",
        "--amt",
        &sat.to_string(),
        "--cltv_expiry_delta",
        "24",
    ];
    let added = eco.lncli(OUTSIDE, &args).await?;
    let request = added["payment_request"].as_str().context("a request")?;
    let hash = added["r_hash"].as_str().context("a hash")?;
    Ok((request.to_owned(), hash.to_owned()))
}

fn hex_32(text: &str) -> [u8; 32] {
    let mut bytes = [0; 32];
    hex::decode_to_slice(text, &mut bytes).unwrap();
    bytes
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn an_invoice_no_hub_covers_is_paid_by_the_provider_from_locks_at_both() -> anyhow::Result<()>
{
    let eco = Eco::up().await?;
    let (hub1, hub2) = (eco.hub(1), eco.hub(2));
    let nora = eco.wallet("nora")?;
    eco.pay_in(&nora, hub1, 10_000).await?;
    eco.pay_in(&nora, hub2, 10_000).await?;
    let (held1, held2) = (available_at(&nora, hub1), available_at(&nora, hub2));

    // 14,000 and the provider's fee: more than either hub holds, less than
    // both.
    let (request, hash) = short_invoice(&eco, 14_000).await?;
    let offer = eco.swaps_info().await?;
    let terms = offer
        .lightning
        .as_ref()
        .expect("the provider pays invoices");
    let asked = terms.pays(Msat::sats(14_000));
    assert!(asked > held1 && asked > held2 && asked < held1 + held2);
    let first = nora
        .pay_invoice_via_any(eco.swaps(), &request, Msat::sats(1_000))
        .await?;

    // One lock at each hub, all under the invoice's hash, to the provider,
    // together paying what it asks.
    let locks = locks_under(&nora, &hash);
    let hubs: Vec<&str> = locks.iter().map(|l| l.hub.as_str()).collect();
    let mut both = [hub1, hub2];
    both.sort();
    assert_eq!(hubs, both);
    assert!(locks.iter().all(|l| l.payee == offer.address));
    assert!(locks.iter().any(|l| l.id == first.id));
    let paid = locks.iter().fold(Msat::ZERO, |sum, l| sum + l.amount);
    assert_eq!(paid, asked);

    // The provider pays the invoice once, and claims both locks with its
    // preimage.
    let settled = until_all(&nora, &hash, |s| matches!(s, LockState::Paid(_))).await?;
    let (state, preimage) = eco.invoice_state(OUTSIDE, &hash).await?;
    assert_eq!(state, "SETTLED");
    assert!(settled
        .iter()
        .all(|l| l.state == LockState::Paid(hex_32(&preimage))));
    let payment = until(
        &format!("the provider's payment for {}", first.id),
        180,
        || async {
            let payment = eco.lightning_payment(&first.id).await?;
            Ok((payment.state == State::Done).then_some(payment))
        },
    )
    .await?;
    assert_eq!(payment.preimage()?, Some(hex_32(&preimage)));
    assert_eq!(payment.amount, Msat::sats(14_000));

    // Each hub's balance dropped by its lock at least; together by what
    // the locks cost and the hubs' fees for their exact notes.
    for lock in &settled {
        let (before, after) = match lock.hub == hub1 {
            true => (held1, available_at(&nora, hub1)),
            false => (held2, available_at(&nora, hub2)),
        };
        assert!(before - after >= lock.amount, "{lock:?}");
    }
    let cost = settled
        .iter()
        .map(|l| l.cost.expect("a settled lock's cost"))
        .sum::<Msat>();
    let after = available_at(&nora, hub1) + available_at(&nora, hub2);
    assert_eq!(after, held1 + held2 - cost - exact_fees(&nora));
    Ok(())
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn a_payment_from_both_hubs_the_provider_fails_has_both_locks_refunded_at_once(
) -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    let (hub1, hub2) = (eco.hub(1), eco.hub(2));
    let owen = eco.wallet("owen")?;
    eco.pay_in(&owen, hub1, 10_000).await?;
    eco.pay_in(&owen, hub2, 10_000).await?;
    let before = available_at(&owen, hub1) + available_at(&owen, hub2);

    // The invoice's node is down: the provider's node finds no route, and
    // fails the payment.
    let (request, hash) = short_invoice(&eco, 14_000).await?;
    eco.stop(OUTSIDE).await?;
    let paying = owen
        .pay_invoice_via_any(eco.swaps(), &request, Msat::sats(1_000))
        .await;
    let first = match paying {
        Ok(first) => first,
        Err(e) => {
            eco.start(OUTSIDE).await?;
            return Err(e.into());
        }
    };
    assert_eq!(locks_under(&owen, &hash).len(), 2);
    let refunded = until_all(&owen, &hash, |s| *s == LockState::Refunded).await;
    eco.start(OUTSIDE).await?;
    let refunded = refunded?;

    // Both refunded before either expired: only the hubs' refund fees and
    // fees for the exact notes are lost.
    let height = eco.height().await?;
    assert!(refunded.iter().all(|l| l.expiry > height), "{refunded:?}");
    let payment = eco.lightning_payment(&first.id).await?;
    assert_eq!(payment.state, State::Failed);
    let (state, _) = eco.invoice_state(OUTSIDE, &hash).await?;
    assert_eq!(state, "OPEN");
    let cost = refunded
        .iter()
        .map(|l| l.cost.expect("a refunded lock's cost"))
        .sum::<Msat>();
    let after = available_at(&owen, hub1) + available_at(&owen, hub2);
    assert_eq!(after, before - cost - exact_fees(&owen));
    Ok(())
}
