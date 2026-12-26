//! `licash-wallet contract`: recovery contracts at
//! the wallet's hubs, kept beside its file, each paid from a coin of the
//! wallet's on Bitcoin. `hub fees`: more than a hub charged as they
//! opened, agreed to. `force-close`, `recoveries` and
//! `give-up`, `allow-fee`: one its hub left silent, closed by the wallet.
//! `recovery-statement` and `import-proof`: one its hub answered, proved
//! on another machine.

use std::io::IsTerminal as _;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use licash_contracts::holder::recovery::{self, Mark, Recovery, Step, StepKind};
use licash_contracts::holder::{self, safety, Ask, Contract, Node};
use licash_transport::Http;
use licash_wallet::{Blocks as _, Msat, Wallet};
use serde_json::json;

use crate::payout::Provider;
use crate::show;

fn node(chain: Option<&str>) -> anyhow::Result<Node> {
    let chain = chain.context(
        "--chain: Bitcoin Core as http://user:password@127.0.0.1:8332, \
         or Esplora as esplora+https://esplora.example/api",
    )?;
    Ok(Node(chain.parse().context("--chain")?))
}

/// Hold each hub to the fees the wallet's contracts there opened under,
/// or its owner approved since. A wallet whose contracts cannot be read
/// holds no hub to any, as one with none.
pub fn agree(wallet: &Wallet<Http>, path: &Path) {
    if let Err(e) = holder::fees::agree(wallet, path, None) {
        tracing::warn!("what the contracts' hubs may charge: {e:#}");
    }
}

/// What `hub` charges now beside what the wallet agreed to there, asked
/// again; with `yes`, agreed to as the wallet last heard it, without
/// asking: what was shown.
pub async fn approve_fees(
    wallet: &Wallet<Http>,
    path: &Path,
    hub: &str,
    yes: bool,
    json: bool,
) -> anyhow::Result<()> {
    let hub = hub.trim_end_matches('/');
    let agreed = wallet.fee_ceilings(hub)?;
    let charged = match yes {
        true => {
            let hubs = wallet.hubs()?;
            let known = hubs.iter().find(|(url, _)| url == hub);
            let (_, info) = known.with_context(|| format!("{hub} is no hub this wallet trusts"))?;
            info.fees
        }
        false => wallet.add_hub(hub).await?.fees,
    };
    let raised = agreed.is_some_and(|agreed| charged.above(&agreed));
    if yes && raised {
        holder::fees::approve(wallet, path, hub, &charged, None)?;
    }
    let now = wallet.fee_ceilings(hub)?;
    let said = |fees: &licash_api::Fees| crate::say::fees(fees);
    let line = match (agreed, raised, yes) {
        (None, ..) => format!(
            "nothing to approve: no contract holds {hub} to its fees\ncharges  {}",
            said(&charged)
        ),
        (Some(agreed), false, _) => format!(
            "nothing to approve: {hub} charges no more than agreed\ncharges  {}\nagreed   {}",
            said(&charged),
            said(&agreed)
        ),
        (Some(agreed), true, false) => format!(
            "{hub} charges more than agreed: `hub fees {hub} --yes` agrees to it\ncharges  {}\nagreed   {}",
            said(&charged),
            said(&agreed)
        ),
        (Some(agreed), true, true) => format!(
            "approved\ncharges  {}\nagreed   {}\nbefore   {}",
            said(&charged),
            now.as_ref().map_or_else(|| "nothing".into(), said),
            said(&agreed)
        ),
    };
    show(
        json,
        json!({
            "hub": hub, "charged": charged, "agreed_before": agreed, "agreed": now,
            "raised": raised, "approved": yes && raised,
        }),
        line,
    );
    Ok(())
}

/// What `contract open` asks of a hub, as given.
pub struct Asked {
    pub blocks: Option<u32>,
    pub max_price: Option<u64>,
    pub cap: Option<u32>,
    /// Sat past her part asked of the hub, on its terms.
    pub inbound: u32,
    pub coin: Option<bitcoin::OutPoint>,
    /// At a hub charging more than is sane too.
    pub any_fees: bool,
    /// Under her own Groth16 setup, its key.
    pub setup: Option<std::sync::Arc<lichen_babe::sp1::Key>>,
}

/// Open a contract at `hub` closing `blocks` from now [default: half a
/// year, clamped to the hub's range], paying at most `max_price` [default: no ceiling
/// beyond sane fees], protecting at least `cap` sat if chosen [default: her
/// part and `inbound` sat more, asked of the hub], paid from `coin` [default:
/// the smallest free that a contract takes whole]. Her coin is spent whole:
/// what the reserve and the hub's fee leave of it is her part of the
/// contract, issued back to her as notes.
pub async fn open(
    wallet: &Wallet<Http>,
    path: &Path,
    chain: Option<&str>,
    hub: &str,
    asked: Asked,
    json: bool,
) -> anyhow::Result<()> {
    let chain = node(chain)?;
    let hub = hub.trim_end_matches('/');
    let hubs = wallet.hubs()?;
    let (_, info) = hubs
        .iter()
        .find(|(url, _)| url == hub)
        .with_context(|| format!("{hub} is no hub this wallet trusts: `hub add` it first"))?;
    let offered = info
        .contracts
        .with_context(|| format!("{hub} opens no contracts"))?;
    let blocks = asked.blocks.unwrap_or(offered.range.suggested_blocks());
    let ask = Ask {
        blocks,
        max_price: asked.max_price.unwrap_or(u64::MAX),
        cap: asked.cap,
        inbound: asked.inbound,
        deposit: asked.coin,
        setup: asked.setup,
    };
    let opening = async {
        match asked.any_fees {
            true => holder::open_anyway(wallet, &chain, path, hub, ask).await,
            false => holder::open_with(wallet, &chain, path, hub, ask).await,
        }
    };
    let progress = !json && std::io::stderr().is_terminal();
    let contract = told(opening, progress).await?;
    // Its terms as they came of her coin: the cap and her part.
    let funded = u32::try_from(contract.funded).unwrap_or(u32::MAX);
    let terms = Terms::of(hub, &offered, Some(contract.cap), Some(blocks), funded)?;
    let mut value = contract_json(&contract);
    value["terms"] = terms.json();
    let day = wallet.network().blocks_a_day();
    let line = format!("{}\n{}", terms.lines(day), contract_line(&contract));
    show(json, value, line);
    Ok(())
}

/// `opening` awaited, saying how it goes on stderr each second if
/// `progress`, on one line overwritten: preparing, then uploading.
async fn told<T>(opening: impl std::future::Future<Output = T>, progress: bool) -> T {
    use std::io::Write as _;
    if !progress {
        return opening.await;
    }
    tokio::pin!(opening);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    // Where the upload of the opening shown began: its speed from then.
    let mut upload: Option<([u8; 32], Instant, u64)> = None;
    let mut said = false;
    let done = loop {
        tokio::select! {
            done = &mut opening => break done,
            _ = tick.tick() => {
                let Some(id) = holder::latest_opening() else { continue };
                let traffic = holder::traffic(&id);
                if let Some(t) = traffic.filter(|t| t.expected.is_some()) {
                    if upload.is_none_or(|(of, ..)| of != id) {
                        upload = Some((id, Instant::now(), t.bytes));
                    }
                }
                let since = upload
                    .filter(|(of, ..)| *of == id)
                    .map(|(_, at, bytes)| (at.elapsed(), bytes));
                if let Some(line) = progress_line(holder::stepping(&id), traffic, since) {
                    eprint!("\r\x1b[K{line}");
                    let _ = std::io::stderr().flush();
                    said = true;
                }
            }
        }
    };
    if said {
        eprint!("\r\x1b[K");
        let _ = std::io::stderr().flush();
    }
    done
}

/// How an opening goes, in a line: its holder preparing a step, for how
/// long; else what it exchanged with its hub, and once its upload began
/// (`upload`: how long ago, and what it had exchanged then), how much of
/// it is sent, at what speed, and about how long the rest takes.
fn progress_line(
    stepping: Option<Duration>,
    traffic: Option<holder::Traffic>,
    upload: Option<(Duration, u64)>,
) -> Option<String> {
    let clock = |s: u64| format!("{}:{:02}", s / 60, s % 60);
    let mb = |b: u64| format!("{:.1} MB", b as f64 / 1e6);
    if let Some(took) = stepping {
        return Some(format!("preparing, {}", clock(took.as_secs())));
    }
    let t = traffic?;
    let Some(expected) = t.expected else {
        return Some(format!("opening: {} exchanged with the hub", mb(t.bytes)));
    };
    let mut parts = vec![format!(
        "uploading: {} of about {}",
        mb(t.bytes),
        mb(expected.max(t.bytes))
    )];
    let (seconds, sent) = upload.map_or((0, 0), |(took, before)| {
        (took.as_secs(), t.bytes.saturating_sub(before))
    });
    if seconds > 0 && sent > 0 {
        let rate = sent / seconds;
        parts.push(format!("{} kbps", rate * 8 / 1000));
        if rate > 0 && expected > t.bytes {
            let left = (expected - t.bytes) / rate;
            parts.push(format!("about {} left", clock(left)));
        }
    }
    Some(parts.join(", "))
}

/// Pay for a contract at `hub` as `asked`, its deposit a coin paid to the
/// wallet for notes at the hub `from` through `provider` (at its URL, or
/// announced on relays) ([`holder::paid`]), the claim's, provider's and
/// lock fees `max_fee` at most [default: 1% of the coin and 2000], the
/// claim budgeted at `fee_rate`. Opened once the coin is the wallet's, as
/// [`list`] with a chain carries it on: at once if it already is.
pub async fn open_paid(
    wallet: &Wallet<Http>,
    path: &Path,
    chain: Option<&str>,
    hub: &str,
    asked: Asked,
    (provider, from, max_fee, fee_rate): (
        Provider,
        String,
        Option<licash_wallet::Msat>,
        Option<u64>,
    ),
    json: bool,
) -> anyhow::Result<()> {
    let node = node(chain)?;
    let hub = hub.trim_end_matches('/');
    let hubs = wallet.hubs()?;
    let (_, info) = hubs
        .iter()
        .find(|(url, _)| url == hub)
        .with_context(|| format!("{hub} is no hub this wallet trusts: `hub add` it first"))?;
    let offered = info
        .contracts
        .with_context(|| format!("{hub} opens no contracts"))?;
    let ask = Ask {
        blocks: asked.blocks.unwrap_or(offered.range.suggested_blocks()),
        max_price: asked.max_price.unwrap_or(u64::MAX),
        cap: asked.cap,
        inbound: asked.inbound,
        deposit: None,
        setup: None,
    };
    let source = crate::payout::source(chain.unwrap_or_default())?;
    let rate = crate::onchain::rate(&source, fee_rate).await?;
    // The coin as large as a provider pays out at least, the rest hers.
    let to = wallet.fallback_address()?.to_string();
    let floor = crate::payout::least(wallet, &provider, (&from, &to), rate).await?;
    let coin = holder::paid::coin(wallet, hub, ask, floor.unwrap_or(0)).await?;
    let max_fee = max_fee.unwrap_or(crate::payout::usual_max_fee(coin.value));
    let pair = (from.as_str(), coin.to.as_str());
    let quote = crate::payout::quote(wallet, provider, pair, coin.value, (max_fee, rate), json);
    let quote = quote.await?;
    let paid = holder::paid::pay(wallet, path, &coin, &quote).await?;
    // Its coin perhaps confirmed already: opened if so.
    let contracts = holder::resume(wallet, &node, path).await?;
    let payouts = wallet.payouts()?;
    let claim = payouts
        .iter()
        .find(|p| p.hash == paid.ticket)
        .and_then(|p| p.claim);
    let opened = claim.and_then(|claim| contracts.iter().find(|c| c.deposit.txid == claim));
    let coin = opened.map(|c| c.deposit);
    let value = json!({
        "ticket": paid.ticket,
        "hub": hub,
        "provider": quote.provider,
        "from": quote.from,
        "value": paid.value,
        "price": paid.price,
        "cap": paid.fit.cap,
        "funded": paid.fit.funded,
        "coin": coin.map(|c| c.to_string()),
        "contract": opened.map(contract_json),
    });
    let line = match opened {
        Some(contract) => contract_line(contract),
        None => format!(
            "paying for a coin of {} sat (the price {} and {} yours) to open a contract of {} sat \
             at {hub}: it opens once the coin is the wallet's, as `contract list --chain` carries it on",
            paid.value, paid.price, paid.fit.funded, paid.fit.cap,
        ),
    };
    show(json, value, line);
    Ok(())
}

/// What a contract at `hub` costs, itemized, before it is opened: `cap`
/// sat over `blocks` [default: the hub's fixed terms], `funded` of it hers,
/// and the caps it lets holders choose.
pub fn terms(
    wallet: &Wallet<Http>,
    hub: &str,
    chosen: (Option<u32>, Option<u32>),
    funded: u32,
    json: bool,
) -> anyhow::Result<()> {
    let hub = hub.trim_end_matches('/');
    let hubs = wallet.hubs()?;
    let (_, info) = hubs
        .iter()
        .find(|(url, _)| url == hub)
        .with_context(|| format!("{hub} is no hub this wallet trusts: `hub add` it first"))?;
    let offered = info
        .contracts
        .with_context(|| format!("{hub} opens no contracts"))?;
    let (cap, blocks) = chosen;
    let terms = Terms::of(hub, &offered, cap, blocks, funded)?;
    let mut value = terms.json();
    let mut lines = terms.lines(wallet.network().blocks_a_day());
    // Whether it has room for one, as it last said: known before a coin is sent.
    let (room, why) = room(&offered);
    value["room"] = json!(room);
    if let Some(funds) = offered.funds {
        value["funds"] = json!(funds);
    }
    if let Some(why) = why {
        lines.push_str(&format!("\nroom         none: {why}"));
    }
    // How long a recovery without the hub takes, as the hub chose: said
    // by hubs since they chose it.
    if let Some(windows) = offered.windows {
        value["windows"] = json!(windows);
        value["exit_blocks"] = json!(windows.exit_blocks());
        let a_day = wallet.network().blocks_a_day();
        lines.push_str(&format!("\n{}", exit_line(&windows, a_day)));
    }
    {
        let range = offered.range;
        value["min_cap"] = json!(range.min_cap);
        value["max_cap"] = json!(range.max_cap);
        value["min_blocks"] = json!(range.min_blocks);
        value["max_blocks"] = json!(range.max_blocks);
        value["per_coin"] = json!(range.per_coin);
        // A bound by the coin paying, of hubs before none was: none said of those since.
        let per_coin = match range.per_coin {
            u32::MAX => String::new(),
            times => format!(", at most {times} times the coin paying it"),
        };
        lines.push_str(&format!(
            "\ncaps         {} to {} sat{per_coin}\nblocks       {} to {}",
            crate::say::grouped(range.min_cap.into()),
            crate::say::grouped(range.max_cap.into()),
            crate::say::grouped(range.min_blocks.into()),
            crate::say::grouped(range.max_blocks.into()),
        ));
    }
    show(json, value, lines);
    Ok(())
}

/// How long a recovery without the hub takes at most, in a line, a day
/// being `blocks_a_day` blocks: each window, as the hub chose it.
fn exit_line(w: &licash_api::ContractWindows, blocks_a_day: u32) -> String {
    use crate::say::grouped;
    let blocks = w.exit_blocks();
    format!(
        "recovery     {} blocks at most without the hub (about {} days): {} to respond, \
         {} to contest, {} to prove, {} to challenge, {} to answer",
        grouped(blocks.into()),
        grouped(u64::from(blocks).div_ceil(blocks_a_day.max(1).into())),
        w.response,
        w.contest,
        w.assert,
        w.challenge,
        w.answer,
    )
}

/// Whether the hub offering `offered` has room for a new contract, as it
/// last said, in a word, and why not in a line: none while it has, or says
/// nothing of it, as hubs before any did.
fn room(offered: &licash_api::Contracts) -> (&'static str, Option<&'static str>) {
    match offered.room() {
        licash_api::Room::Open => ("open", None),
        licash_api::Room::Full => (
            "full",
            Some("this hub can't open new contracts right now, try later or another hub"),
        ),
        licash_api::Room::Unfunded => (
            "unfunded",
            Some(
                "this hub lends none of a contract right now, only one you fund whole opens there",
            ),
        ),
    }
}

/// A contract's terms and what opening it costs, itemized: the hub's
/// opening fee, its interest by the year on the part it funds and on
/// hers, her reserve (returned as it closes) and her part (issued back to
/// her as notes).
struct Terms {
    cap: u32,
    blocks: u32,
    funded: u32,
    reserve: u64,
    price: u64,
    /// The fee itemized.
    fee: (licash_api::ContractRange, licash_api::ContractFee),
}

/// Refused unless `funded` sat of a contract of `cap` sat are within it.
fn funds_at_most(funded: u32, cap: u32) -> anyhow::Result<()> {
    anyhow::ensure!(
        funded <= cap,
        "{} sat funded is more than the contract's {}",
        crate::say::grouped(funded.into()),
        crate::say::sat(u64::from(cap))
    );
    Ok(())
}

impl Terms {
    fn of(
        hub: &str,
        offered: &licash_api::Contracts,
        cap: Option<u32>,
        blocks: Option<u32>,
        funded: u32,
    ) -> anyhow::Result<Self> {
        // Half a year, and the least cap it offers, unless she chose.
        let range = offered.range;
        let blocks = blocks.unwrap_or(range.suggested_blocks());
        let cap = cap.unwrap_or(range.min_cap);
        anyhow::ensure!(
            range.allows_cap(cap),
            "{hub} offers no contracts of {} sat: choose one of {} to {} sat{}",
            crate::say::grouped(cap.into()),
            crate::say::grouped(range.min_cap.into()),
            crate::say::grouped(range.max_cap.into()),
            match range.cap_at_least(cap.into()) {
                Some(up) => format!(", such as {}", crate::say::grouped(up.into())),
                None => String::new(),
            }
        );
        funds_at_most(funded, cap)?;
        Ok(Self {
            cap,
            blocks,
            funded,
            reserve: range.reserve,
            price: range.price(cap, blocks, funded),
            fee: (range, range.fee(cap, blocks, funded)),
        })
    }

    /// The price and her part: the most a u64 holds at most, whatever
    /// the hub's range says.
    fn pays(&self) -> u64 {
        self.price.saturating_add(u64::from(self.funded))
    }

    fn json(&self) -> serde_json::Value {
        let mut value = json!({
            "cap": self.cap,
            "blocks": self.blocks,
            "funded": self.funded,
            "reserve": self.reserve,
            "fee": self.price.saturating_sub(self.reserve),
            "price": self.price,
            "pays": self.pays(),
        });
        let (range, fee) = self.fee;
        value["opening_fee"] = json!(fee.opening);
        value["ppm_year"] = json!(range.ppm_year);
        value["interest"] = json!(fee.interest);
        value["ppm_year_funded"] = json!(range.ppm_year_funded);
        value["interest_funded"] = json!(fee.interest_funded);
        value
    }

    /// The terms in words, a day being `blocks_a_day` blocks of the
    /// wallet's network ([`licash::spend::ChainProfile::blocks_a_day`]).
    fn lines(&self, blocks_a_day: u32) -> String {
        use crate::say::{grouped, percent, sat};
        let hubs = self.cap - self.funded;
        let mut lines = vec![
            format!(
                "covers       {}{}",
                sat(u64::from(self.cap)),
                match self.funded {
                    0 => String::new(),
                    f => format!(
                        ", {} funded by the hub, {} by you",
                        grouped(hubs.into()),
                        grouped(f.into())
                    ),
                }
            ),
            format!(
                "over         {} blocks (about {} days)",
                grouped(self.blocks.into()),
                grouped(u64::from(self.blocks).div_ceil(blocks_a_day.max(1).into()))
            ),
        ];
        let fee = self.price.saturating_sub(self.reserve);
        let (range, f) = self.fee;
        lines.push(format!("opening fee  {}", sat(f.opening)));
        lines.push(format!(
            "interest     {}, {} a year on the hub's {}",
            sat(f.interest),
            percent(range.ppm_year.into()),
            grouped(hubs.into())
        ));
        if self.funded > 0 {
            lines.push(format!(
                "interest     {}, {} a year on your {}",
                sat(f.interest_funded),
                percent(range.ppm_year_funded.into()),
                grouped(self.funded.into())
            ));
        }
        lines.push(match self.reserve {
            0 => "reserve      none: a forced close is paid from your coins on Bitcoin".to_owned(),
            reserve => format!("reserve      {}, returned as it closes", sat(reserve)),
        });
        lines.push(format!(
            "price        {}: fee {}{}",
            sat(self.price),
            sat(fee),
            crate::say::share(fee, u64::from(self.cap))
                .map(|s| format!(" ({s} of what it covers)"))
                .unwrap_or_default()
        ));
        if self.funded > 0 {
            lines.push(format!(
                "your part    {}, issued back to you as notes once its funding is buried",
                sat(u64::from(self.funded))
            ));
            lines.push(format!(
                "paid         {} from your coin, and the transaction's fee",
                sat(self.pays())
            ));
        }
        lines.join("\n")
    }
}

/// The wallet's contracts, those under way carried on and their F watched.
pub async fn list(
    wallet: &Wallet<Http>,
    path: &Path,
    chain: Option<&str>,
    json: bool,
) -> anyhow::Result<()> {
    let (contracts, claims) = match chain {
        Some(_) => {
            let node = node(chain)?;
            let contracts = holder::resume(wallet, &node, path).await?;
            let tip = node.height().await.map_err(|e| anyhow::anyhow!(e))?;
            let each = holder::coverage(wallet, path, &contracts, tip)?;
            let claims = |c: &Contract| c.live(tip).then(|| each.get(&c.id).copied().unwrap_or(0));
            let claims: Vec<_> = contracts.iter().map(claims).collect();
            (contracts, claims)
        }
        None => {
            let contracts = holder::list(path)?;
            let none = vec![None; contracts.len()];
            (contracts, none)
        }
    };
    let lines: Vec<String> = (contracts.iter().zip(&claims))
        .map(|(c, claims)| match claims {
            Some(sat) => format!("{}  claims {} now", contract_line(c), crate::say::sat(*sat)),
            None => contract_line(c),
        })
        .collect();
    let values: serde_json::Value = (contracts.iter().zip(&claims))
        .map(|(c, claims)| {
            let mut value = contract_json(c);
            value["claims"] = json!(claims);
            value
        })
        .collect();
    show(json, values, lines.join("\n"));
    Ok(())
}

/// The hubs the wallet's codes name, preferred first
/// ([`holder::code_hubs`]): its contracts judged live at the highest tip
/// its hubs last said.
pub fn code_hubs(wallet: &Wallet<Http>, path: &Path) -> anyhow::Result<Vec<String>> {
    let hubs = wallet.hubs()?;
    let tips = hubs.iter().filter_map(|(_, info)| info.locks.as_ref());
    let tip = tips.map(|l| l.height).max().unwrap_or(0);
    holder::code_hubs(wallet, path, tip)
}

/// What is not protected at a hub: `held` there, of which its live
/// contracts cover `covered`.
/// In whole sats.
pub struct Unprotected {
    pub hub: String,
    pub held: u64,
    pub covered: u64,
}

impl Unprotected {
    pub fn missing(&self) -> u64 {
        self.held.saturating_sub(self.covered)
    }
}

/// Her reserves held in the contracts kept by the wallet at `path`, in
/// sat: hers, not to spend until each ends. Judged at the highest tip its
/// hubs last said, from when a contract's funding is buried, never driving
/// them.
pub fn in_reserve(wallet: &Wallet<Http>, path: &Path) -> anyhow::Result<u64> {
    let contracts = holder::list(path)?;
    if contracts.is_empty() {
        return Ok(0);
    }
    holder::reserved(path, &contracts, hub_tip(wallet)?, &[])
}

/// The highest tip the wallet's hubs last said: 0 if none did.
pub fn hub_tip(wallet: &Wallet<Http>) -> anyhow::Result<u32> {
    Ok((wallet.hubs()?.iter())
        .filter_map(|(_, info)| info.locks.as_ref().map(|l| l.height))
        .max()
        .unwrap_or(0))
}

/// The hubs holding more than their live contracts cover, by at least the
/// least a contract there protects: worth protecting or cashing part out.
/// Judged at the tip each hub last said, read from the contracts kept by
/// the wallet at `path`, never driving them.
pub fn unprotected(wallet: &Wallet<Http>, path: &Path) -> anyhow::Result<Vec<Unprotected>> {
    let contracts = holder::list(path)?;
    let mut found = Vec::new();
    for (url, info) in wallet.hubs()? {
        let Some(terms) = &info.contracts else {
            continue;
        };
        let smallest = u64::from(terms.range.min_cap);
        // In whole sats, as a contract claims them.
        let held = (wallet.balance()?.iter())
            .filter(|b| b.hub == url)
            .map(|b| b.available + b.pending)
            .sum::<licash_wallet::Msat>()
            .sat_floor();
        let tip = info.locks.as_ref().map_or(0, |l| l.height);
        let urls = wallet.hub_urls(&url)?;
        let here: Vec<Contract> = contracts.iter().filter(|c| c.at(&urls)).cloned().collect();
        let covered: u64 = holder::coverage(wallet, path, &here, tip)?.values().sum();
        let one = Unprotected {
            hub: url,
            held,
            covered: covered.min(held),
        };
        if one.missing() >= smallest {
            found.push(one);
        }
    }
    Ok(found)
}

fn state(c: &Contract) -> String {
    if let Some(fold) = c.folded {
        return format!("closed early ({fold})");
    }
    let state = match (&c.abandoned, c.fate) {
        (Some(why), _) => format!("given up ({why})"),
        (None, Some(fate)) => format!("{fate:?}").to_lowercase(),
        (None, None) => format!("opening ({:?})", c.phase).to_lowercase(),
    };
    match c.risc_zero {
        true => format!("{state}, {RISC_ZERO}"),
        false => state,
    }
}

/// What a contract opened under RISC Zero is to this release.
const RISC_ZERO: &str =
    "opened under RISC Zero, which this release does not recover: use the release before";

fn contract_line(c: &Contract) -> String {
    let mock = if c.mock {
        "  MOCK, protects nothing"
    } else {
        ""
    };
    format!(
        "{}  {}  {}  covers {}  until block {}  closes at block {}  deposit {}  price {}{share}{funded}{mock}",
        licash_contracts::hex_id(&c.id),
        c.hub,
        state(c),
        crate::say::sat(u64::from(c.cap)),
        c.assert_height,
        c.close_height,
        crate::say::sat(c.value),
        crate::say::sat(c.price),
        share = crate::say::share(c.price, u64::from(c.cap))
            .map(|s| format!(" ({s} of what it covers)"))
            .unwrap_or_default(),
        funded = match (c.funded, c.funded_received) {
            (0, _) => String::new(),
            (f, true) => format!("  funded {} (notes received)", crate::say::sat(f)),
            (f, false) => format!("  funded {} (notes owed)", crate::say::sat(f)),
        },
    )
}

fn contract_json(c: &Contract) -> serde_json::Value {
    json!({
        "id": licash_contracts::hex_id(&c.id),
        "hub": c.hub,
        "state": state(c),
        "phase": format!("{:?}", c.phase).to_lowercase(),
        "fate": c.fate.map(|f| format!("{f:?}").to_lowercase()),
        "mock": c.mock,
        "cap": c.cap,
        "assert_height": c.assert_height,
        "close_height": c.close_height,
        "deposit": c.deposit.to_string(),
        "value": c.value,
        "price": c.price,
        "funded": c.funded,
        "funded_received": c.funded_received,
        "risc_zero": c.risc_zero,
        "funding": c.funding.map(|t| t.to_string()),
        "abandoned": c.abandoned,
        "folded": c.folded.map(|t| t.to_string()),
        "created_at": c.created_at,
    })
}

/// The contract of the wallet's whose id is or starts with `id`, in hex.
fn contract_id(path: &Path, id: &str) -> anyhow::Result<[u8; 32]> {
    let id = id.to_lowercase();
    let mut found = holder::list(path)?
        .into_iter()
        .map(|c| c.id)
        .filter(|c| licash_contracts::hex_id(c).starts_with(&id));
    let one = found.next().with_context(|| format!("no contract {id}"))?;
    anyhow::ensure!(found.next().is_none(), "more than one contract starts {id}");
    Ok(one)
}

/// Force contract `id` closed, its hub silent: the wallet's notes at the
/// hub claimed on Bitcoin, paid back on Bitcoin once the hub's window
/// passed, its fees at `fee_rate` sat/vB [default: the chain's estimate].
pub async fn force_close(
    wallet: &Wallet<Http>,
    path: &Path,
    chain: Option<&str>,
    id: &str,
    options: (Option<u64>, bool),
    trial: recovery::Trial,
    json: bool,
) -> anyhow::Result<()> {
    let (fee_rate, confirm_unused) = options;
    let chain = node(chain)?;
    let id = contract_id(path, id)?;
    if confirm_unused {
        recovery::confirm_unused(path, &id)?;
    }
    let rate = crate::onchain::rate(&chain.0, fee_rate).await?;
    let forcing = recovery::recoveries(path)?.iter().all(|r| r.id != id);
    if forcing {
        let tip = chain.height().await.map_err(|e| anyhow::anyhow!(e))?;
        let (suite, bound) = recovery::challenge_bound_of(wallet, path, &id, tip);
        if let Some(need) = recovery::challenge_shortfall(wallet, path, suite, rate, bound)? {
            eprintln!(
                "warning: no coin of {} sat on Bitcoin besides the others to set aside for a \
                 challenge's fee: should the hub prove falsely, a challenge pays what the \
                 coins hold, and may come too late",
                need.to_sat()
            );
        }
    }
    let forced = recovery::force_close_with(wallet, &chain, path, &id, rate, trial).await?;
    // Told after it is done, and only if it can be: a warning, no refusal.
    let exit_margin = holder::exit::consent(path)
        .ok()
        .flatten()
        .map_or(0, |c| c.exit_margin);
    let margin = recovery::request_margin(wallet, &chain, path, &id, exit_margin)
        .await
        .map_err(|e| eprintln!("warning: no request deadline to tell: {e:#}"))
        .ok();
    let mut value = recovery_json(&forced);
    let mut text = recovery_text(&forced);
    if let Some(margin) = margin {
        value["request_deadline"] = margin.deadline.into();
        value["request_blocks_left"] = margin.left.into();
        value["safe_margin_ends"] = margin.safe_by.into();
        value["past_safe_margin"] = margin.past.into();
        for line in margin_lines(&margin) {
            text.push('\n');
            text.push_str(&line);
        }
    }
    show(json, value, text);
    Ok(())
}

/// What a forced close is told of its time: the block its request must
/// confirm by, and, past her margin, a warning that it may not.
fn margin_lines(margin: &safety::RequestMargin) -> Vec<String> {
    let (by, left) = (margin.deadline, margin.left);
    let blocks = if left == 1 { "block" } else { "blocks" };
    let mut lines = vec![format!(
        "Its request must confirm by block {by} ({left} {blocks} left)."
    )];
    if margin.past {
        let at = margin
            .safe_by
            .map_or_else(String::new, |by| format!(" (block {by})"));
        lines.push(format!(
            "Past the safe margin{at}: it may not confirm in time; raise the fee if asked."
        ));
    }
    lines
}

/// Close contract `id` early with its hub, cooperatively: the wallet's
/// notes there, its cap at most, and its reserve back on Bitcoin in the
/// hub's fold, the protection over.
pub async fn close(
    wallet: &Wallet<Http>,
    path: &Path,
    chain: Option<&str>,
    (id, confirm_unused): (&str, bool),
    json: bool,
) -> anyhow::Result<()> {
    let chain = node(chain)?;
    let id = contract_id(path, id)?;
    if confirm_unused {
        recovery::confirm_unused(path, &id)?;
    }
    let txid = licash_contracts::holder::close(wallet, &chain, path, &id).await?;
    let hex = licash_contracts::hex_id(&id);
    let mut value = json!({"id": hex, "fold": txid.to_string()});
    let mut text = format!("{hex}  closed early by {txid}");
    match closed_preview(wallet, path, &chain, &id).await {
        Ok(done) => {
            let kept = Msat::from_msat(done.kept_msat);
            value["claimed"] = done.claim.into();
            value["kept_msat"] = done.kept_msat.into();
            text.push_str(&format!(
                "\nClaims {} of your notes; {} stays yours at the hub.",
                crate::say::sat(done.claim),
                crate::say::sat(kept)
            ));
        }
        Err(e) => eprintln!("warning: no claim to tell: {e:#}"),
    }
    show(json, value, text);
    Ok(())
}

/// What the close of `id` just signed claimed and left at the hub.
async fn closed_preview(
    wallet: &Wallet<Http>,
    path: &Path,
    chain: &Node,
    id: &[u8; 32],
) -> anyhow::Result<holder::ClosePreview> {
    let tip = chain.height().await.map_err(|e| anyhow::anyhow!(e))?;
    holder::close_preview(wallet, path, id, tip)
}

/// Tell `wallet` the height of `chain`, and the chain to check their
/// checkpoints against, which its protected locks' preimages are revealed
/// against ([`Wallet::saw_tip`], [`holder::activation::see_chain`]).
pub async fn saw_tip(wallet: &Wallet<Http>, chain: &str) -> anyhow::Result<()> {
    let node = node(Some(chain))?;
    let tip = node.height().await;
    wallet.saw_tip(tip.map_err(|e| anyhow::anyhow!(e))?);
    holder::activation::see_chain(wallet, node);
    Ok(())
}

/// The contracts the wallet forced closed: with --chain, each carried on
/// as far as the chain lets it, the payouts followed and the wallet's
/// coins looked for first, and the coins they need for their fees paid out
/// of notes to the wallet's own address, through a provider found through
/// `route` ([`recovery::fee_needs`]).
pub async fn recoveries(
    wallet: &Wallet<Http>,
    path: &Path,
    (chain, route): (Option<&str>, &licash_nostr::Route),
    fee_rate: Option<u64>,
    json: bool,
) -> anyhow::Result<()> {
    let mut paying = Vec::new();
    let all = match chain {
        Some(_) => {
            let chain = node(chain)?;
            let rate = crate::onchain::rate(&chain.0, fee_rate).await?;
            if recovery::recoveries(path)?.iter().any(|r| !r.stage.over()) {
                paying = fund(wallet, path, &chain, route, rate).await;
            }
            recovery::advance(wallet, &chain, path, rate).await?
        }
        None => recovery::recoveries(path)?,
    };
    let mut lines: Vec<String> = all.iter().map(recovery_text).collect();
    lines.extend(paying);
    show(
        json,
        all.iter().map(recovery_json).collect(),
        lines.join("\n"),
    );
    Ok(())
}

/// Follow the payouts and look for the wallet's coins, then pay out of
/// notes each coin the forced closes need for their fees: what is paid
/// out, as lines to show. Nothing here holds the recoveries up.
async fn fund(
    wallet: &Wallet<Http>,
    path: &Path,
    chain: &Node,
    route: &licash_nostr::Route,
    rate: bitcoin::FeeRate,
) -> Vec<String> {
    if let Err(e) = crate::payout::follow_all(wallet, &chain.0).await {
        tracing::warn!("payouts not followed: {e:#}");
    }
    if let Err(e) = crate::onchain::catch_up(wallet, &chain.0, None).await {
        tracing::warn!("coins not looked for: {e:#}");
    }
    let needs = match recovery::fee_needs(wallet, chain, path, rate).await {
        Ok(needs) => needs,
        Err(e) => {
            tracing::warn!("forced closes' fees not looked at: {e:#}");
            return Vec::new();
        }
    };
    let mut lines = Vec::new();
    for need in needs {
        let id = licash_contracts::hex_id(&need.id);
        let amount = need.amount.to_sat();
        // Recorded as awaited before it is made: one made is never asked
        // for again.
        let record = |hash: &str| recovery::expect_fee(path, &need.id, need.purpose, hash);
        match crate::payout::for_fees(wallet, route, amount, rate, record).await {
            Ok(payout) => {
                lines.push(format!(
                    "{}  fees: {} paid out of notes to the wallet by payout {}",
                    id,
                    crate::say::sat(payout.amount),
                    payout.hash
                ));
            }
            Err(e) => eprintln!(
                "warning: {}: no payout of {} for its fees ({}): its coins pay as they can",
                id,
                crate::say::sat(amount),
                licash_api::text::terminal(&format!("{e:#}"))
            ),
        }
    }
    lines
}

/// Give up forcing contract `id` closed, the wallet's notes back to it:
/// only before its request is signed.
pub fn give_up(wallet: &Wallet<Http>, path: &Path, id: &str) -> anyhow::Result<()> {
    let id = contract_id(path, id)?;
    recovery::give_up(wallet, path, &id)
}

pub fn allow_publication_fee(path: &Path, id: &str, sats: u64) -> anyhow::Result<()> {
    let id = contract_id(path, id)?;
    recovery::allow_publication_fee(path, &id, sats)
}

/// The recovery's line, and under it its steps, one a line.
fn recovery_text(r: &Recovery) -> String {
    let mut text = recovery_line(r);
    for step in step_lines(&r.steps, r.proved) {
        text.push('\n');
        text.push_str(&step);
    }
    text
}

/// What a step is called: the hub's fold reads `Closing` until it is done.
fn step_title(step: &Step) -> &'static str {
    if step.kind == StepKind::Fold && step.mark != Mark::Done {
        return "Closing with the hub";
    }
    match step.kind {
        StepKind::Claimed => "Claimed",
        StepKind::Request => "Request",
        StepKind::Publication => "Claim filed",
        StepKind::AnswerWindow => "Hub's time to answer",
        StepKind::Answer => "Hub's answer",
        StepKind::Contest => "Your contest",
        StepKind::Proof => "Hub's proof",
        StepKind::BadProof => "Hub's proof does not check",
        StepKind::Challenge => "Your challenge",
        StepKind::Payback => "Payback",
        StepKind::Payout => "Payout",
        StepKind::Sweep => "Back onchain",
        StepKind::Fold => "Closed with the hub",
        StepKind::Lost => "Lost",
    }
}

/// What a step says besides its title: its amount, the block it is in or
/// is expected by, its transaction in full (to copy), each when known.
fn step_details(step: &Step, proved: bool) -> Vec<String> {
    let mut out = Vec::new();
    match (step.kind, step.amount) {
        (StepKind::Claimed, Some(n)) => out.push(format!("{n} sat out of your balance")),
        (StepKind::Answer, Some(n)) => out.push(format!("says {n} sat is owed")),
        (StepKind::Sweep | StepKind::Fold, Some(n)) => out.push(format!("{n} sat")),
        _ => {}
    }
    if step.kind == StepKind::Proof && step.mark == Mark::Done && proved {
        out.push("checks".into());
    }
    if step.kind == StepKind::Lost {
        out.push("its bitcoin went elsewhere".into());
    }
    // A step now may be in a block already, the one it waits on after it.
    out.extend(step.height.map(|h| format!("in block {h}")));
    out.extend(step.by.map(|b| format!("by block {b}")));
    out.extend(step.txid.map(|t| t.to_string()));
    out
}

/// A recovery's steps as lines: a mark, the title in a column, then what
/// it says. None for none.
fn step_lines(steps: &[Step], proved: bool) -> Vec<String> {
    let width = steps.iter().map(|s| step_title(s).len()).max().unwrap_or(0) + 2;
    steps
        .iter()
        .map(|s| {
            let mark = match s.mark {
                Mark::Done => "[x]",
                Mark::Now => "[>]",
                Mark::Next => "[ ]",
            };
            let title = step_title(s);
            let details = step_details(s, proved);
            match details.is_empty() {
                true => format!("  {mark} {title}"),
                false => format!("  {mark} {title:width$}{}", details.join("  ")),
            }
        })
        .collect()
}

fn recovery_line(r: &Recovery) -> String {
    let mut line = format!(
        "{}  {}  claims {} sat in {} notes",
        licash_contracts::hex_id(&r.id),
        r.stage.as_str(),
        r.claimed,
        r.notes,
    );
    if let Some(at) = r.next_at {
        line.push_str(&format!("  next step at block {at}"));
    }
    if r.stage == recovery::Stage::Answered {
        let by = r
            .deadline
            .map_or_else(String::new, |d| format!(" by block {d}"));
        let owed = r
            .corrected
            .map_or_else(String::new, |c| format!(" {c} sat owed,"));
        line.push_str(&format!("  the hub says{owed} to prove{by}"));
    } else if let Some(c) = r.corrected {
        // What its response said, once past it: what she was paid on.
        line.push_str(&format!("  the hub said {c} sat owed"));
    }
    if let Some(got) = r.received {
        line.push_str(&format!("  {got} sat received"));
    }
    if let Some(error) = &r.error {
        line.push_str(&format!("  ({error})"));
    }
    line
}

fn recovery_json(r: &Recovery) -> serde_json::Value {
    let txid = |t: Option<bitcoin::Txid>| t.map(|t| t.to_string());
    json!({
        "id": licash_contracts::hex_id(&r.id),
        "stage": r.stage.as_str(),
        "irrevocable": r.irrevocable,
        "claimed": r.claimed,
        "corrected": r.corrected,
        "received": r.received,
        "notes": r.notes,
        "request": txid(r.request),
        "publication": txid(r.publication),
        "requested_at": r.requested_at,
        "timeout": txid(r.timeout),
        "timed_out_at": r.timed_out_at,
        "sweep": txid(r.sweep),
        "swept_at": r.swept_at,
        "next_at": r.next_at,
        "error": r.error,
        "response": txid(r.response),
        "deadline": r.deadline,
        "proved": r.proved,
        "assertion": txid(r.assertion),
        "asserted_at": r.asserted_at,
        "challenge": txid(r.challenge),
        "payout": txid(r.payout),
        "paid_at": r.paid_at,
        "publish_by": r.publish_by,
        "steps": r.steps.iter().map(step_json).collect::<Vec<_>>(),
    })
}

fn step_json(s: &Step) -> serde_json::Value {
    let kind = format!("{:?}", s.kind);
    let mark = format!("{:?}", s.mark);
    json!({
        "kind": snake(&kind),
        "mark": snake(&mark),
        "txid": s.txid.map(|t| t.to_string()),
        "height": s.height,
        "by": s.by,
        "amount": s.amount,
    })
}

/// `BadProof` as `bad_proof`.
fn snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use licash::spend::ChainProfile;

    fn offered() -> licash_api::Contracts {
        licash_api::Contracts {
            mock: true,
            range: range(),
            funds: None,
            full: false,
            windows: None,
        }
    }

    fn range() -> licash_api::ContractRange {
        licash_api::ContractRange {
            min_cap: 131_071,
            max_cap: 1_048_575,
            min_blocks: 300,
            max_blocks: 52_560,
            per_coin: 4,
            reserve: 20_000,
            fee: 3_000,
            ppm_year: 20_000,
            ppm_year_funded: 5_000,
            year_blocks: licash_api::YEAR_BLOCKS,
            own_setup_fee: None,
            own_setup_bls12_381: false,
        }
    }

    /// A hub's range priced past what a u64 holds: shown at the most,
    /// never overflowed.
    #[test]
    fn a_forced_close_says_when_its_request_must_confirm_and_warns_past_the_margin() {
        let before = safety::Safety::new(10_000, 12, 2_016, 6, 144, None).request_margin(7_000);
        assert_eq!(
            margin_lines(&before),
            ["Its request must confirm by block 10000 (3000 blocks left)."]
        );
        let after = safety::Safety::new(10_000, 12, 2_016, 6, 144, None).request_margin(9_999);
        assert_eq!(
            margin_lines(&after),
            [
                "Its request must confirm by block 10000 (1 block left).",
                "Past the safe margin (block 7966): it may not confirm in time; raise the fee if asked."
            ]
        );
        let short = safety::Safety::new(100, 12, 2_016, 6, 144, None).request_margin(0);
        assert_eq!(
            margin_lines(&short)[1],
            "Past the safe margin: it may not confirm in time; raise the fee if asked."
        );
    }

    #[test]
    fn a_contract_opened_under_risc_zero_says_which_release_recovers_it() {
        let mut c = Contract {
            id: [1; 32],
            hub: "http://hub.example".into(),
            phase: licash_contracts::holder::Phase::Funded,
            mock: false,
            deposit: bitcoin::OutPoint::null(),
            value: 60_000,
            price: 23_000,
            cap: 4_096,
            assert_height: 360,
            close_height: 500,
            since: 200,
            funding: None,
            fate: Some(licash_contracts::holder::Fate::Live),
            abandoned: None,
            created_at: 0,
            folded: None,
            funded: 0,
            funded_received: false,
            risc_zero: false,
            forced: false,
        };
        assert_eq!(state(&c), "live");
        c.risc_zero = true;
        assert_eq!(state(&c), format!("live, {RISC_ZERO}"));
        assert_eq!(contract_json(&c)["risc_zero"], true);
    }

    #[test]
    fn terms_priced_past_a_u64_are_shown_at_the_most() {
        let mut offered = offered();
        offered.range.reserve = u64::MAX;
        let t = Terms::of("hub", &offered, Some(262_143), Some(52_560), 62_143).unwrap();
        assert_eq!(t.json()["pays"], u64::MAX);
        assert!(t.lines(144).contains("paid"));
    }

    #[test]
    fn a_co_funded_contract_is_itemized_its_interest_on_each_part() {
        let t = Terms::of("hub", &offered(), Some(262_143), Some(52_560), 62_143).unwrap();
        // 2% of the hub's 200 000 and 0.5% of her 62 143, over a year.
        let value = t.json();
        assert_eq!(value["opening_fee"], 3_000);
        assert_eq!(value["interest"], 4_000);
        assert_eq!(value["interest_funded"], 310);
        assert_eq!(value["fee"], 7_310);
        assert_eq!(value["price"], 27_310);
        assert_eq!(value["pays"], 27_310 + 62_143);
        let lines = t.lines(144);
        for said in [
            "covers       262,143 sat, 200,000 funded by the hub, 62,143 by you",
            "opening fee  3,000 sat",
            "interest     4,000 sat, 2% a year on the hub's 200,000",
            "interest     310 sat, 0.5% a year on your 62,143",
            "reserve      20,000 sat, returned as it closes",
            "price        27,310 sat: fee 7,310 sat",
            "your part    62,143 sat",
            "paid         89,453 sat from your coin",
        ] {
            assert!(lines.contains(said), "{said} not in\n{lines}");
        }
    }

    #[test]
    fn a_contract_with_no_reserve_says_her_coins_pay_a_forced_close_not_a_reserve_returned() {
        let mut slim = offered();
        slim.range.reserve = 0;
        let t = Terms::of("hub", &slim, Some(262_143), Some(52_560), 62_143).unwrap();
        let lines = t.lines(144);
        assert!(
            lines.contains("reserve      none: a forced close is paid from your coins on Bitcoin"),
            "{lines}"
        );
        assert!(!lines.contains("returned as it closes"), "{lines}");
        assert_eq!(t.json()["reserve"], 0);
    }

    #[test]
    fn more_funded_than_the_least_contract_holds_is_refused() {
        let over = Terms::of("hub", &offered(), None, None, 131_072);
        let e = over.err().expect("refused").to_string();
        assert!(e.contains("more than the contract's"), "{e}");
    }

    #[test]
    fn a_hub_with_no_room_is_said_before_a_coin_is_sent() {
        // Saying nothing of it, as hubs before any did, or with room: no line.
        assert_eq!(room(&offered()), ("open", None));
        let full = licash_api::Contracts {
            full: true,
            ..offered()
        };
        let (word, why) = room(&full);
        assert_eq!(word, "full");
        assert!(why.unwrap().contains("another hub"));
        let short = licash_api::Contracts {
            funds: Some(511),
            ..offered()
        };
        let (word, why) = room(&short);
        assert_eq!(word, "unfunded");
        assert!(why.unwrap().contains("you fund whole"));
        let funded = licash_api::Contracts {
            funds: Some(512),
            ..offered()
        };
        assert_eq!(room(&funded), ("open", None));
    }

    /// A recovery's windows, as the hub chose them, are said in blocks and
    /// days before a coin is sent.
    #[test]
    fn a_recoverys_windows_are_said_before_a_coin_is_sent() {
        let windows = licash_api::ContractWindows {
            response: 432,
            contest: 144,
            assert: 432,
            challenge: 288,
            answer: 1_008,
        };
        let line = exit_line(&windows, 144);
        assert!(line.contains("2,304 blocks"), "{line}");
        assert!(line.contains("about 16 days"), "{line}");
        assert!(line.contains("432 to respond"), "{line}");
        assert!(line.contains("1008 to answer"), "{line}");
    }

    #[test]
    fn the_least_cap_over_half_a_year_is_priced_unless_chosen() {
        let least = Terms::of("hub", &offered(), None, None, 0).unwrap();
        assert_eq!((least.cap, least.blocks), (131_071, 26_280));
        assert_eq!(least.price, range().price(131_071, 26_280, 0));
        // Clamped to the hub's range: a hub that closes none so late.
        let short = licash_api::Contracts {
            range: licash_api::ContractRange {
                max_blocks: 4_000,
                ..range()
            },
            ..offered()
        };
        let short = Terms::of("hub", &short, None, None, 0).unwrap();
        assert_eq!(short.blocks, 4_000);
        let longer = Terms::of("hub", &offered(), None, Some(1_000), 0).unwrap();
        assert_eq!((longer.cap, longer.blocks), (131_071, 1_000));
        let any = Terms::of("hub", &offered(), Some(200_000), Some(300), 0);
        assert_eq!(any.unwrap().cap, 200_000);
        // A rest of under 512 sat past 2^17 - 1: the next cap up said.
        let odd = Terms::of("hub", &offered(), Some(131_100), Some(300), 0);
        let odd = format!("{:#}", odd.err().unwrap());
        assert!(
            odd.contains("131,071 to 1,048,575 sat, such as 131,583"),
            "{odd}"
        );
        let over = Terms::of("hub", &offered(), Some(131_071), None, 131_072);
        assert!(over.is_err());
    }

    #[test]
    fn a_contracts_length_is_told_in_the_days_of_its_network() {
        let t = Terms::of("hub", &offered(), Some(131_071), Some(5_760), 0).unwrap();
        let (bitcoin, mutinynet) = (ChainProfile::Core30Signet, ChainProfile::Mutinynet);
        assert!(t
            .lines(bitcoin.blocks_a_day())
            .contains("5,760 blocks (about 40 days)"));
        assert!(t
            .lines(mutinynet.blocks_a_day())
            .contains("5,760 blocks (about 2 days)"));
    }

    fn recovered(stage: recovery::Stage) -> Recovery {
        Recovery {
            id: [0x9e; 32],
            stage,
            irrevocable: true,
            claimed: 87_035,
            corrected: Some(38_912),
            received: (stage == recovery::Stage::Done).then_some(37_849),
            notes: 27,
            request: None,
            publication: None,
            requested_at: None,
            timeout: None,
            timed_out_at: None,
            sweep: None,
            swept_at: None,
            next_at: None,
            error: None,
            response: None,
            deadline: Some(3_618_380),
            proved: false,
            assertion: None,
            asserted_at: None,
            challenge: None,
            payout: None,
            paid_at: None,
            fold: None,
            folded_at: None,
            fee_capped: false,
            publish_by: None,
            steps: vec![],
        }
    }

    #[test]
    fn the_json_of_a_recovery_has_the_last_block_its_claim_is_safe_in() {
        let mut r = recovered(recovery::Stage::Published);
        assert_eq!(recovery_json(&r)["publish_by"], json!(null));
        r.publish_by = Some(105);
        assert_eq!(recovery_json(&r)["publish_by"], json!(105));
    }

    /// A recovery the hub's response settled shows what the response said
    /// was owed and what she received, not only what she claimed: paid
    /// less than her claim, a stale one, it was once read as paid it all.
    #[test]
    fn a_settled_recovery_shows_what_was_owed_and_received() {
        let answered = recovery_line(&recovered(recovery::Stage::Answered));
        assert!(answered.contains("the hub says 38912 sat owed, to prove by block 3618380"));
        assert!(!answered.contains("received"), "{answered}");
        let done = recovered(recovery::Stage::Done);
        let line = recovery_line(&done);
        assert!(line.contains("claims 87035 sat in 27 notes"), "{line}");
        assert!(
            line.contains("the hub said 38912 sat owed  37849 sat received"),
            "{line}"
        );
        let json = recovery_json(&done);
        assert_eq!(
            (json["corrected"].as_u64(), json["received"].as_u64()),
            (Some(38_912), Some(37_849))
        );
    }

    fn txid(byte: u8) -> bitcoin::Txid {
        format!("{byte:02x}").repeat(32).parse().unwrap()
    }

    fn step(kind: StepKind, mark: Mark) -> Step {
        Step {
            kind,
            mark,
            txid: None,
            height: None,
            by: None,
            amount: None,
        }
    }

    /// A recovery that went to the hub's answer and waits on the rest.
    fn answered_steps() -> Vec<Step> {
        let at = |kind, mark, byte, height| Step {
            txid: Some(txid(byte)),
            height,
            ..step(kind, mark)
        };
        vec![
            Step {
                amount: Some(12_000),
                ..step(StepKind::Claimed, Mark::Done)
            },
            at(StepKind::Request, Mark::Done, 0xa1, Some(812_345)),
            at(StepKind::Publication, Mark::Done, 0xa2, Some(812_346)),
            Step {
                amount: Some(9_000),
                ..at(StepKind::Answer, Mark::Now, 0xa3, Some(812_350))
            },
            Step {
                by: Some(812_900),
                ..step(StepKind::Sweep, Mark::Next)
            },
        ]
    }

    #[test]
    fn the_steps_of_a_recovery_are_listed_under_its_line_with_every_mark() {
        let mut r = recovered(recovery::Stage::Answered);
        r.steps = answered_steps();
        let text = recovery_text(&r);
        let want = [
            format!("{}  answered  claims 87035 sat in 27 notes  the hub says 38912 sat owed, to prove by block 3618380", "9e".repeat(32)),
            "  [x] Claimed       12000 sat out of your balance".to_string(),
            format!("  [x] Request       in block 812345  {}", "a1".repeat(32)),
            format!("  [x] Claim filed   in block 812346  {}", "a2".repeat(32)),
            format!("  [>] Hub's answer  says 9000 sat is owed  in block 812350  {}", "a3".repeat(32)),
            "  [ ] Back onchain  by block 812900".to_string(),
        ]
        .join("\n");
        assert_eq!(text, want);
    }

    #[test]
    fn no_steps_print_nothing_besides_the_line() {
        let r = recovered(recovery::Stage::Answered);
        assert!(r.steps.is_empty());
        assert_eq!(recovery_text(&r), recovery_line(&r));
        assert!(!recovery_text(&r).contains('\n'));
        assert!(recovery_line(&r).starts_with(&format!("{}  ", "9e".repeat(32))));
    }

    #[test]
    fn a_step_says_what_it_is_in_its_own_words() {
        let line = |s: Step, proved| step_lines(&[s], proved).remove(0);
        let done = |kind| step(kind, Mark::Done);
        let proof = done(StepKind::Proof);
        assert_eq!(line(proof.clone(), true), "  [x] Hub's proof  checks");
        assert_eq!(line(proof, false), "  [x] Hub's proof");
        let bad = done(StepKind::BadProof);
        assert_eq!(line(bad, false), "  [x] Hub's proof does not check");
        let lost = done(StepKind::Lost);
        assert_eq!(line(lost, false), "  [x] Lost  its bitcoin went elsewhere");
        let fold = Step {
            amount: Some(5_400),
            ..done(StepKind::Fold)
        };
        assert_eq!(
            line(fold.clone(), false),
            "  [x] Closed with the hub  5400 sat"
        );
        // Going on, it is not closed yet.
        let closing = Step {
            mark: Mark::Now,
            ..fold
        };
        assert_eq!(line(closing, false), "  [>] Closing with the hub  5400 sat");
        let window = Step {
            by: Some(150),
            ..step(StepKind::AnswerWindow, Mark::Now)
        };
        assert_eq!(
            line(window, false),
            "  [>] Hub's time to answer  by block 150"
        );
        // In a block already, and the one it is expected by.
        let both = Step {
            height: Some(7),
            by: Some(9),
            ..step(StepKind::Payback, Mark::Now)
        };
        assert_eq!(line(both, false), "  [>] Payback  in block 7  by block 9");
        let in_block = Step {
            height: Some(7),
            ..done(StepKind::Payback)
        };
        assert_eq!(line(in_block, false), "  [x] Payback  in block 7");
        for (kind, title) in [
            (StepKind::Contest, "Your contest"),
            (StepKind::Challenge, "Your challenge"),
            (StepKind::Payout, "Payout"),
            (StepKind::Sweep, "Back onchain"),
        ] {
            assert_eq!(
                line(step(kind, Mark::Next), false),
                format!("  [ ] {title}")
            );
        }
    }

    #[test]
    fn titles_line_up_in_a_column_of_the_longest() {
        let steps = [
            Step {
                height: Some(1),
                ..step(StepKind::Request, Mark::Done)
            },
            Step {
                height: Some(2),
                ..step(StepKind::BadProof, Mark::Done)
            },
        ];
        let lines = step_lines(&steps, false);
        assert_eq!(lines[0], "  [x] Request                     in block 1");
        assert_eq!(lines[1], "  [x] Hub's proof does not check  in block 2");
        let column = |l: &str| l.find("in block").unwrap();
        assert_eq!(column(&lines[0]), column(&lines[1]));
    }

    #[test]
    fn the_json_of_a_recovery_has_its_steps() {
        let mut r = recovered(recovery::Stage::Answered);
        assert_eq!(recovery_json(&r)["steps"], json!([]));
        r.steps = answered_steps();
        r.steps.push(step(StepKind::BadProof, Mark::Next));
        let steps = recovery_json(&r)["steps"].clone();
        assert_eq!(
            steps[0],
            json!({"kind": "claimed", "mark": "done", "txid": null,
                   "height": null, "by": null, "amount": 12_000})
        );
        assert_eq!(
            steps[3],
            json!({"kind": "answer", "mark": "now", "txid": "a3".repeat(32),
                   "height": 812_350, "by": null, "amount": 9_000})
        );
        assert_eq!(
            steps[4],
            json!({"kind": "sweep", "mark": "next", "txid": null,
                   "height": null, "by": 812_900, "amount": null})
        );
        assert_eq!(steps[5]["kind"], "bad_proof");
        assert_eq!(steps[1]["kind"], "request");
        assert_eq!(steps[2]["kind"], "publication");
    }

    #[test]
    fn a_contract_is_listed_by_its_full_id() {
        let c = Contract {
            id: [0x3f; 32],
            hub: "http://hub.example".into(),
            phase: licash_contracts::holder::Phase::Funded,
            mock: false,
            deposit: bitcoin::OutPoint::null(),
            value: 60_000,
            price: 23_000,
            cap: 4_096,
            assert_height: 360,
            close_height: 500,
            since: 200,
            funding: None,
            fate: Some(licash_contracts::holder::Fate::Live),
            abandoned: None,
            created_at: 0,
            folded: None,
            funded: 0,
            funded_received: false,
            risc_zero: false,
            forced: false,
        };
        let line = contract_line(&c);
        assert!(line.starts_with(&format!("{}  http://hub.example", "3f".repeat(32))));
    }

    #[test]
    fn an_opening_says_it_prepares_then_what_it_uploaded_and_how_fast() {
        let at = |bytes, expected| holder::Traffic {
            bytes,
            since: Instant::now(),
            expected,
        };
        assert_eq!(progress_line(None, None, None), None);
        let preparing = progress_line(Some(Duration::from_secs(125)), Some(at(9, None)), None);
        assert_eq!(preparing.unwrap(), "preparing, 2:05");
        assert_eq!(
            progress_line(None, Some(at(40_000, None)), None).unwrap(),
            "opening: 0.0 MB exchanged with the hub"
        );
        // Its upload just began: no speed yet.
        let began = progress_line(None, Some(at(1_000_000, Some(251_000_000))), None);
        assert_eq!(began.unwrap(), "uploading: 1.0 MB of about 251.0 MB");
        // 50 MB in 100 s since 1 MB: 500 kB/s, 4,000 kbps, 400 s left.
        let going = Some(at(51_000_000, Some(251_000_000)));
        assert_eq!(
            progress_line(None, going, Some((Duration::from_secs(100), 1_000_000))).unwrap(),
            "uploading: 51.0 MB of about 251.0 MB, 4000 kbps, about 6:40 left"
        );
        // More sent than expected: about all of it, nothing left to say.
        let past = Some(at(260_000_000, Some(251_000_000)));
        assert_eq!(
            progress_line(None, past, Some((Duration::from_secs(10), 250_000_000))).unwrap(),
            "uploading: 260.0 MB of about 260.0 MB, 8000 kbps"
        );
    }
}
