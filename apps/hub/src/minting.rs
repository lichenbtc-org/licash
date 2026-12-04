//! What the operator mints to an address (`licash-hub mint`): notes the
//! running hub issues fresh, as its own lock settled at once
//! ([`licash_hub::Hub::mint`]), for a wallet of the operator's, such as a
//! swap provider's, to claim with the lock's preimage.
//!
//! By default the hub mints no more, in all, than it lent its contracts
//! whose F is buried and unspent ([`Openings::lent_buried`]): the bitcoin
//! of its own those notes are worth. What it minted counts for good, as
//! contracts end too. `--beyond-lent` mints past it, on the operator's
//! word.
//!
//! The command asks the running hub through a file in `mint/` of its data
//! directory ([`ask`]), which the hub takes within [`EVERY`] ([`Minter`]),
//! answering in another. Each ask is authenticated with a key of the hub's
//! seed ([`licash_hub::mint_key_of`]), for no one who writes the data
//! directory alone to mint, and taken only while [`FRESH`]; its preimage
//! is the one the lock is minted under, so that asked again, as after a
//! restart midway, it mints nothing more. Neither file holds a secret:
//! the notes pay outputs only the address's owner opens.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use bitcoin::hashes::{
    hmac::{Hmac, HmacEngine},
    sha256, Hash, HashEngine,
};
use licash::{address::Address, amount::Msat, spend::lock_hash};
use licash_contracts::hub::Openings;
use licash_hub::Hub;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

/// The directory of the data directory asks and answers are in.
pub const DIR: &str = "mint";

/// How often the running hub looks for asks.
pub const EVERY: Duration = Duration::from_secs(2);

/// How long an ask is taken after it was made: an older one left behind
/// mints nothing, unless it minted already.
pub const FRESH: Duration = Duration::from_secs(600);

const REQUEST: &str = ".request.json";
const TAKEN: &str = ".taken.json";
const ANSWER: &str = ".answer.json";

/// An ask to mint `msat` to the address `to`, under `preimage`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// Its name in [`DIR`], 16 random bytes in hex.
    pub id: String,
    /// The address, in hex as `licash-wallet address` shows it.
    pub to: String,
    pub msat: u64,
    /// Past what the hub lent, on the operator's word.
    pub beyond_lent: bool,
    /// When it was made, in seconds since the Unix epoch.
    pub at: u64,
    /// The preimage of the lock's hash, in hex.
    pub preimage: String,
    /// The tag of the key of the hub's seed over the above, in hex.
    pub tag: String,
}

/// What the hub answered an ask.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    /// Minted by the lock `lock`, settled, for the address's wallet to
    /// claim with `preimage`.
    Minted {
        lock: String,
        preimage: String,
        msat: u64,
    },
    Refused {
        why: String,
    },
}

impl Request {
    /// A new ask, tagged with `key`, of now.
    pub fn new(key: &[u8; 32], to: &Address, amount: Msat, beyond_lent: bool) -> Self {
        let (mut id, mut preimage) = ([0u8; 16], [0u8; 32]);
        OsRng.fill_bytes(&mut id);
        OsRng.fill_bytes(&mut preimage);
        let mut request = Self {
            id: hex::encode(id),
            to: hex::encode(to.to_bytes()),
            msat: amount.msat(),
            beyond_lent,
            at: unix_now(),
            preimage: hex::encode(preimage),
            tag: String::new(),
        };
        request.tag = request.tag(key);
        request
    }

    fn tag(&self, key: &[u8; 32]) -> String {
        let mut engine = HmacEngine::<sha256::Hash>::new(key);
        for part in [
            b"licash-hub/mint-request".as_slice(),
            self.id.as_bytes(),
            b"\0",
            self.to.as_bytes(),
            b"\0",
            &self.msat.to_be_bytes(),
            &[u8::from(self.beyond_lent)],
            &self.at.to_be_bytes(),
            self.preimage.as_bytes(),
        ] {
            engine.input(part);
        }
        hex::encode(Hmac::<sha256::Hash>::from_engine(engine).to_byte_array())
    }

    /// Its address, amount and preimage, once its tag is `key`'s.
    fn checked(&self, key: &[u8; 32]) -> Result<(Address, Msat, [u8; 32])> {
        anyhow::ensure!(
            self.tag == self.tag(key),
            "not tagged with the key of the hub's seed"
        );
        let to = hex::decode(&self.to).context("its address is not hex")?;
        let to = Address::from_bytes(&to).context("not an address")?;
        let mut preimage = [0u8; 32];
        hex::decode_to_slice(&self.preimage, &mut preimage).context("its preimage")?;
        Ok((to, Msat::from_msat(self.msat), preimage))
    }
}

/// Ask the hub of data directory `data` for `request`, waiting `wait` for
/// its answer. Unanswered by then, the ask is withdrawn if the hub never
/// took it, else left to be answered in its file, which is named.
pub fn ask(data: &Path, request: &Request, wait: Duration) -> Result<Answer> {
    let dir = data.join(DIR);
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let file = dir.join(format!("{}{REQUEST}", request.id));
    write_whole(&file, &serde_json::to_vec_pretty(request)?)?;
    let answer = dir.join(format!("{}{ANSWER}", request.id));
    let until = std::time::Instant::now() + wait;
    loop {
        match std::fs::read(&answer) {
            Ok(bytes) => {
                let read: Answer = serde_json::from_slice(&bytes).context("the hub's answer")?;
                let _ = std::fs::remove_file(&answer);
                return Ok(read);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("read {}", answer.display())),
        }
        if std::time::Instant::now() >= until {
            return match std::fs::remove_file(&file) {
                Ok(()) => Err(anyhow::anyhow!(
                    "the hub did not take the ask in {} s, withdrawn: is it running, with its \
                     seed and not responding only?",
                    wait.as_secs()
                )),
                Err(_) => Err(anyhow::anyhow!(
                    "the hub took the ask but has not answered yet: its answer will be in {}",
                    answer.display()
                )),
            };
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// What mints the asks of the operator on a running hub.
pub struct Minter {
    hub: Arc<Hub>,
    dir: PathBuf,
    key: [u8; 32],
    /// What it lent its contracts: none if it opens none.
    openings: Option<Arc<Openings>>,
}

impl Minter {
    /// The minter of `hub`, of data directory `data`, of the seed's key
    /// `key`, lending through `openings` if it opens contracts.
    pub fn new(hub: Arc<Hub>, data: &Path, key: [u8; 32], openings: Option<Arc<Openings>>) -> Self {
        Self {
            hub,
            dir: data.join(DIR),
            key,
            openings,
        }
    }

    /// Settle what it minted and left unsettled, then take asks until the
    /// hub stops. Errors are logged, never fatal.
    pub async fn run(self) {
        let hub = self.hub.clone();
        match tokio::task::spawn_blocking(move || hub.settle_minted()).await {
            Ok(Ok(0)) => {}
            Ok(Ok(n)) => tracing::info!(locks = n, "minted locks left unsettled, settled"),
            Ok(Err(e)) => tracing::error!("settling what the hub minted: {e:#}"),
            Err(e) => tracing::error!("settling what the hub minted: {e}"),
        }
        loop {
            if let Err(e) = self.take().await {
                tracing::warn!("asks to mint in {}: {e:#}", self.dir.display());
            }
            tokio::time::sleep(EVERY).await;
        }
    }

    /// Take and answer each ask waiting, or left taken by a hub stopped
    /// before it answered.
    async fn take(&self) -> Result<()> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(REQUEST) || n.ends_with(TAKEN))
            .collect();
        names.sort();
        for name in names {
            let id = name
                .strip_suffix(REQUEST)
                .or_else(|| name.strip_suffix(TAKEN))
                .expect("filtered")
                .to_owned();
            let taken = self.dir.join(format!("{id}{TAKEN}"));
            if name.ends_with(REQUEST) {
                // Withdrawn meanwhile: nothing to answer.
                if std::fs::rename(self.dir.join(&name), &taken).is_err() {
                    continue;
                }
            }
            let answer = match self.answer(&id, &taken).await {
                Ok(answer) => answer,
                Err(e) => Answer::Refused {
                    why: format!("{e:#}"),
                },
            };
            match &answer {
                Answer::Minted { lock, msat, .. } => {
                    tracing::info!(%lock, msat, ask = %id, "minted as asked")
                }
                Answer::Refused { why } => tracing::warn!(ask = %id, "not minted: {why}"),
            }
            let file = self.dir.join(format!("{id}{ANSWER}"));
            write_whole(&file, &serde_json::to_vec_pretty(&answer)?)?;
            std::fs::remove_file(&taken)?;
        }
        Ok(())
    }

    async fn answer(&self, id: &str, taken: &Path) -> Result<Answer> {
        let request: Request =
            serde_json::from_slice(&std::fs::read(taken)?).context("an ask that does not read")?;
        anyhow::ensure!(request.id == id, "an ask under another name than its id");
        let (to, amount, preimage) = request.checked(&self.key)?;
        let hub = self.hub.clone();
        let minted = tokio::task::spawn_blocking(move || hub.minted(&lock_hash(&preimage)));
        let minted = minted.await??;
        if minted.is_none() {
            fresh(request.at, unix_now())?;
        }
        let bound = match (request.beyond_lent, &self.openings) {
            (true, _) => None,
            (false, None) => Some(Msat::ZERO),
            (false, Some(openings)) => {
                let lent = openings.lent_buried().await.context("what the hub lent")?;
                Some(Msat::sats(lent))
            }
        };
        let hub = self.hub.clone();
        let lock = tokio::task::spawn_blocking(move || {
            let terms = crate::settled_terms(&hub, lock_hash(&preimage))?;
            Ok::<_, anyhow::Error>(hub.mint(&to, amount, &preimage, terms, bound)?)
        });
        let lock = match lock.await? {
            Ok(lock) => lock,
            Err(e) => {
                return Err(match e.downcast_ref::<licash_hub::Error>() {
                    Some(licash_hub::Error::Refused(licash_hub::Refusal::Allowance { .. })) => e
                        .context(
                            "the hub mints no more than it lent its buried contracts, \
                             counting all it minted, even of contracts ended since: ask with \
                             --beyond-lent to mint past it",
                        ),
                    _ => e,
                })
            }
        };
        let minted = minted.map_or(amount, |m| m.amount);
        Ok(Answer::Minted {
            lock: hex::encode(lock.proposal.id().as_bytes()),
            preimage: request.preimage.clone(),
            msat: minted.msat(),
        })
    }
}

/// Refused unless an ask made `at` is taken `now` while [`FRESH`], and
/// not made later than now, give or take a minute.
fn fresh(at: u64, now: u64) -> Result<()> {
    anyhow::ensure!(
        at <= now.saturating_add(60),
        "an ask made in the future: is the clock of its maker right?"
    );
    anyhow::ensure!(
        now.saturating_sub(at) <= FRESH.as_secs(),
        "an ask older than {} s: ask again",
        FRESH.as_secs()
    );
    Ok(())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Write `bytes` at `path`, whole or not at all: its owner's alone.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let part = path.with_extension("part");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(&part)
        .with_context(|| format!("write {}", part.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&part, path)?;
    if let Some(dir) = path.parent() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use licash::address::OwnerKeys;

    fn address() -> Address {
        OwnerKeys::from_seed(&[3; 32]).unwrap().address()
    }

    #[test]
    fn an_ask_is_taken_only_as_tagged_with_the_seeds_key() {
        let request = Request::new(&[1; 32], &address(), Msat::sats(21), false);
        let (to, amount, preimage) = request.checked(&[1; 32]).unwrap();
        assert_eq!(to, address());
        assert_eq!(amount, Msat::sats(21));
        assert_eq!(hex::encode(preimage), request.preimage);
        assert!(request.checked(&[2; 32]).is_err());
        let mut more = request.clone();
        more.msat += 1;
        assert!(more.checked(&[1; 32]).is_err());
        let mut beyond = request;
        beyond.beyond_lent = true;
        assert!(beyond.checked(&[1; 32]).is_err());
    }

    #[test]
    fn an_ask_is_taken_while_fresh() {
        assert!(fresh(1_000, 1_000).is_ok());
        assert!(fresh(1_000, 1_000 + FRESH.as_secs()).is_ok());
        assert!(fresh(1_000, 1_001 + FRESH.as_secs()).is_err());
        assert!(fresh(1_060, 1_000).is_ok());
        assert!(fresh(1_061, 1_000).is_err());
    }

    #[test]
    fn an_ask_not_taken_is_withdrawn() {
        let data = tempfile::tempdir().unwrap();
        let request = Request::new(&[1; 32], &address(), Msat::sats(21), false);
        let e = ask(data.path(), &request, Duration::ZERO).unwrap_err();
        assert!(e.to_string().contains("withdrawn"), "{e}");
        let left = std::fs::read_dir(data.path().join(DIR)).unwrap().count();
        assert_eq!(left, 0);
    }

    #[test]
    fn an_answer_is_read_once() {
        let data = tempfile::tempdir().unwrap();
        let request = Request::new(&[1; 32], &address(), Msat::sats(21), false);
        let dir = data.path().join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let answer = Answer::Refused { why: "no".into() };
        let file = dir.join(format!("{}{ANSWER}", request.id));
        write_whole(&file, &serde_json::to_vec(&answer).unwrap()).unwrap();
        assert_eq!(ask(data.path(), &request, Duration::ZERO).unwrap(), answer);
        assert!(!file.exists());
    }
}
