//! Sending one coin paid on Bitcoin, whole, to an address there, as the
//! Android core does (`licash_mobile::sending`: the rules, the quotes and
//! the spend): the way out with no hub nor swap provider, over the
//! [`Esplora`] the wallet reads Bitcoin through, which estimates the fee and
//! takes the broadcast.
//!
//! A broadcast that fails is no failure of the send: the spend stays
//! recorded with its coin reserved, and the rounds broadcast it again
//! ([`crate::onchain::caught_up`]) until it is in a block. The answer then
//! says `sent: false`.

use bitcoin::OutPoint;
use licash_mobile::sending::{self as shared, CoinSendQuote, CoinSent, SendableCoin};
use licash_wallet::Wallet;

use crate::{
    esplora::{Esplora, Wire},
    onchain::opening_coins,
    views::*,
};

/// The coins free to send whole, the largest first: but those a contract
/// being opened will deposit (at `now`, in seconds); the one held back for a
/// forced close's fees at the chain's height `tip` (0 if not known) is
/// flagged. A build without vaults has none.
pub fn sendable<W: Wire>(
    wallet: &Wallet<W>,
    now: i64,
    tip: u32,
) -> Result<Vec<SendableCoin>, Failure> {
    Ok(shared::sendable(
        wallet,
        &opening(wallet, now)?,
        fee_coin(wallet, tip)?,
    )?)
}

#[cfg(feature = "vaults")]
fn fee_coin<W: Wire>(wallet: &Wallet<W>, tip: u32) -> Result<Option<OutPoint>, Failure> {
    let held = licash_mobile::contracts::fee_coin_of(wallet, tip)?;
    Ok(held.map(|(coin, _)| coin))
}

#[cfg(not(feature = "vaults"))]
fn fee_coin<W: Wire>(_: &Wallet<W>, _: u32) -> Result<Option<OutPoint>, Failure> {
    Ok(None)
}

/// What sending `coin` whole to `to` pays and costs, at what `chain`
/// estimates confirms within [`shared::FEE_BLOCKS`].
pub async fn quote<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
    now: i64,
    coin: &str,
    to: &str,
) -> Result<CoinSendQuote, Failure> {
    let opening = opening(wallet, now)?;
    let estimate = chain
        .estimate(shared::FEE_BLOCKS)
        .await
        .map_err(|e| Failure::unavailable(format!("The fee rate could not be read: {e}")))?;
    let rate = shared::quoted_rate(estimate)?;
    Ok(shared::quote(wallet, &opening, coin, to, rate)?)
}

/// Send `coin` whole to `to` at `fee_rate` sat/vB, as the quote said, and
/// broadcast it through `chain`.
pub async fn send<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
    now: i64,
    coin: &str,
    to: &str,
    fee_rate: f64,
) -> Result<CoinSent, Failure> {
    let opening = opening(wallet, now)?;
    let tx = shared::spend(wallet, &opening, coin, to, fee_rate)?;
    let broadcast = chain.broadcast(&tx).await;
    Ok(shared::sent(&tx, broadcast))
}

fn opening<W: Wire>(wallet: &Wallet<W>, now: i64) -> Result<Vec<OutPoint>, Failure> {
    opening_coins(wallet, now)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use bitcoin::{hashes::Hash, ScriptBuf};
    use licash::spend::ChainProfile;

    use super::*;
    use crate::{
        esplora::tests::{esplora, paying, Chain, Fake},
        history::details,
        onchain::{caught_up, count_coins, scan},
    };

    const SEED: [u8; 32] = [7; 32];
    const NOW: i64 = 1_000;

    fn wallet(fake: &Fake, dir: &tempfile::TempDir) -> Wallet<Fake> {
        let path = dir.path().join("wallet.sqlite");
        let profile = ChainProfile::Core30DefaultRegtest;
        Wallet::create(&path, &SEED, profile, fake.clone()).unwrap()
    }

    /// Pay `value` to the wallet's fallback address in a block and find it.
    async fn paid(wallet: &Wallet<Fake>, fake: &Fake, value: u64) -> OutPoint {
        let script = wallet.fallback_address().unwrap().script_pubkey();
        let n = fake.chain.lock().unwrap().blocks.len() as u32;
        let tx = paying(&script, value, n);
        let coin = OutPoint::new(tx.compute_txid(), 0);
        fake.chain.lock().unwrap().mine(vec![tx]);
        let chain = esplora(fake);
        if wallet.silent_next().unwrap().is_none() {
            wallet.watch_silent(None, 1).unwrap();
        }
        while scan(wallet, &chain, None, 36).await.unwrap().next <= n {}
        coin
    }

    fn invalid(failure: Failure) -> String {
        match failure {
            Failure::Invalid { reason } => reason,
            other => panic!("not refused as invalid: {other:?}"),
        }
    }

    /// A coin sent whole pays all but the fee, to the address, alone, at
    /// the rate shown; and it is no longer there to send.
    #[tokio::test]
    async fn a_coin_is_sent_whole_alone_and_reserved_at_the_rate_quoted() {
        let fake = Fake::new(Chain::new(3));
        *fake.estimates.lock().unwrap() = Some(r#"{"1": 20.0, "6": 4.0, "144": 1.0}"#.into());
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        let small = paid(&wallet, &fake, 400).await;
        let coin = paid(&wallet, &fake, 50_000).await;
        let listed: Vec<u64> = sendable(&wallet, NOW, 0)
            .unwrap()
            .into_iter()
            .map(|c| c.value)
            .collect();
        assert_eq!(listed, [50_000, 400]);

        let to = ScriptBuf::new_p2wpkh(&bitcoin::WPubkeyHash::from_byte_array([5; 20]));
        let address = bitcoin::Address::from_script(&to, bitcoin::Network::Regtest).unwrap();
        let address = address.to_string();
        let quoted = quote(&wallet, &chain, NOW, &coin.to_string(), &address)
            .await
            .unwrap();
        assert_eq!(quoted.to, address);
        assert_eq!(quoted.fee_rate, 4.0);
        assert_eq!(quoted.pays + quoted.fee, 50_000);
        let too_small = quote(&wallet, &chain, NOW, &small.to_string(), &address).await;
        assert_eq!(
            invalid(too_small.unwrap_err()),
            "This coin is too small to send after the fee."
        );
        let elsewhere = "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4";
        let wrong = quote(&wallet, &chain, NOW, &coin.to_string(), elsewhere).await;
        assert_eq!(
            invalid(wrong.unwrap_err()),
            "That address is of another network."
        );

        let sent = send(&wallet, &chain, NOW, &coin.to_string(), &address, 4.0)
            .await
            .unwrap();
        assert!(sent.sent);
        let txs = wallet.silent_spends().unwrap();
        assert_eq!(txs.len(), 1);
        assert_eq!(txs[0].compute_txid().to_string(), sent.txid);
        assert_eq!(txs[0].input.len(), 1);
        assert_eq!(txs[0].output.len(), 1);
        assert_eq!(txs[0].output[0].value.to_sat(), quoted.pays);
        assert_eq!(txs[0].output[0].script_pubkey, to);
        assert_eq!(fake.posted.lock().unwrap().len(), 1);
        let left: Vec<u64> = sendable(&wallet, NOW, 0)
            .unwrap()
            .into_iter()
            .map(|c| c.value)
            .collect();
        assert_eq!(left, [400]);
        let again = send(&wallet, &chain, NOW, &coin.to_string(), &address, 4.0).await;
        assert!(invalid(again.unwrap_err()).contains("already being spent"));
    }

    /// A broadcast that fails keeps the spend and its coin; the rounds send
    /// it again, the same transaction.
    #[tokio::test]
    async fn a_spend_not_broadcast_stays_reserved_and_the_rounds_broadcast_it_again() {
        let fake = Fake::new(Chain::new(3));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        let coin = paid(&wallet, &fake, 50_000).await.to_string();
        let to = wallet.fallback_address().unwrap().to_string();
        // No estimates served: the least relayed.
        let quoted = quote(&wallet, &chain, NOW, &coin, &to).await;
        assert!(quoted.unwrap_err().to_string().contains("fee rate"));
        *fake.estimates.lock().unwrap() = Some("{}".into());
        let quoted = quote(&wallet, &chain, NOW, &coin, &to).await.unwrap();
        assert_eq!(quoted.fee_rate, 1.0);

        fake.offline
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let sent = send(&wallet, &chain, NOW, &coin, &to, 1.0).await.unwrap();
        assert!(!sent.sent);
        assert!(fake.posted.lock().unwrap().is_empty());
        assert!(sendable(&wallet, NOW, 0).unwrap().is_empty());
        let again = send(&wallet, &chain, NOW, &coin, &to, 1.0).await;
        assert!(invalid(again.unwrap_err()).contains("already being spent"));

        fake.offline
            .store(false, std::sync::atomic::Ordering::SeqCst);
        caught_up(&wallet, &chain, 5, &mut Default::default()).await;
        let posted = fake.posted.lock().unwrap().clone();
        let tx = &wallet.silent_spends().unwrap()[0];
        assert_eq!(posted, [bitcoin::consensus::encode::serialize_hex(tx)]);
        assert_eq!(tx.compute_txid().to_string(), sent.txid);
    }

    /// A coin sent is a line of the history, pending until its spend is in a
    /// block and then done, beside the line of the coin it spent, which does
    /// not vanish; and it is no move to notes in the balance.
    #[tokio::test]
    async fn a_coin_sent_is_a_line_of_the_history_pending_then_done_and_no_move_to_notes() {
        let fake = Fake::new(Chain::new(3));
        *fake.estimates.lock().unwrap() = Some("{}".into());
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        let coin = paid(&wallet, &fake, 50_000).await;
        let to = ScriptBuf::new_p2wpkh(&bitcoin::WPubkeyHash::from_byte_array([5; 20]));
        let to = bitcoin::Address::from_script(&to, bitcoin::Network::Regtest).unwrap();
        let to = to.to_string();
        let sent = send(&wallet, &chain, NOW, &coin.to_string(), &to, 1.0)
            .await
            .unwrap();
        let held = |wallet: &Wallet<Fake>| {
            let mut balance = Balance::default();
            count_coins(wallet, &mut balance).unwrap();
            (balance.onchain, balance.moving)
        };
        let lines = |wallet: &Wallet<Fake>| {
            let known = HashMap::from([(5, 1_700_000_000)]);
            crate::history::history(wallet, &known).unwrap()
        };
        assert_eq!(held(&wallet), (0, 0));
        let found = lines(&wallet);
        assert_eq!(found.len(), 2, "{found:?}");
        let coin_line = found.iter().find(|a| a.kind == Kind::Onchain).unwrap();
        assert_eq!(
            (coin_line.state, &coin_line.id),
            (State::Done, &coin.to_string())
        );
        let line = found.iter().find(|a| a.kind == Kind::SentOnchain).unwrap();
        assert_eq!((line.state, &line.id), (State::Pending, &sent.txid));
        let pays = wallet.silent_spends().unwrap()[0].output[0].value.to_sat();
        assert_eq!(line.amount_msat, pays * 1_000);
        assert_eq!(line.fee_msat, (50_000 - pays) * 1_000);
        assert_eq!(line.detail, to);
        let shown = details(&wallet, Kind::SentOnchain, sent.txid.clone(), 9).unwrap();
        assert!(matches!(&shown, Details::SentOnchain { tx, .. } if tx.height.is_none()));

        // In a block: done, the coin's line kept.
        let tx = wallet.silent_spends().unwrap().remove(0);
        fake.chain.lock().unwrap().mine(vec![tx]);
        let chain = esplora(&fake);
        while scan(&wallet, &chain, None, 36).await.unwrap().next <= 4 {}
        assert!(wallet.silent_spends().unwrap().is_empty());
        assert_eq!(held(&wallet), (0, 0));
        let found = lines(&wallet);
        assert_eq!(found.len(), 2, "{found:?}");
        let line = found.iter().find(|a| a.kind == Kind::SentOnchain).unwrap();
        assert_eq!(
            (line.state, line.fee_msat),
            (State::Done, (50_000 - pays) * 1_000)
        );
        assert!(line.at.is_some());
        assert!(found
            .iter()
            .any(|a| a.kind == Kind::Onchain && a.id == coin.to_string()));
        let shown = details(&wallet, Kind::SentOnchain, sent.txid, 9).unwrap();
        assert!(matches!(&shown, Details::SentOnchain { tx, .. } if tx.height == Some(4)));
    }

    /// A coin named for a move to notes is refused before any hub is asked,
    /// in the sentences of a send; no deposit harness here, so one free to
    /// move goes on to ask the hubs, of which this wallet trusts none.
    #[tokio::test]
    async fn a_coin_named_for_a_move_is_refused_unless_free_in_the_sentences_of_a_send() {
        use crate::onchain::{move_fee, move_to_licash};
        let fake = Fake::new(Chain::new(3));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let held = paid(&wallet, &fake, 50_000).await;
        let chain = esplora(&fake);
        let move_coin = |coin: String| {
            let (wallet, chain) = (&wallet, &chain);
            async move { move_to_licash(wallet, chain, &[], NOW, Some(&coin), None).await }
        };
        let refused = |failure| invalid(failure);
        let unread = move_coin("x".into()).await.unwrap_err();
        assert_eq!(refused(unread), "That is not a coin of this wallet.");
        let unknown = OutPoint::new(bitcoin::Txid::from_byte_array([9; 32]), 0);
        let unheld = move_coin(unknown.to_string()).await.unwrap_err();
        assert_eq!(refused(unheld), "That coin is not in this wallet.");
        // A coin of the wallet's goes on to the hubs: none trusted here.
        let free = move_coin(held.to_string()).await.unwrap_err();
        assert!(refused(free).contains("no hub trusted takes"));
        // At a hub named that is none of its hubs: refused in its own words.
        let at = |hub: &'static str| {
            let (wallet, chain, coin) = (&wallet, &chain, held.to_string());
            async move { move_to_licash(wallet, chain, &[], NOW, Some(&coin), Some(hub)).await }
        };
        let elsewhere = at("https://other.test").await.unwrap_err();
        assert!(refused(elsewhere).contains("that hub takes no coins"));
        // What it would cost is asked of the same coins, refused as it is.
        let fee = |coin: String| {
            let wallet = &wallet;
            async move { move_fee(wallet, &[], NOW, &coin, None).await }
        };
        let unread = fee("x".into()).await.unwrap_err();
        assert_eq!(refused(unread), "That is not a coin of this wallet.");
        let free = fee(held.to_string()).await.unwrap_err();
        assert!(refused(free).contains("no hub trusted takes"));
    }

    /// Nor is one a contract being opened will deposit.
    #[cfg(feature = "vaults")]
    #[tokio::test]
    async fn a_coin_a_contract_being_opened_will_deposit_is_not_to_be_named_for_a_move() {
        use crate::onchain::move_to_licash;
        use licash_contracts::holder;
        let fake = Fake::new(Chain::new(3));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let coin = paid(&wallet, &fake, 50_000).await;
        holder::seed_contract(wallet.path(), "https://hub.test", &Default::default()).unwrap();
        let began = holder::list(wallet.path()).unwrap()[0].created_at;
        let file = rusqlite::Connection::open(wallet.path()).unwrap();
        let set = "UPDATE contracts SET deposit = ?1, fate = NULL";
        file.execute(set, [bitcoin::consensus::serialize(&coin)])
            .unwrap();
        let chain = esplora(&fake);
        let named = coin.to_string();
        let asked = move_to_licash(&wallet, &chain, &[], began + 10, Some(&named), None).await;
        assert_eq!(
            invalid(asked.unwrap_err()),
            "That coin is set aside for a contract being opened."
        );
    }

    /// A coin a contract being opened will deposit is not offered, nor sent.
    #[cfg(feature = "vaults")]
    #[tokio::test]
    async fn the_coin_a_contract_being_opened_will_deposit_is_not_sendable() {
        use licash_contracts::holder;
        let fake = Fake::new(Chain::new(3));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let coin = paid(&wallet, &fake, 50_000).await;
        holder::seed_contract(wallet.path(), "https://hub.test", &Default::default()).unwrap();
        let opening = holder::list(wallet.path()).unwrap();
        let (began, deposit) = (opening[0].created_at, opening[0].deposit);
        let file = rusqlite::Connection::open(wallet.path()).unwrap();
        let set = "UPDATE contracts SET deposit = ?1, fate = NULL";
        file.execute(set, [bitcoin::consensus::serialize(&coin)])
            .unwrap();
        assert_ne!(deposit, coin);
        assert!(sendable(&wallet, began + 10, 0).unwrap().is_empty());
        // Later than an opening may take, it keeps none.
        let late = began + holder::OPENS_WITHIN;
        assert_eq!(sendable(&wallet, late, 0).unwrap().len(), 1);
    }

    /// The coin held back for a forced close's fees while a contract runs is
    /// flagged, and sendable all the same.
    #[cfg(feature = "vaults")]
    #[tokio::test]
    async fn the_coin_held_back_for_a_forced_closes_fees_is_flagged_and_still_sendable() {
        use licash_contracts::holder;
        let fake = Fake::new(Chain::new(3));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        paid(&wallet, &fake, 150_000).await;
        paid(&wallet, &fake, 120_000).await;
        paid(&wallet, &fake, 5_000).await;
        let flags = |wallet: &Wallet<Fake>| -> Vec<(u64, bool)> {
            let coins = sendable(wallet, NOW, 6).unwrap();
            coins.into_iter().map(|c| (c.value, c.fee_coin)).collect()
        };
        assert_eq!(
            flags(&wallet),
            [(150_000, false), (120_000, false), (5_000, false)]
        );
        holder::seed_contract(wallet.path(), "https://hub.test", &Default::default()).unwrap();
        assert_eq!(
            flags(&wallet),
            [(150_000, false), (120_000, true), (5_000, false)]
        );
    }

    /// Sends that cannot be read are none: the balance and the history are
    /// read all the same, and a coin is still sent.
    #[tokio::test]
    async fn sends_that_cannot_be_read_are_none_and_the_wallet_goes_on() {
        let fake = Fake::new(Chain::new(3));
        *fake.estimates.lock().unwrap() = Some("{}".into());
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        let first = paid(&wallet, &fake, 50_000).await;
        let second = paid(&wallet, &fake, 40_000).await;
        let to = ScriptBuf::new_p2wpkh(&bitcoin::WPubkeyHash::from_byte_array([5; 20]));
        let to = bitcoin::Address::from_script(&to, bitcoin::Network::Regtest).unwrap();
        let to = to.to_string();
        send(&wallet, &chain, NOW, &first.to_string(), &to, 1.0)
            .await
            .unwrap();
        let db = rusqlite::Connection::open(wallet.path()).unwrap();
        db.execute(
            "UPDATE schema_versions SET version = 99 WHERE component = 'sends'",
            [],
        )
        .unwrap();
        let mut balance = Balance::default();
        count_coins(&wallet, &mut balance).unwrap();
        assert!(crate::history::history(&wallet, &HashMap::new()).is_ok());
        // Still sent, its record refused.
        let sent = send(&wallet, &chain, NOW, &second.to_string(), &to, 1.0)
            .await
            .unwrap();
        assert!(sent.sent);
        db.execute(
            "UPDATE schema_versions SET version = 1 WHERE component = 'sends'",
            [],
        )
        .unwrap();
        db.execute("DROP TABLE coin_sends", []).unwrap();
        count_coins(&wallet, &mut balance).unwrap();
        assert!(crate::history::history(&wallet, &HashMap::new()).is_ok());
    }
}
