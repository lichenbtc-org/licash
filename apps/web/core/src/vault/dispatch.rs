//! The vault calls as the wallet's worker is asked them: by the desktop
//! host's names, their arguments as JSON the shared view sends, their answers
//! its records. One hook for all of them ([`dispatch`]).

use std::rc::Rc;

use licash_contracts::holder;
use licash_mobile::{
    contract_cap_at_least, contract_fee, contract_fit, contract_fundable, contract_max_cap,
    contract_price, contract_room, contracts::PaidContractQuote, recoveries::DisputeTrial,
    ContractRange, ContractTerms,
};
use licash_wallet::{Transport, Wallet};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::Value;

use super::calls::{check, Asked, Gates, Rated, Vaults};
use crate::views::Failure;

/// What the vault calls are made of.
pub struct Ctx<T, C> {
    pub wallet: Rc<Wallet<T>>,
    pub vaults: Rc<Vaults>,
    /// A chain for one call of the driver, as the chain source says, or
    /// why there is none.
    pub chain: Rc<dyn Fn() -> Result<C, Failure>>,
    /// The swap providers the wallet is given, which pay out her notes for
    /// the exit and a forced close's fees.
    pub providers: Vec<String>,
    /// How the browser stands ([`opens`] says whether a call asks): where
    /// there is none, a vault does not open.
    pub gates: Option<Gates>,
}

/// Whether `method` is a vault call, as the desktop host names them.
pub fn is_call(method: &str) -> bool {
    ALL.contains(&method)
}

/// The names the view calls, as the desktop host has them.
const ALL: [&str; 31] = [
    "force_close_fees",
    "contracts",
    "contract_quote",
    "contract_offer",
    "contract_room",
    "contract_price",
    "contract_fee",
    "contract_cap_at_least",
    "contract_max_cap",
    "contract_fit",
    "contract_fundable",
    "open_contract",
    "open_chosen_contract",
    "close_contract",
    "force_close_contract",
    "contract_safety",
    "contract_inspection",
    "exit_consent",
    "consent_to_exit",
    "revoke_exit_consent",
    "give_up_recovery",
    "allow_publication_fee",
    "recoveries",
    "paid_contracts",
    "resume_contracts",
    "restart_preparing",
    "drive_exits",
    "hub_keys",
    "recover_closes",
    "paid_contract_quote",
    "open_paid_contract",
];

/// Whether the vault call `method` runs without holding the worker's lock
/// (`worker::BUSY`, which serializes the wallet's own calls): those that may
/// wait for what drives the contracts ([`Vaults`] has them wait up to a
/// minute and a half), or take a long while with the hub: the wallet is of
/// use meanwhile. What they do to the wallet's file is done after the wait,
/// as one step, or by what holds the vaults' own guard, so that two drivers
/// never run at once.
/// `recover_closes` reads blocks for as long as the chain source takes.
/// `contracts` is a read with no await point: the one thread answers it
/// between the steps of whatever holds the lock, so that the view follows an
/// opening while a round waits on the network.
pub fn runs_free(method: &str) -> bool {
    matches!(
        method,
        "contracts"
            | "open_contract"
            | "open_chosen_contract"
            | "close_contract"
            | "force_close_contract"
            | "consent_to_exit"
            | "restart_preparing"
            | "revoke_exit_consent"
            | "give_up_recovery"
            | "allow_publication_fee"
            | "drive_exits"
            | "recover_closes"
    )
}

/// Whether `method` opens a vault, for which the browser's gates are looked
/// at first (and the storage asked to persist).
pub fn opens(method: &str) -> bool {
    matches!(
        method,
        "open_contract" | "open_chosen_contract" | "open_paid_contract"
    )
}

fn args_of<A: DeserializeOwned>(args: Value) -> Result<A, Failure> {
    serde_json::from_value(args).map_err(|e| Failure::invalid(format!("arguments: {e}")))
}

fn answer<A: serde::Serialize>(value: A, changes: bool) -> Result<(Value, bool), Failure> {
    let value = serde_json::to_value(value).map_err(Failure::failed)?;
    Ok((value, changes))
}

/// The answer to the vault call `method` of `args`, and whether it changed
/// what the wallet holds; none if `method` is no vault call.
#[allow(clippy::too_many_lines)]
pub async fn dispatch<T, C>(
    ctx: &Ctx<T, C>,
    method: &str,
    args: Value,
) -> Option<Result<(Value, bool), Failure>>
where
    T: Transport + 'static,
    C: holder::Chain + Rated + Send + Sync + 'static,
{
    if !is_call(method) {
        return None;
    }
    Some(call(ctx, method, args).await)
}

async fn call<T, C>(ctx: &Ctx<T, C>, method: &str, args: Value) -> Result<(Value, bool), Failure>
where
    T: Transport + 'static,
    C: holder::Chain + Rated + Send + Sync + 'static,
{
    let (wallet, vaults) = (ctx.wallet.as_ref(), &ctx.vaults);
    macro_rules! args {
        ($( $arg:ident : $ty:ty ),*) => {{
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Args { $($arg: $ty),* }
            let Args { $($arg),* } = args_of(args)?;
            ($($arg),*)
        }};
    }
    match method {
        "contracts" => answer(vaults.contracts(wallet)?, false),
        "contract_quote" => {
            let hub = args!(hub: String);
            answer(vaults.quote(wallet, &hub).await?, false)
        }
        "contract_offer" => answer(vaults.offer(wallet).await?, false),
        // The core's own arithmetic, as the apps' sheets size a contract with.
        "contract_room" => {
            let terms = args!(terms: ContractTerms);
            answer(contract_room(terms), false)
        }
        "contract_price" => {
            let (range, cap, blocks, funded) =
                args!(range: ContractRange, cap: u64, blocks: u32, funded: u64);
            answer(contract_price(range, cap, blocks, funded), false)
        }
        "contract_fee" => {
            let (range, cap, blocks, funded) =
                args!(range: ContractRange, cap: u64, blocks: u32, funded: u64);
            answer(contract_fee(range, cap, blocks, funded), false)
        }
        "contract_cap_at_least" => {
            let (range, sat) = args!(range: ContractRange, sat: u64);
            answer(contract_cap_at_least(range, sat), false)
        }
        "contract_max_cap" => {
            let (range, coin) = args!(range: ContractRange, coin: u64);
            answer(contract_max_cap(range, coin), false)
        }
        "contract_fit" => {
            let (range, blocks, coin, least_cap, inbound, dust, denominations, notes) = args!(
                range: ContractRange,
                blocks: u32,
                coin: u64,
                least_cap: u64,
                inbound: u64,
                dust: u64,
                denominations: Vec<u64>,
                notes: u32
            );
            answer(
                contract_fit(
                    range,
                    blocks,
                    coin,
                    least_cap,
                    inbound,
                    dust,
                    denominations,
                    notes,
                ),
                false,
            )
        }
        "contract_fundable" => {
            let (denominations, notes, wanted) =
                args!(denominations: Vec<u64>, notes: u32, wanted: u64);
            answer(contract_fundable(denominations, notes, wanted), false)
        }
        "open_contract" => {
            // `storage_risk_accepted` is read where the gates are ([`crate::vault::call`]).
            let (hub, blocks, max_price, _) = args!(
                hub: String,
                blocks: Option<u32>,
                max_price: Option<u64>,
                storage_risk_accepted: Option<bool>
            );
            opened(ctx, hub, Asked::Plain { blocks, max_price }).await
        }
        "open_chosen_contract" => {
            let (hub, cap, blocks, max_price, coin, _) = args!(
                hub: String,
                cap: u64,
                blocks: u32,
                max_price: u64,
                coin: Option<String>,
                storage_risk_accepted: Option<bool>
            );
            let asked = Asked::Chosen {
                cap,
                blocks,
                max_price,
                coin,
            };
            opened(ctx, hub, asked).await
        }
        "close_contract" => {
            let id = args!(id: String);
            let chain = (ctx.chain)()?;
            answer(vaults.close(wallet, &chain, &id).await?, true)
        }
        "force_close_contract" => {
            let (id, trial) = args!(id: String, trial: DisputeTrial);
            let chain = (ctx.chain)()?;
            answer(vaults.force_close(wallet, &chain, &id, trial).await?, true)
        }
        "contract_safety" => {
            let (id, exit_margin, timeout_slack) =
                args!(id: String, exit_margin: Option<u32>, timeout_slack: Option<u32>);
            answer(
                vaults.safety(wallet, &id, exit_margin, timeout_slack)?,
                false,
            )
        }
        "contract_inspection" => {
            let id = args!(id: String);
            answer(vaults.inspection(wallet, &id)?, false)
        }
        "exit_consent" => answer(vaults.exit_consent(wallet)?, false),
        "consent_to_exit" => {
            let (address, exit_margin) = args!(address: String, exit_margin: Option<u32>);
            answer(
                vaults
                    .consent_to_exit(wallet, &address, exit_margin)
                    .await?,
                true,
            )
        }
        "revoke_exit_consent" => answer(vaults.revoke_exit_consent(wallet).await?, true),
        "give_up_recovery" => {
            let id = args!(id: String);
            answer(vaults.give_up_recovery(wallet, &id).await?, true)
        }
        "allow_publication_fee" => {
            let (id, sats) = args!(id: String, sats: u64);
            answer(vaults.allow_publication_fee(wallet, &id, sats).await?, true)
        }
        "recoveries" => answer(vaults.recoveries(wallet)?, false),
        "paid_contracts" => answer(vaults.paid_contracts(wallet)?, false),
        "force_close_fees" => {
            // The explorer the desktop is told to ask is not asked: the
            // chain source's own rates are.
            let (id, _explorer) = args!(id: String, explorer: Option<String>);
            let chain = (ctx.chain)()?;
            answer(vaults.force_close_fees(wallet, &chain, &id).await?, false)
        }
        "drive_exits" => {
            let chain = (ctx.chain)()?;
            answer(
                vaults.drive_exits(wallet, &chain, &ctx.providers).await?,
                true,
            )
        }
        "paid_contract_quote" => {
            let (hub, from, cap, blocks, worth) = args!(
                hub: String,
                from: Option<String>,
                cap: Option<u64>,
                blocks: Option<u32>,
                worth: Option<u64>
            );
            let quote =
                super::paid::quote(wallet, &ctx.providers, (&hub, from), (cap, blocks, worth))
                    .await?;
            answer(quote, false)
        }
        "open_paid_contract" => {
            // `storage_risk_accepted` is read where the gates are ([`crate::vault::call`]).
            let (quote, _) = args!(quote: PaidContractQuote, storage_risk_accepted: Option<bool>);
            let gates = ctx
                .gates
                .ok_or_else(|| Failure::failed("the browser's gates were not looked at"))?;
            check(&gates)?;
            answer(super::paid::open(wallet, &quote).await?, true)
        }
        "hub_keys" => answer(super::closes::hub_keys(wallet)?, false),
        "recover_closes" => {
            let (hub_address, close_root, from) =
                args!(hub_address: String, close_root: String, from: u32);
            let chain = (ctx.chain)()?;
            answer(
                super::closes::recover_closes(wallet, &chain, &hub_address, &close_root, from)
                    .await?,
                false,
            )
        }
        // The preparation of a contract being opened, begun again: what a
        // reload does, for a garbling that does not advance.
        "restart_preparing" => {
            if !vaults.preparing(wallet)? {
                return Err(Failure::invalid("No contract is being prepared now."));
            }
            restarted(ctx).await
        }
        // Carrying contracts on is the worker's round ([`Vaults::resume`]).
        "resume_contracts" => Err(Failure::invalid("not in the web wallet yet")),
        _ => unreachable!("a name of ALL"),
    }
}

/// A vault opening at `hub` as `asked`, in the background: where the browser
/// has no worker to start it in, none.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
async fn opened<T, C>(ctx: &Ctx<T, C>, hub: String, asked: Asked) -> Result<(Value, bool), Failure>
where
    T: Transport + 'static,
    C: holder::Chain + Send + Sync + 'static,
{
    let gates = ctx
        .gates
        .ok_or_else(|| Failure::failed("the browser's gates were not looked at"))?;
    let chain = (ctx.chain)()?;
    let record = ctx
        .vaults
        .open(Rc::clone(&ctx.wallet), chain, gates, &hub, asked)
        .await?;
    answer(record, true)
}

/// The preparation being started again, in the background, as the worker's
/// round carries the contracts on.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
async fn restarted<T, C>(ctx: &Ctx<T, C>) -> Result<(Value, bool), Failure>
where
    T: Transport + 'static,
    C: holder::Chain + Send + Sync + 'static,
{
    // A chain source named, or why not: then made again as the driver asks.
    (ctx.chain)()?;
    let chain = Rc::clone(&ctx.chain);
    let make = move || chain().unwrap_or_else(|_| unreachable!("a chain made a moment ago"));
    ctx.vaults
        .restart_preparing(Rc::clone(&ctx.wallet), make, ctx.providers.clone())
        .await?;
    answer((), true)
}

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
async fn restarted<T, C>(_: &Ctx<T, C>) -> Result<(Value, bool), Failure>
where
    T: Transport + 'static,
    C: holder::Chain + Send + Sync + 'static,
{
    Err(Failure::invalid(
        "contracts are prepared in a browser's worker",
    ))
}

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
async fn opened<T, C>(_: &Ctx<T, C>, _: String, _: Asked) -> Result<(Value, bool), Failure>
where
    T: Transport + 'static,
    C: holder::Chain + Send + Sync + 'static,
{
    Err(Failure::invalid("contracts open in a browser's worker"))
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;
    use serde_json::json;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};
    use crate::vault::VaultChain;

    fn ctx(dir: &tempfile::TempDir) -> Ctx<Fake, VaultChain<Fake>> {
        let fake = Fake::new(Chain::new(3));
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            fake.clone(),
        )
        .unwrap();
        Ctx {
            wallet: Rc::new(wallet),
            vaults: Rc::default(),
            chain: Rc::new(move || {
                Ok(VaultChain::new(
                    "https://esplora.test/api".into(),
                    ChainProfile::Core30DefaultRegtest,
                    fake.clone(),
                ))
            }),
            providers: Vec::new(),
            gates: None,
        }
    }

    fn range() -> Value {
        json!({
            "min_cap": 1000, "max_cap": 100000, "min_blocks": 100, "max_blocks": 50000,
            "per_coin": u32::MAX, "reserve": 25000, "fee": 1000, "ppm_year": 40000,
            "ppm_year_funded": 20000, "year_blocks": 52560
        })
    }

    /// A vault paid for with notes is quoted at a hub the wallet uses, and
    /// opened behind the gates of the others: storage not promised kept is
    /// refused as `storage_not_kept` unless the risk is accepted, memory, no
    /// chain source and no Web Locks always.
    #[tokio::test]
    async fn a_vault_paid_for_is_quoted_and_opened_behind_the_gates() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(&dir);
        let quote = json!({
            "hub": "https://nowhere.test", "blocks": 1000, "least": null, "value": 10000,
            "price": 9000, "cap": 4096, "funded": 1000,
            "payout": {
                "address": "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080", "amount": 10000,
                "fee_msat": 0, "provider_fee_msat": 0, "claim_fee": 0, "lock_fee_msat": 0,
                "hub": "https://nowhere.test", "provider": "https://provider.test",
                "provider_name": null, "depth": 1
            }
        });
        let asked = json!({"quote": quote});
        let accepted = json!({"quote": quote, "storage_risk_accepted": true});
        let open = Gates {
            opfs: true,
            chain: true,
            locks: true,
            persisted: true,
            risk_accepted: false,
        };
        async fn says(ctx: &Ctx<Fake, VaultChain<Fake>>, args: Value) -> Failure {
            let answered = dispatch(ctx, "open_paid_contract", args).await;
            answered.unwrap().unwrap_err()
        }
        // Its gates are looked at: none looked at is a failure of the worker's.
        let failed = says(&ctx, asked.clone()).await;
        assert!(
            failed.to_string().contains("gates were not looked at"),
            "{failed}"
        );
        // Not kept: its own failure, until the person accepts it.
        ctx.gates = Some(Gates {
            persisted: false,
            ..open
        });
        let refused = says(&ctx, asked.clone()).await;
        assert_eq!(refused.json()["kind"], "storage_not_kept");
        ctx.gates = Some(Gates {
            persisted: false,
            risk_accepted: true,
            ..open
        });
        // Accepted, it goes on to the hub, which the wallet does not use.
        let gone = says(&ctx, accepted.clone()).await;
        assert!(gone.to_string().contains("no hub you use"), "{gone}");
        // The others are refused whatever is accepted.
        for shut in [
            Gates {
                opfs: false,
                ..open
            },
            Gates {
                chain: false,
                ..open
            },
            Gates {
                locks: false,
                ..open
            },
        ] {
            ctx.gates = Some(Gates {
                risk_accepted: true,
                ..shut
            });
            let refused = says(&ctx, accepted.clone()).await;
            assert_eq!(refused.json()["kind"], "invalid", "{shut:?}");
            assert!(!refused.to_string().contains("no hub you use"), "{shut:?}");
        }
        // Quoted at no hub the wallet uses: refused before a provider is asked.
        let refused = dispatch(
            &ctx,
            "paid_contract_quote",
            json!({"hub": "https://nowhere.test"}),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(refused.to_string().contains("no hub you use"), "{refused}");
        assert!(dispatch(&ctx, "paid_contracts", json!({}))
            .await
            .unwrap()
            .is_ok());
    }

    #[tokio::test]
    async fn what_is_no_vault_call_is_not_answered() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(&dir);
        // The worker's own calls are its own.
        assert!(dispatch(&ctx, "balance", json!({})).await.is_none());
        assert!(dispatch(&ctx, "state", json!({})).await.is_none());
    }

    #[tokio::test]
    async fn the_reads_answer_as_the_hosts_do_and_what_needs_a_vault_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let open = ctx(&dir);
        let ask = |method: &'static str, args: Value| {
            let open = &open;
            async move { dispatch(open, method, args).await.unwrap() }
        };
        assert_eq!(
            ask("contracts", json!({})).await.unwrap(),
            (json!([]), false)
        );
        assert_eq!(
            ask("recoveries", json!({})).await.unwrap(),
            (json!([]), false)
        );
        assert_eq!(
            ask("paid_contracts", json!({})).await.unwrap(),
            (json!([]), false)
        );
        assert_eq!(
            ask("exit_consent", json!({})).await.unwrap(),
            (Value::Null, false)
        );
        // Arguments are the host's, no more.
        let error = ask("contract_quote", json!({"hub": "x", "more": 1})).await;
        assert!(error.unwrap_err().to_string().contains("arguments"));
        let error = ask("contract_quote", json!({"hub": "https://nowhere.test"})).await;
        assert!(error.unwrap_err().to_string().contains("no hub you use"));
        // The arithmetic is the core's.
        let price = ask(
            "contract_price",
            json!({"range": range(), "cap": 4096, "blocks": 26000, "funded": 0}),
        )
        .await;
        let expected = contract_price(serde_json::from_value(range()).unwrap(), 4096, 26000, 0);
        assert_eq!(price.unwrap(), (json!(expected), false));
        let fit = ask(
            "contract_fundable",
            json!({"denominations": [1, 2, 4], "notes": 3, "wanted": 6}),
        )
        .await;
        assert_eq!(
            fit.unwrap(),
            (json!(contract_fundable(vec![1, 2, 4], 3, 6)), false)
        );
        // What changes a contract, of none: refused, not made up.
        let error = ask("close_contract", json!({"id": "00".repeat(32)})).await;
        assert!(error.is_err());
        let error = ask(
            "force_close_contract",
            json!({
                "id": "00".repeat(32),
                "trial": {"dispute": false, "overclaim": false, "contest_anyway": false}
            }),
        )
        .await;
        assert!(error.is_err());
        // The exit of a wallet with no vault has nothing to do, and the fees
        // of forcing a contract that is none closed are not made up.
        assert_eq!(
            ask("drive_exits", json!({})).await.unwrap(),
            (json!([]), true)
        );
        let error = ask("force_close_fees", json!({"id": "00".repeat(32)})).await;
        assert!(error.is_err());
        let error = ask(
            "force_close_fees",
            json!({"id": "00".repeat(32), "explorer": null}),
        )
        .await;
        assert!(error.is_err());
        // Carried on by the worker's round, not by a call.
        assert!(ask("resume_contracts", json!({})).await.is_err());
        // A preparation is begun again only while one is under way: none is,
        // with no contract, nor with one that is not being prepared.
        let said = |error: Result<(Value, bool), Failure>| error.unwrap_err().to_string();
        assert_eq!(
            said(ask("restart_preparing", json!({})).await),
            "No contract is being prepared now."
        );
        holder::seed_contract(open.wallet.path(), "https://hub.test", &Default::default()).unwrap();
        assert_eq!(
            said(ask("restart_preparing", json!({})).await),
            "No contract is being prepared now."
        );
        assert!(is_call("restart_preparing") && runs_free("restart_preparing"));
        // What may wait on the vaults' driver does not hold up the wallet.
        for method in [
            "open_chosen_contract",
            "close_contract",
            "give_up_recovery",
            "drive_exits",
            "recover_closes",
            // A read with no await: answered between a round's steps.
            "contracts",
        ] {
            assert!(runs_free(method) && is_call(method), "{method}");
        }
        for method in [
            "contract_quote",
            "contract_safety",
            "exit_consent",
            "balance",
        ] {
            assert!(!runs_free(method), "{method}");
        }
        // An opening needs a browser's worker, and its gates first.
        assert!(
            opens("open_contract") && opens("open_chosen_contract") && opens("open_paid_contract")
        );
        assert!(!opens("contracts") && !opens("close_contract"));
        let error = ask("open_contract", json!({"hub": "x"})).await;
        assert!(error.is_err());
        // The risk the person accepts is an argument of both, not an unknown one.
        for (method, args) in [
            (
                "open_contract",
                json!({"hub": "x", "storage_risk_accepted": true}),
            ),
            (
                "open_chosen_contract",
                json!({"hub": "x", "cap": 1, "blocks": 1, "max_price": 1, "storage_risk_accepted": true}),
            ),
        ] {
            let error = ask(method, args).await.unwrap_err().to_string();
            assert!(!error.contains("unknown field"), "{method}: {error}");
        }
    }
}
