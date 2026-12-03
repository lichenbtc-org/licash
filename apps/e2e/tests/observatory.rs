//! The observatory watches the stack's hubs and providers, then moves a
//! balance of its own between them, in Licash, through a provider, on
//! Bitcoin and over Lightning and back, each move recorded with what it
//! cost, on the stack of `apps/e2e/run.sh`, which runs these. Over
//! Lightning it moves only through providers paying a provider's receipts
//! in notes: the stack's first provider pays none so, trusting no hub.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use licash::Msat;
use licash_e2e::{until, Eco, SWAPS2, SWAPS2_LN, SWAPS3};
use licash_nostr::Route;
use licash_observatory::{
    budget::Kind,
    mover::{Mover, Moving, Skipped},
    observer::{self, Watching},
    probe::Dialer,
    store::{Action, Outcome, Store},
};

/// What each move moves.
const AMOUNT: u64 = 2_000;

/// What the observatory's wallet is funded with.
const FUNDS: u64 = 40_000;

/// The provider able to pay out `amount` on Bitcoin, funded there once.
async fn funded(eco: &Eco, amount: u64) -> anyhow::Result<()> {
    let max = || async {
        let info = eco.swaps_info().await?;
        anyhow::Ok(info.chain.map_or(0, |c| c.max))
    };
    if max().await? >= amount {
        return Ok(());
    }
    let address = eco.exec("swaps", &["licash-swaps", "address"]).await?;
    eco.send_to(String::from_utf8(address)?.trim(), 3 * amount)
        .await?;
    eco.mine(1).await?;
    until("the provider's coins found", 120, || async {
        Ok((max().await? >= amount).then_some(()))
    })
    .await
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn the_observatory_moves_its_balance_between_hubs_and_records_each_move() -> anyhow::Result<()>
{
    let eco = Eco::up().await?;
    let (hub1, hub2) = (eco.hub(1).to_owned(), eco.hub(2).to_owned());
    eco.stock(10 * AMOUNT).await?;
    funded(&eco, 100_000).await?;

    let dir = tempfile::tempdir()?;
    let store = Arc::new(Store::open(&dir.path().join("observatory.sqlite"))?);
    // By their URLs on this host: those announced are the stack's own.
    let watching = Watching {
        network: "regtest".into(),
        relays: Vec::new(),
        route: Route::Direct,
        dialer: Dialer::direct_reaching(true),
        hubs: vec![hub1.clone(), hub2.clone()],
        providers: vec![eco.swaps().to_owned()],
        probe_every: Duration::from_secs(5),
        discover_every: Duration::from_secs(600),
        timeout: Duration::from_secs(20),
        max_probes: 5_000_000,
    };
    observer::discover(&store, &watching).await?;
    observer::round(store.clone(), watching).await;
    let probes = store.probes_since(0)?;
    assert_eq!(probes.len(), 3);
    assert!(probes.iter().all(|p| p.ok), "{probes:?}");

    let wallet = eco.wallet("observatory")?;
    wallet.add_hub(&hub1).await?;
    eco.pay_in(&wallet, &hub1, FUNDS).await?;
    let shown = Arc::new(Mutex::new(None));
    let moving = Moving {
        store: store.clone(),
        monthly: Msat::sats(100_000),
        amount: Msat::sats(AMOUNT),
        fresh: 600_000,
        shown: shown.clone(),
        chain: Some(eco.chain().parse()?),
        block_secs: 600,
    };
    let mut mover = Mover::new(wallet, moving)?;

    let lightning = mover.move_now(Kind::Lightning).await;
    assert!(
        matches!(lightning, Err(Skipped::NoRoute(_))),
        "{lightning:?}"
    );
    for kind in [Kind::Hub, Kind::Swap, Kind::Chain] {
        // Blocks mined meanwhile, for a move on Bitcoin.
        let mining = async {
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                eco.mine(1).await?;
            }
        };
        let quoted = tokio::select! {
            made = mover.move_now(kind) => made,
            failed = mining => return failed,
        }
        .map_err(|e| anyhow::anyhow!("{kind:?}: {e:?}"))?;
        let actions = store.actions_since(0)?;
        let made = actions.last().unwrap();
        assert_eq!(made.kind, kind.key());
        assert_eq!(made.outcome, Outcome::Done, "{kind:?}: {:?}", made.detail);
        assert_eq!(made.quoted, Some(quoted));
        let cost = made.cost.expect("a cost measured");
        eprintln!(
            "{kind:?}: quoted {quoted}, cost {cost}, {} ms",
            made.ended.unwrap() - made.started
        );
        assert!(cost < Msat::sats(AMOUNT), "{kind:?} cost {cost}");
        assert!(made.ended.unwrap() >= made.started);
        // A move on Bitcoin is timed by its swap, the provider's coin out,
        // not by the blocks waited for after it.
        if kind == Kind::Chain {
            let swapped = made.swapped.expect("its swap timed");
            let all = u64::try_from(made.ended.unwrap() - made.started)?;
            assert!(swapped < all, "swap {swapped} ms of {all} ms in all");
        } else {
            assert_eq!(made.swapped, None, "{kind:?} is timed by all of it");
        }
    }
    let actions = store.actions_since(0)?;
    let swap = actions.iter().find(|a| a.kind == Kind::Swap.key()).unwrap();
    assert_eq!(swap.via.as_deref(), Some(eco.swaps()));
    assert_ne!(swap.source, swap.target);

    let budget = shown.lock().unwrap().clone().unwrap();
    let spent: Msat = actions.iter().filter_map(|a| a.cost).sum();
    assert_eq!(budget.spent, spent);
    assert!(!spent.is_zero(), "fees are paid");
    // What was spent is what the wallet holds less, all of it, to the msat.
    assert_eq!(budget.balance, Some(Msat::sats(FUNDS) - spent));
    Ok(())
}

/// The observatory's store, watching `hubs` and `providers` by their URLs
/// on this host, each probed once.
async fn watched(
    dir: &tempfile::TempDir,
    hubs: &[&str],
    providers: &[&str],
) -> anyhow::Result<Arc<Store>> {
    let store = Arc::new(Store::open(&dir.path().join("observatory.sqlite"))?);
    let owned = |urls: &[&str]| urls.iter().map(|u| u.to_string()).collect();
    let watching = Watching {
        network: "regtest".into(),
        relays: Vec::new(),
        route: Route::Direct,
        dialer: Dialer::direct_reaching(true),
        hubs: owned(hubs),
        providers: owned(providers),
        probe_every: Duration::from_secs(5),
        discover_every: Duration::from_secs(600),
        timeout: Duration::from_secs(20),
        max_probes: 5_000_000,
    };
    observer::discover(&store, &watching).await?;
    observer::round(store.clone(), watching).await;
    let probes = store.probes_since(0)?;
    assert!(probes.iter().all(|p| p.ok), "{probes:?}");
    Ok(store)
}

/// A move over Lightning and back by an observatory watching `hubs` and
/// `providers`, its wallet `name` funded at `funded` alone: the move as
/// recorded, done, costing what the wallet holds less, within its amount.
async fn over_lightning(
    eco: &Eco,
    (hubs, providers): (&[&str], &[&str]),
    name: &str,
    funded: &str,
) -> anyhow::Result<Action> {
    let dir = tempfile::tempdir()?;
    let store = watched(&dir, hubs, providers).await?;
    let wallet = eco.wallet(name)?;
    wallet.add_hub(funded).await?;
    eco.pay_in(&wallet, funded, FUNDS).await?;
    let moving = Moving {
        store: store.clone(),
        monthly: Msat::sats(100_000),
        amount: Msat::sats(AMOUNT),
        fresh: 600_000,
        shown: Arc::new(Mutex::new(None)),
        chain: None,
        block_secs: 600,
    };
    let mut mover = Mover::new(wallet, moving)?;
    // Blocks mined meanwhile, as hubs follow the chain.
    let mining = async {
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            eco.mine(1).await?;
        }
    };
    let quoted = tokio::select! {
        made = mover.move_now(Kind::Lightning) => made,
        failed = mining => return failed,
    }
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let made = store.actions_since(0)?.pop().expect("a move recorded");
    assert_eq!(made.kind, Kind::Lightning.key());
    assert_eq!(made.outcome, Outcome::Done, "{:?}", made.detail);
    assert_eq!(made.quoted, Some(quoted));
    let cost = made.cost.expect("a cost measured");
    eprintln!(
        "Lightning: quoted {quoted}, cost {cost}, {} ms",
        made.ended.unwrap() - made.started
    );
    assert!(cost < Msat::sats(AMOUNT), "cost {cost}");
    assert_eq!(made.swapped, None, "timed by all of it");
    Ok(made)
}

#[tokio::test]
#[ignore = "needs the stack of apps/e2e/run.sh"]
async fn the_observatory_moves_over_lightning_and_back_in_notes() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    let (hub1, hub2) = (eco.hub(1).to_owned(), eco.hub(2).to_owned());
    let (swaps2, swaps3) = (eco.provider(SWAPS2), eco.provider(SWAPS3));
    // swaps2 makes receipts at hub2, which it trusts, and pays them there in
    // notes; swaps3 pays them through it from its notes at hub2, for locks
    // at hub1 or hub2.
    eco.stock_by(SWAPS2, &hub2, 20_000).await?;
    eco.stock_by(SWAPS3, &hub2, 20_000).await?;
    // Asking swaps2 anew as it starts, stocked now: every 5 minutes
    // otherwise.
    eco.restart(SWAPS3).await?;
    let node = eco.lncli(SWAPS2_LN, &["getinfo"]).await?;
    until("swaps3 paying swaps2's receipts in notes", 120, || async {
        let Ok(info) = eco.swaps_info_at(swaps3).await else {
            return Ok(None);
        };
        let notes = info.lightning.map(|l| l.notes).unwrap_or_default();
        Ok(notes
            .iter()
            .any(|n| n.node == node["identity_pubkey"])
            .then_some(()))
    })
    .await?;

    // Held at hub1 alone, where swaps2 takes no lock: through swaps3, its
    // peer, into hub2.
    let both: &[&str] = &[&hub1, &hub2];
    let made = over_lightning(&eco, (both, &[swaps2, swaps3]), "observatory-peer", &hub1).await?;
    assert_eq!(made.via.as_deref(), Some(swaps3));
    assert_eq!(made.source.as_deref(), Some(hub1.as_str()));
    assert_eq!(made.target.as_deref(), Some(hub2.as_str()));

    // Held at hub2, swaps2 alone watched: its own receipt for the wallet,
    // paid by the same wallet, in notes at that hub.
    let made = over_lightning(&eco, (&[&hub2], &[swaps2]), "observatory-own", &hub2).await?;
    assert_eq!(made.via.as_deref(), Some(swaps2));
    assert_eq!(made.source, made.target);
    Ok(())
}
