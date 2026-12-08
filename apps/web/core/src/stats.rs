//! What the wallet has done and held, as the Android core tells it
//! (`licash_mobile::stats` and `samples`), over what the web wallet has: its
//! history, no contracts, and the times of the blocks of its coins that the
//! scan learned from its Esplora source. Without them (no chain source, or
//! not yet looked) a coin found has no time: its event has none, and a coin
//! is not placed in the balance over time.

use std::collections::HashMap;

use licash_mobile::{
    samples::{self, BalanceSample},
    stats::{self as shared, BalancePoint, Stats, StatsParts},
};
use licash_wallet::{Transport, Wallet};

use crate::{history::history, views::*};

/// Everything that happened, newest first as the history is.
pub fn stats<T: Transport>(
    wallet: &Wallet<T>,
    times: &HashMap<u32, i64>,
) -> Result<Stats, Failure> {
    let parts = StatsParts {
        history: history(wallet, times)?,
        contracts: HashMap::new(),
        fundings: Vec::new(),
        time_of: &|height| times.get(&height).copied(),
    };
    Ok(shared::stats(wallet, parts)?)
}

/// What the wallet held at each of `instants` (seconds since 1970).
pub fn balance_over<T: Transport>(
    wallet: &Wallet<T>,
    times: &HashMap<u32, i64>,
    instants: Vec<i64>,
) -> Result<Vec<BalancePoint>, Failure> {
    // The web wallet keeps no contracts: nothing is held in them.
    Ok(shared::balance_over(wallet, instants, &[], &|height| {
        times.get(&height).copied()
    })?)
}

/// Write `balance` down as the wallet's at `at` (seconds since 1970), if it
/// changed or it is a day since the last: advisory, nothing depends on it.
pub fn record<T: Transport>(wallet: &Wallet<T>, balance: &Balance, at: i64) -> Result<(), Failure> {
    samples::record(wallet.path(), balance, at)
        .map(|_| ())
        .map_err(|e| Failure::failed(format!("{e:#}")))
}

/// What was written down, oldest first: none if nothing ever was.
pub fn samples<T: Transport>(wallet: &Wallet<T>) -> Result<Option<Vec<BalanceSample>>, Failure> {
    samples::read(wallet.path()).map_err(|e| Failure::failed(format!("{e:#}")))
}

#[cfg(test)]
mod tests {
    use bitcoin::ScriptBuf;
    use licash::spend::ChainProfile;

    use super::*;
    use crate::{
        esplora::tests::{esplora, paying, Chain, Fake},
        onchain::{bitcoin_code, scan, SCAN_BATCH},
    };

    fn balance(notes_msat: u64) -> Balance {
        Balance {
            notes_msat,
            ..Balance::default()
        }
    }

    #[test]
    fn balance_samples_are_written_and_read_in_the_wallets_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap();
        // An existing wallet has none, and reading makes none.
        assert_eq!(samples(&wallet).unwrap(), None);
        assert_eq!(samples(&wallet).unwrap(), None);
        record(&wallet, &balance(5_000), 1_000).unwrap();
        // Unchanged, within a day: nothing. Changed within a minute: replaced.
        record(&wallet, &balance(5_000), 1_030).unwrap();
        record(&wallet, &balance(6_000), 1_040).unwrap();
        // Changed later: added.
        record(&wallet, &balance(9_000), 2_000).unwrap();
        let read = samples(&wallet).unwrap().unwrap();
        let held: Vec<_> = read.iter().map(|s| (s.at, s.balance.notes_msat)).collect();
        assert_eq!(held, [(1_000, 6_000), (2_000, 9_000)]);
        // As the host serializes them to the page.
        assert_eq!(
            serde_json::to_value(read[0]).unwrap()["balance"]["notes_msat"],
            6_000
        );
    }

    #[tokio::test]
    async fn a_coin_is_an_event_and_is_placed_once_its_blocks_time_is_known() {
        let fake = Fake::new(Chain::new(10));
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            fake.clone(),
        )
        .unwrap();
        let chain = esplora(&fake);
        wallet.watch_silent(None, 5).unwrap();
        bitcoin_code(&wallet, None).unwrap();
        let script = wallet.fallback_address().unwrap().script_pubkey();
        let n = fake.chain.lock().unwrap().blocks.len() as u32;
        fake.chain
            .lock()
            .unwrap()
            .mine(vec![paying(&script, 40_000, n)]);
        for _ in 0..3 {
            let n = fake.chain.lock().unwrap().blocks.len() as u32;
            let tx = paying(&ScriptBuf::new(), 0, n);
            fake.chain.lock().unwrap().mine(vec![tx]);
        }
        while scan(&wallet, &chain, Some(5), SCAN_BATCH)
            .await
            .unwrap()
            .next
            <= 13
        {}
        let coin = wallet.silent_coins().unwrap().remove(0);

        // Its block's time not learned: an event with no time, no point of it.
        let none = HashMap::new();
        let events = stats(&wallet, &none).unwrap().events;
        assert_eq!(events.len(), 1);
        assert_eq!((events[0].amount_msat, events[0].at), (40_000_000, None));
        let at = vec![1_700_000_100];
        assert_eq!(
            balance_over(&wallet, &none, at.clone()).unwrap()[0].bitcoin_msat,
            0
        );

        let times = HashMap::from([(coin.height, 1_700_000_000)]);
        let events = stats(&wallet, &times).unwrap().events;
        assert_eq!(events[0].at, Some(1_700_000_000));
        let points = balance_over(&wallet, &times, at).unwrap();
        assert_eq!(points[0].bitcoin_msat, 40_000_000);
        assert_eq!(serde_json::to_value(&points[0]).unwrap()["licash_msat"], 0);
    }
}
