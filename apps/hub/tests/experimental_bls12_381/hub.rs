//! The hub service in this process on a regtest node, and her side of it,
//! as the hub service's own regtest harness (`tests/contracts.rs`) makes
//! them: duplicated from it, as that is another binary, where the
//! experiment stays off.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use bitcoin::Amount;
use licash::amount::Msat;
use licash::spend::ChainProfile;
use licash_chain_client::Source;
use licash_contracts::holder::{self, Node};
use licash_contracts::hub::{Openings, Witnesses};
use licash_contracts::setup::{routes, Part, Status};
use licash_hub::{Hub, Policy};
use licash_hub_service::{watch, Services};
use licash_transport::Http;
use licash_wallet::Wallet;
use lichen_babe::sp1::Key;
use lichen_babe::Suite;
use lichen_btc::regtest::Regtest;

use crate::mint;

const SUITE: Suite = Suite::Bls12_381;

/// The hub's fee for an opening, in sat.
pub const OPENING_FEE: u64 = 3_000;
/// Its fee for a setup of hers: paid for the check, and again more than
/// [`OPENING_FEE`] by each contract under it.
pub const OWN_SETUP_FEE: u64 = 2_000;

/// A hub service opening contracts under holders' setups on BLS12-381.
pub struct InHub {
    pub url: String,
    pub source: Source,
    pub hub: Arc<Hub>,
    pub openings: Arc<Openings>,
    pub data: PathBuf,
    /// What it told its operator.
    pub alerts: Arc<Mutex<Vec<String>>>,
}

/// The hub of data `data`, its setups as the environment configures them.
pub async fn start(rt: &Regtest, data: &Path) -> Result<InHub> {
    std::fs::create_dir_all(data)?;
    let (seed, db) = (data.join("seed"), data.join("hub.sqlite"));
    Hub::init(&seed, &db)?;
    let hub = Arc::new(Hub::open(&seed, &db, Policy::default())?);
    let url = format!(
        "{}/wallet/harness?cookie={}",
        rt.rpc_url(),
        rt.cookie().display()
    );
    let source: Source = url.parse()?;
    let keyset = hub.info().keysets[0].clone();
    let range = licash_contracts::hub::terms::Range {
        min_cap: licash_contracts::hub::terms::CAP,
        max_cap: 50_000_000,
        max_blocks: 5_000,
        ppm_year: 10_000,
        ppm_year_funded: 0,
    };
    let openings =
        Openings::with_wallet(data, source.clone(), source.clone(), keyset, range).await?;
    openings.witnessed_by(Witnesses::none()).await?;
    openings.charge_opening(OPENING_FEE);
    openings.lend(licash_contracts::hub::terms::Lending {
        per_contract: u32::MAX,
        total: u64::MAX,
    });
    openings.open_own_setups(OWN_SETUP_FEE)?;
    openings.check_own_setups()?;
    licash_hub_service::answer_from(&openings, hub.clone());
    let alerts = Arc::new(Mutex::new(Vec::new()));
    let told = alerts.clone();
    openings.alert_with(Arc::new(move |message: &str| {
        eprintln!("the hub's alert: {message}");
        told.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(message.to_owned())
    }));
    followed(&hub, &source).await?;
    let services = Services {
        contracts: Some(openings.clone()),
        ..Default::default()
    };
    let app = licash_hub_service::router(hub.clone(), services);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(InHub {
        url,
        source,
        hub,
        openings,
        data: data.to_owned(),
        alerts,
    })
}

async fn followed(hub: &Arc<Hub>, source: &Source) -> Result<()> {
    for _ in 0..1_000 {
        if watch::step(hub, source).await? {
            return Ok(());
        }
    }
    bail!("the hub never reached the tip")
}

impl InHub {
    /// Refused once the hub told its operator that a claim gets no response:
    /// why is in what it told.
    pub fn responds(&self) -> Result<()> {
        let alerts = self.alerts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(why) = alerts.iter().find(|a| a.contains("no response")) {
            bail!("the hub withholds a claim: {why}");
        }
        Ok(())
    }

    /// What it told its operator so far, which `responds` no longer heeds.
    pub fn forget_alerts(&self) -> Vec<String> {
        std::mem::take(&mut *self.alerts.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// One note of `amount` to `wallet` there, minted as its issuer.
    pub fn pay(&self, wallet: &Wallet<Http>, amount: Msat) -> Result<()> {
        let payment = mint::pay(
            &self.hub,
            &self.data.join("seed"),
            &self.url,
            &wallet.address(),
            amount,
        );
        wallet.receive(&payment)?;
        Ok(())
    }

    /// Mine until her contracts' funded notes came.
    pub async fn funded(
        &self,
        rt: &Regtest,
        wallet: &Wallet<Http>,
        chain: &Node,
        file: &Path,
    ) -> Result<()> {
        for _ in 0..12 {
            rt.mine(1)?;
            while !watch::step(&self.hub, &self.source).await? {}
            let contracts = holder::resume(wallet, chain, file).await?;
            if contracts.iter().all(|c| c.funded_received) {
                return Ok(());
            }
        }
        bail!("her funded notes never came")
    }

    /// Where setup `digest` stands there, as `setup status` asks it.
    pub async fn setup_status(&self, digest: &[u8; 32]) -> Result<Status> {
        let answer = client()?
            .get(self.setup_url(routes(SUITE).status, digest, None))
            .send()
            .await?;
        status_of(answer).await
    }

    fn setup_url(&self, route: &str, digest: &[u8; 32], part: Option<Part>) -> String {
        let mut path = route.replace("{digest}", &hex::encode(digest));
        if let Some(part) = part {
            path = path.replace("{part}", part.name());
        }
        format!("{}{path}", self.url)
    }

    /// Her setup at `dir`, of key `key`, paid for from `wallet`'s notes and
    /// uploaded, as `licash-wallet contract setup upload` does.
    pub async fn upload(&self, wallet: &Wallet<Http>, dir: &Path, key: &Key) -> Result<Status> {
        let digest = key.digest();
        let info = wallet.hub_info(&self.url).await?;
        let offers = info.contracts.context("the hub opens no contract")?;
        ensure!(
            offers.range.own_setup_bls12_381 && !offers.mock,
            "the hub takes no setup on BLS12-381 under genuine programs"
        );
        let fee = offers.range.own_setup_fee.context("no fee for a setup")?;
        ensure!(self.setup_status(&digest).await? == Status::Unpaid);
        let payment_key =
            licash::crypto::tagged_hash("licash/setup/payment/bls12-381", &[&digest, &[0]]);
        let paid = wallet
            .pay_hub(&self.url, Msat::sats(fee), payment_key)
            .await?;
        let answer = client()?
            .post(self.setup_url(routes(SUITE).paid, &digest, None))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&wallet.payment_release(&paid.id)?)?)
            .send()
            .await?;
        let mut status = status_of(answer).await?;
        for part in Part::ALL {
            let path = dir.join(part.file());
            let length = std::fs::metadata(&path)
                .with_context(|| format!("{}", path.display()))?
                .len();
            ensure!(
                part.can_be(SUITE, length),
                "{}: {length} bytes, no {} on BLS12-381",
                path.display(),
                part.name()
            );
            eprintln!("uploading {} ({length} bytes)", part.name());
            let answer = client()?
                .put(self.setup_url(routes(SUITE).part, &digest, Some(part)))
                .header(reqwest::header::CONTENT_LENGTH, length)
                .body(body(&path)?)
                .send()
                .await?;
            status = status_of(answer).await?;
        }
        Ok(status)
    }
}

fn client() -> Result<reqwest::Client> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Ok(reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(24 * 3600))
        .build()?)
}

async fn status_of(answer: reqwest::Response) -> Result<Status> {
    let code = answer.status();
    let body = answer.bytes().await?;
    ensure!(
        code.is_success(),
        "the hub refused: {code}: {}",
        String::from_utf8_lossy(&body)
    );
    Ok(serde_json::from_slice(&body)?)
}

/// The file at `path` as a body, read as it is sent.
fn body(path: &Path) -> Result<reqwest::Body> {
    let file = std::fs::File::open(path).with_context(|| format!("{}", path.display()))?;
    let chunks = futures_util::stream::unfold(Some(file), |file| async move {
        let mut file = file?;
        let mut chunk = vec![0; 1 << 20];
        match file.read(&mut chunk) {
            Ok(0) => None,
            Ok(n) => {
                chunk.truncate(n);
                Some((Ok(chunk), Some(file)))
            }
            Err(e) => Some((Err(e), None)),
        }
    });
    Ok(reqwest::Body::wrap_stream(chunks))
}

/// Her coins on Bitcoin found, and their value.
pub async fn scan(wallet: &Wallet<Http>, chain: &Node) -> Result<u64> {
    wallet.scan_silent(None, chain, 10_000).await?;
    Ok(wallet.silent_coins()?.iter().map(|c| c.value).sum())
}

/// A wallet of `seed` in `mine`, trusting the hub at `url`, with coins of
/// `coins` sat on Bitcoin, in a block.
pub async fn holder_wallet(
    rt: &Regtest,
    chain: &Node,
    mine: &Path,
    url: &str,
    seed: [u8; 32],
    coins: &[u64],
) -> Result<Wallet<Http>> {
    std::fs::create_dir(mine)?;
    let regtest = ChainProfile::Core30DefaultRegtest;
    let wallet = Wallet::create(
        &mine.join("wallet.sqlite"),
        &seed,
        regtest,
        Http::new(None)?,
    )?;
    wallet.add_hub(url).await?;
    wallet.watch_silent(None, rt.height()?)?;
    for sats in coins {
        let to = wallet.fallback_address()?.script_pubkey();
        rt.fund(&to, Amount::from_sat(*sats))?;
    }
    rt.mine(1)?;
    ensure!(scan(&wallet, chain).await? == coins.iter().sum::<u64>());
    Ok(wallet)
}

/// The bytes `wallet` can spend at its hubs, in sat.
pub fn available(wallet: &Wallet<Http>) -> Result<u64> {
    Ok(wallet
        .balance()?
        .iter()
        .map(|b| b.available.sat_floor())
        .sum())
}
