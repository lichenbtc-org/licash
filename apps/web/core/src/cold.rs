//! Cold storage, as the Android core does it (`licash_mobile::cold`:
//! what it is shown as, how its coins are looked for, when a withdrawal is
//! within its fee limit, over `licash_wallet`'s own tables): notes withdrawn
//! now and then to an external wallet by its extended public key, never to
//! an address twice. Its coins are looked for in the blocks of the chain
//! source's Esplora, a few at a time each round, and a withdrawal is paid out
//! through the swap providers as any payout is.

use licash_mobile::cold::{look, shown, within_limit, ColdStorage};
use licash_wallet::{Blocks, ColdRules, ColdScript, ColdWithdrawal, Transport, Wallet};

use crate::{
    esplora::{Esplora, Wire},
    payouts,
    views::*,
};

/// Blocks looked in for cold storage's coins at a time, and at most how many
/// times in one round: the Esplora serves a block at a time.
const BATCH: u32 = 36;
const LOOKS: usize = 4;

/// Cold storage as configured and last looked for, if any.
pub fn show<T: Transport>(wallet: &Wallet<T>) -> Result<Option<ColdStorage>, Failure> {
    Ok(wallet.cold()?.map(shown))
}

/// Withdraw to the wallet of `key` once the notes exceed `threshold`, all
/// but `keep` to its next unused address, through a provider charging at
/// most `max_fee_percent` of it; its coins looked for from block `birthday`.
pub fn set<T: Transport>(
    wallet: &Wallet<T>,
    key: &str,
    script: Option<String>,
    rules: ColdRules,
    birthday: u32,
) -> Result<ColdStorage, Failure> {
    let script = script
        .map(|s| s.parse::<ColdScript>())
        .transpose()
        .map_err(Failure::invalid)?;
    Ok(shown(wallet.set_cold(key, script, rules, birthday)?))
}

/// Stop withdrawing to cold storage: what it holds stays there.
pub fn clear<T: Transport>(wallet: &Wallet<T>) -> Result<(), Failure> {
    Ok(wallet.clear_cold()?)
}

/// Pay `due` out if a provider quotes it within its fee limit: the payout's id.
async fn withdraw<W: Wire>(
    wallet: &Wallet<W>,
    providers: &[String],
    due: &ColdWithdrawal,
) -> Result<String, Failure> {
    let quote = payouts::quote(
        wallet,
        providers,
        &due.to,
        Some(due.amount),
        Some(due.from.clone()),
    )
    .await?;
    within_limit(due, quote.fee_msat)?;
    Ok(payouts::pay_out(wallet, &quote).await?.id)
}

/// Look for what cold storage holds through `chain`, a few blocks, then
/// withdraw if due: where it stands. None if not configured. A withdrawal
/// not made now is tried again next time.
pub async fn run<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
    providers: &[String],
) -> Result<Option<ColdStorage>, Failure> {
    if wallet.cold()?.is_none() {
        return Ok(None);
    }
    let tip = Blocks::height(chain).await.map_err(Failure::unavailable)?;
    if look(wallet, chain, tip, (BATCH, LOOKS)).await?.is_none() {
        return Ok(None);
    }
    if let Some(due) = wallet.cold_due()? {
        // Quoted beyond its limit, or no provider now: asked again next round.
        let _ = withdraw(wallet, providers, &due).await;
    }
    show(wallet)
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};

    #[test]
    fn a_wallet_has_no_cold_storage_until_one_is_set_and_a_bad_key_sets_none() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap();
        // An existing wallet: none, and nothing to look for or withdraw.
        assert_eq!(show(&wallet).unwrap(), None);
        assert!(wallet.cold_due().unwrap().is_none());
        let rules = || ColdRules {
            threshold: 100_000,
            keep: 10_000,
            max_fee_percent: 2.0,
        };
        let bad = set(&wallet, "not a key", None, rules(), 5)
            .unwrap_err()
            .json();
        assert_eq!(bad["kind"], "invalid");
        let script = set(&wallet, "tpub", Some("p2pkh".into()), rules(), 5)
            .unwrap_err()
            .json();
        assert_eq!(script["kind"], "invalid");
        assert_eq!(show(&wallet).unwrap(), None);
        // A key of the test networks, the kind of address named: kept, looked for from its block.
        let key = "tpubD6NzVbkrYhZ4XgiXtGrdW5XDAPFCL9h7we1vwNCpn8tGbBcgfVYjXyhWo4E1xkh56hjod1RhGjxbaTLV3X4FyWuejifB9jusQ46QzG87VKp";
        let set = set(&wallet, key, Some("wpkh".into()), rules(), 5).unwrap();
        assert_eq!(
            (set.threshold, set.keep, set.birthday),
            (100_000, 10_000, 5)
        );
        assert!(set.next.starts_with("bcrt1q"), "{}", set.next);
        assert_eq!(show(&wallet).unwrap(), Some(set.clone()));
        // A copy as the page reads it.
        assert_eq!(serde_json::to_value(&set).unwrap()["script"], "wpkh");
        clear(&wallet).unwrap();
        assert_eq!(show(&wallet).unwrap(), None);
    }
}
