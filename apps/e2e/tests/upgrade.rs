//! State written by release beta-1 keeps working once the services and the
//! wallet are replaced by this checkout's builds. Run by `apps/e2e/upgrade.sh`
//! alone (they need its two stages of the stack, and `run.sh` skips them):
//!
//! - `upgrade_seed_with_beta_1`, on the stack running the beta-1 images,
//!   drives the beta-1 wallet CLI (in the beta-1 swaps image, which carries
//!   it, on the host's network) to write a wallet file: notes at both hubs,
//!   a swap, two contracts at hub1, an account at the bridge with a
//!   Lightning Address, and a Lightning payment under way.
//! - `upgrade_verify_on_current`, once every service runs the current
//!   images over the same volumes, opens that file with the current wallet
//!   library and uses all of it.

use std::{os::unix::fs::MetadataExt, path::PathBuf};

use anyhow::{ensure, Context};
use bitcoin::FeeRate;
use licash::Msat;
use licash_contracts::holder::{self, recovery, Fate, Node};
use licash_e2e::{until, Eco, Wallet, OUTSIDE};
use licash_transport::Http;
use licash_wallet::{LockState, SwapLimits, SwapState};
use serde_json::{json, Value};
use tokio::process::Command;

/// Sat paid in at hub1, over Lightning.
const NOTES: u64 = 100_000;

/// Sat swapped from hub1 to hub2.
const SWAPPED: u64 = 20_000;

/// Sat paid into the bridge account, in notes at hub2.
const TOPPED: u64 = 10_000;

/// Sat the Lightning payment under way pays.
const HELD: u64 = 6_000;

/// What each contract is opened on: a coin of the wallet's, spent whole.
const COIN: u64 = 120_000;

/// The most each contract costs to open.
const PRICE: u64 = 60_000;

/// The beta-1 wallet CLI, and the directory its wallet file is in.
struct Beta {
    dir: PathBuf,
    image: String,
    chain: String,
}

impl Beta {
    fn new(eco: &Eco) -> anyhow::Result<Self> {
        let dir = upgrade_dir()?;
        let image = std::env::var("LICASH_E2E_BETA_WALLET_IMAGE")
            .context("LICASH_E2E_BETA_WALLET_IMAGE: run apps/e2e/upgrade.sh")?;
        Ok(Self {
            dir,
            image,
            chain: eco.chain(),
        })
    }

    /// `licash-wallet args` of beta-1: what it prints.
    async fn run(&self, args: &[&str]) -> anyhow::Result<String> {
        let (output, stdout) = self.exec(args).await?;
        ensure!(
            output.status.success(),
            "beta-1 licash-wallet {}: {}{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim(),
            stdout.trim(),
        );
        Ok(stdout)
    }

    /// [`Beta::run`], whether it succeeds or not.
    async fn exec(&self, args: &[&str]) -> anyhow::Result<(std::process::Output, String)> {
        // The files are the host user's: as itself in the container, or as
        // root where Docker is rootless, which maps root to the host user.
        let info = Command::new("docker")
            .args(["info", "--format", "{{.SecurityOptions}}"])
            .output()
            .await?;
        let rootless = String::from_utf8_lossy(&info.stdout).contains("rootless");
        let owner = std::fs::metadata(&self.dir)?;
        let user = match rootless {
            true => "0:0".to_owned(),
            false => format!("{}:{}", owner.uid(), owner.gid()),
        };
        let output = Command::new("docker")
            .args(["run", "--rm", "--network", "host", "--user", &user])
            .arg("-v")
            .arg(format!("{}:/data", self.dir.display()))
            .args(["-e", &format!("LICASH_WALLET_CHAIN={}", self.chain)])
            .args(["--entrypoint", "licash-wallet", &self.image, "--json"])
            .args(args)
            .kill_on_drop(true)
            .output()
            .await?;
        let stdout = String::from_utf8(output.stdout.clone())?;
        Ok((output, stdout))
    }

    async fn json(&self, args: &[&str]) -> anyhow::Result<Value> {
        let out = self.run(args).await?;
        serde_json::from_str(&out).with_context(|| format!("{args:?} printed {out}"))
    }

    /// What the wallet holds at `hub`, spendable, in sat.
    async fn available(&self, hub: &str) -> anyhow::Result<f64> {
        let balance = self.json(&["balance"]).await?;
        let rows = balance.as_array().or(balance["balance"].as_array());
        let rows = rows.with_context(|| format!("balance rows in {balance}"))?;
        let row = rows.iter().find(|r| r["hub"] == hub);
        Ok(row.and_then(|r| r["available"].as_f64()).unwrap_or(0.0))
    }
}

/// The directory the seed's files are kept in, by `upgrade.sh`.
fn upgrade_dir() -> anyhow::Result<PathBuf> {
    let dir = std::env::var("LICASH_E2E_UPGRADE_DIR")
        .context("LICASH_E2E_UPGRADE_DIR: run apps/e2e/upgrade.sh")?;
    Ok(PathBuf::from(dir))
}

#[tokio::test]
#[ignore = "needs apps/e2e/upgrade.sh"]
async fn upgrade_seed_with_beta_1() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    let (hub1, hub2, swaps) = (eco.hub(1), eco.hub(2), eco.swaps());
    let bridge = eco.bridge();
    let beta = Beta::new(&eco)?;
    beta.run(&["init", "--network", "regtest"]).await?;
    beta.run(&["hub", "add", hub1]).await?;
    beta.run(&["hub", "add", hub2]).await?;

    // Notes at hub1, paid over Lightning through the provider.
    eco.stock_at(hub1, NOTES).await?;
    let sat = NOTES.to_string();
    let args = [
        "receive",
        &sat,
        "--lightning",
        "--hub",
        hub1,
        "--via",
        swaps,
    ];
    let invoice = beta.json(&args).await?;
    let request = invoice["request"].as_str().context("an invoice")?;
    let paying = eco.pay(OUTSIDE, request);
    until("the notes received", 180, || async {
        beta.run(&["resume"]).await?;
        Ok((beta.available(hub1).await? >= NOTES as f64).then_some(()))
    })
    .await?;
    ensure!(paying.await??, "the outside node's payment failed");

    // A swap to hub2.
    eco.stock_at(hub2, SWAPPED).await?;
    let sat = SWAPPED.to_string();
    beta.run(&[
        "swap",
        &sat,
        "--to",
        hub2,
        "--from",
        hub1,
        "--provider",
        swaps,
    ])
    .await?;
    until("the swap done", 120, || async {
        beta.run(&["resume"]).await?;
        Ok((beta.available(hub2).await? >= SWAPPED as f64).then_some(()))
    })
    .await?;

    // An account at the bridge, with an address, topped up in notes at hub2.
    eco.bridge_ready(bridge, hub2, 200).await?;
    beta.run(&["bridge", "add", bridge, "--allow-http"]).await?;
    beta.run(&["bridge", "address", "alice", "--bridge", bridge])
        .await?;
    let sat = TOPPED.to_string();
    beta.run(&["bridge", "top-up", &sat, "--bridge", bridge])
        .await?;
    let account = until("the account credited", 180, || async {
        let shown = beta.json(&["bridge", "show", "--bridge", bridge]).await?;
        Ok((shown["balance"] == TOPPED * 1000).then_some(shown))
    })
    .await?;
    let address = account["lightning_address"]
        .as_str()
        .context("an address")?;

    // Two contracts at hub1, each on a coin of the wallet's own on Bitcoin.
    let code = beta.json(&["receive", "--onchain"]).await?;
    let code = code["code"].as_str().context("a code")?;
    let fallback = (code
        .strip_prefix("bitcoin:")
        .and_then(|c| c.split('?').next()))
    .with_context(|| format!("a fallback address in {code}"))?;
    let from = (eco.height().await? + 1).to_string();
    for _ in 0..2 {
        eco.send_to(fallback, COIN).await?;
    }
    eco.mine(1).await?;
    beta.run(&["onchain", "scan", "--from", &from]).await?;
    let coins = beta.json(&["onchain", "coins"]).await?;
    let coins = coins.as_array().context("coins")?;
    ensure!(coins.len() == 2, "{coins:?}");
    let price = PRICE.to_string();
    for coin in coins {
        let coin = coin["outpoint"].as_str().context("an outpoint")?;
        let args = ["contract", "open", hub1, "--blocks", "1000", "--coin", coin];
        beta.run(&[&args[..], &["--max-price", &price]].concat())
            .await?;
    }
    // F buried, hub1 issues the part each holds.
    let contracts = until("the contracts live", 300, || async {
        eco.mine(1).await?;
        let list = beta
            .json(&["contract", "list", "--chain", &eco.chain()])
            .await?;
        let live = |c: &Value| c["fate"] == "live" && c["funded_received"] == true;
        let all = list.as_array().context("contracts")?;
        Ok((all.len() == 2 && all.iter().all(live)).then_some(list))
    })
    .await?;
    let ids: Vec<&str> = (contracts.as_array().unwrap().iter())
        .filter_map(|c| c["id"].as_str())
        .collect();

    // The swap's lock claimed by the provider: nothing else under way but
    // the payment below.
    until("the swap's lock paid", 120, || async {
        beta.run(&["resume"]).await?;
        let locks = beta.json(&["history", "--kind", "locks"]).await?;
        let locks = locks.as_array().context("locks")?;
        Ok(locks.iter().all(|l| l["state"] != "locked").then_some(()))
    })
    .await?;

    // A Lightning payment the outside node holds, under way.
    let (request, hash, preimage) = eco.hold_invoice(OUTSIDE, HELD).await?;
    let pay = [
        "pay",
        &request,
        "--via",
        swaps,
        "--wait",
        "1",
        "--max-fee",
        "1000",
    ];
    // Pending, so it exits with an error: its lock is what the wallet kept.
    let (_, out) = beta.exec(&pay).await?;
    ensure!(out.contains("\"locked\""), "no lock of the payment: {out}");
    until("the outside node holds the payment", 60, || async {
        let (state, _) = eco.invoice_state(OUTSIDE, &hash).await?;
        Ok((state == "ACCEPTED").then_some(()))
    })
    .await?;
    let locks = beta.json(&["history", "--kind", "locks"]).await?;
    let held = (locks.as_array().context("locks")?.iter())
        .find(|l| l["state"] == "locked")
        .context("the lock of the payment under way")?;

    let state = json!({
        "hubs": [hub1, hub2],
        "bridge": bridge,
        "address": address,
        "contracts": ids,
        "balance": beta.json(&["balance"]).await?,
        "bridge_balance_msat": account["balance"].as_u64().context("a balance")?,
        "held": { "lock": held["id"], "hash": hash, "preimage": preimage },
    });
    std::fs::write(
        upgrade_dir()?.join("state.json"),
        serde_json::to_vec_pretty(&state)?,
    )?;
    Ok(())
}

/// The wallet's balance by hub as `balance --json` printed it, in msat:
/// available and pending.
fn rows(balance: &Value) -> anyhow::Result<Vec<(String, u64, u64)>> {
    let msat = |v: &Value| v.as_f64().map(|sat| (sat * 1000.0).round() as u64);
    let rows = balance.as_array().context("balance rows")?;
    let mut rows: Vec<_> = (rows.iter())
        .map(|r| {
            let hub = r["hub"].as_str()?.to_owned();
            Some((hub, msat(&r["available"])?, msat(&r["pending"])?))
        })
        .collect::<Option<_>>()
        .context("balance rows")?;
    rows.sort();
    Ok(rows)
}

/// What `wallet` holds at `hub`, spendable.
fn available(wallet: &Wallet, hub: &str) -> anyhow::Result<Msat> {
    let balance = wallet.balance()?;
    Ok((balance.iter().find(|b| b.hub == hub)).map_or(Msat::ZERO, |b| b.available))
}

fn hex_32(text: &str) -> anyhow::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(text, &mut bytes)?;
    Ok(bytes)
}

#[tokio::test]
#[ignore = "needs apps/e2e/upgrade.sh"]
async fn upgrade_verify_on_current() -> anyhow::Result<()> {
    let eco = Eco::up().await?;
    let (hub1, hub2) = (eco.hub(1), eco.hub(2));
    let dir = upgrade_dir()?;
    let state: Value = serde_json::from_slice(&std::fs::read(dir.join("state.json"))?)?;
    let path = dir.join("wallet.sqlite");

    // The file beta-1 wrote, opened by the current library: its hubs and
    // balances as beta-1 reported them, before anything is resumed.
    let wallet = Wallet::open(&path, Http::new(None)?)?;
    let hubs: Vec<String> = wallet.hubs()?.into_iter().map(|(h, _)| h).collect();
    assert!(hubs.contains(&hub1.to_owned()) && hubs.contains(&hub2.to_owned()));
    let seen: Vec<_> = {
        let mut seen: Vec<_> = (wallet.balance()?.iter())
            .map(|b| (b.hub.clone(), b.available.msat(), b.pending.msat()))
            .collect();
        seen.sort();
        seen
    };
    assert_eq!(seen, rows(&state["balance"])?);

    // Its contracts, live at hub1, carried on against the chain.
    let node = Node(eco.chain().parse()?);
    let ids: Vec<String> = (state["contracts"].as_array().context("contracts")?.iter())
        .map(|c| c.as_str().unwrap_or_default().to_owned())
        .collect();
    let listed = holder::list(&path)?;
    let mut found: Vec<String> = listed
        .iter()
        .map(|c| licash_contracts::hex_id(&c.id))
        .collect();
    found.sort();
    let mut expected = ids.clone();
    expected.sort();
    assert_eq!(found, expected);
    for contract in &listed {
        assert_eq!(contract.hub, hub1);
        assert_eq!(contract.fate, Some(Fate::Live), "{contract:?}");
    }
    holder::resume(&wallet, &node, &path).await?;

    // Its notes paid on: to a new wallet at hub1, by a payment code.
    let bob = eco.wallet("bob")?;
    bob.add_hub(hub1).await?;
    let code = bob.payment_code(&[hub1.to_owned()])?;
    let code = code.licash.context("a Licash code")?;
    let before = available(&wallet, hub1)?;
    wallet.pay_code(hub1, &code, Msat::sats(1_000)).await?;
    until("bob paid", 60, || async {
        let inbox = bob.collect_inbox().await?;
        let got: Msat = inbox.received.iter().map(|r| r.amount).sum();
        Ok((got == Msat::sats(1_000)).then_some(()))
    })
    .await?;
    assert!(available(&wallet, hub1)? < before - Msat::sats(1_000));

    // The Lightning payment under way, through the provider replaced
    // meanwhile, paid once the outside node settles.
    let held = &state["held"];
    let lock = held["lock"].as_str().context("a lock")?;
    let preimage = held["preimage"].as_str().context("a preimage")?;
    let ours = (wallet.locks()?.into_iter().find(|l| l.id == lock)).context("the lock")?;
    assert_eq!(ours.state, LockState::Locked);
    eco.lncli(OUTSIDE, &["settleinvoice", preimage]).await?;
    let lock = until("the payment's lock paid", 180, || async {
        Ok(match wallet.follow_lock(lock).await {
            Ok(lock) if matches!(lock.state, LockState::Paid(_)) => Some(lock),
            Ok(_) | Err(licash_wallet::Error::Pending { .. }) => None,
            Err(e) => return Err(e.into()),
        })
    })
    .await?;
    assert_eq!(lock.state, LockState::Paid(hex_32(preimage)?));

    // The swap beta-1 made is in its history, and a new one is made.
    wallet.resume().await?;
    assert_eq!(wallet.swaps()?.len(), 1);
    eco.stock_at(hub2, SWAPPED).await?;
    let at_hub2 = available(&wallet, hub2)?;
    let amount = Msat::sats(SWAPPED / 2);
    // The provider's margin at hub2 includes the hub's depth and reaction
    // since beta-1 (194 blocks then, 203 now on this stack): over the 200
    // that `SwapLimits::usual` and beta-1's `--max-margin` allow, so a
    // wallet allowing more swaps, as tests/swaps.rs would, if it passed.
    let limits = SwapLimits {
        margin: 210,
        ..SwapLimits::usual(amount)
    };
    let swap = wallet.swap(eco.swaps(), hub1, hub2, amount, limits).await?;
    assert_eq!(swap.state, SwapState::Done, "{swap:?}");
    assert_eq!(available(&wallet, hub2)?, at_hub2 + amount);

    // The bridge account, registered by beta-1 under the old signed
    // requests, answers the current wallet's under the current bridge's.
    let bridge = state["bridge"].as_str().context("a bridge")?;
    let account = wallet.bridge_account(bridge).await?;
    assert_eq!(
        account.balance,
        state["bridge_balance_msat"].as_u64().unwrap()
    );
    assert_eq!(
        account.lightning_address,
        state["address"].as_str().map(str::to_owned)
    );
    let more = Msat::sats(2_000);
    wallet
        .top_up_bridge(bridge, more, Some(Msat::sats(50)))
        .await?;
    let topped = until("the account topped up", 180, || async {
        let account = wallet.bridge_account(bridge).await?;
        Ok((account.balance > account_balance(&state)).then_some(account.balance))
    })
    .await?;
    assert_eq!(topped, account_balance(&state) + more.msat());
    // And paid at its address from outside, as before the upgrade.
    eco.bridge_ready(bridge, hub2, 200).await?;
    let pay = eco
        .get_json(&format!("{bridge}/.well-known/lnurlp/alice"))
        .await?;
    let callback = pay["callback"].as_str().context("a callback")?;
    let invoice = eco.get_json(&format!("{callback}?amount=200000")).await?;
    let request = invoice["pr"].as_str().context("an invoice")?;
    let paying = eco.pay(OUTSIDE, request);
    let paid = until("the address paid", 180, || async {
        let account = wallet.bridge_account(bridge).await?;
        Ok((account.balance > topped).then_some(account.balance))
    })
    .await?;
    assert!(paying.await??, "the outside node's payment failed");
    assert!(
        (topped + 190_000..=topped + 200_000).contains(&paid),
        "{paid}"
    );

    // One contract closed early with its hub.
    let (cooperative, forced) = (hex_32(&ids[0])?, hex_32(&ids[1])?);
    let fold = holder::close(&wallet, &node, &path, &cooperative).await?;
    eco.mine(1).await?;
    let closed = (holder::list(&path)?
        .into_iter()
        .find(|c| c.id == cooperative))
    .unwrap();
    assert_eq!(closed.folded, Some(fold), "{closed:?}");
    // In the block just mined, there being no transaction index.
    let tip = eco.core("getbestblockhash", json!([])).await?;
    let block = eco.core("getblock", json!([tip, 1])).await?;
    let txids = block["tx"].as_array().context("a block's transactions")?;
    assert!(txids.iter().any(|t| *t == fold.to_string()), "{block}");

    // The other forced closed, though its hub answers, and carried through
    // its windows to the sweep.
    let rate = FeeRate::from_sat_per_vb_u32(2);
    let first = recovery::force_close(&wallet, &node, &path, &forced, rate).await?;
    assert!(first.error.is_none(), "{first:?}");
    let done = until("the forced close done", 900, || async {
        let height = eco.height().await?;
        let step = (recovery::advance(&wallet, &node, &path, rate).await?)
            .into_iter()
            .find(|r| r.id == forced)
            .context("the recovery")?;
        if step.stage == recovery::Stage::Done {
            return Ok(Some(step));
        }
        // Up to the block before the next step waits for.
        let wait = step
            .next_at
            .map_or(1, |at| at.saturating_sub(height + 1).max(1));
        eco.mine(wait).await?;
        Ok(None)
    })
    .await?;
    assert!(done.error.is_none(), "{done:?}");
    assert!(done.received.unwrap_or(0) > 0, "{done:?}");
    Ok(())
}

fn account_balance(state: &Value) -> u64 {
    state["bridge_balance_msat"].as_u64().unwrap_or(0)
}
