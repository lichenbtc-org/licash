//! The holders' own Groth16 setups the hub keeps ([`crate::setup`]), each
//! in `<data>/setups/<digest>/` on BN254, and, where the hub is configured
//! to take them ([`Bls12381`]), in `<data>/setups-bls12-381/<digest>/` on
//! BLS12-381. A setup is its curve and its key's digest: the curve is the
//! caller's, of the route reached or of the contract's graph, never read of
//! its files. Both curves' share the worker, the places among the pending,
//! the disk's room and the bounds of a check.
//!
//! What was paid for is kept beside them, not in them, so that dropping an
//! upload loses no payment: `paid/<digest>`, in the curve's directory,
//! names the spend that paid for the setup's check (its proposal), while
//! the check is still to be had; `setups/payments/<proposal>`, one ledger
//! for both curves, names the setup that spend paid for, once and for all
//! (a spend pays one setup), `<digest> used` once the check refused the
//! transcript: one payment buys one verdict. A setup on BLS12-381 is named
//! there `bls12-381:<digest>`: a release before these reads that as no
//! setup, so it answers that it cannot serve and takes the spend for none.
//! It does nothing with `setups-bls12-381/`, nor does a hub not configured
//! for BLS12-381, which still counts the ledger's records of it. The
//! spend's record is the authority, written first and dropped never: a
//! marker counts only while the record of the spend it names reads its
//! setup, and one naming a spend used up (the hub stopped between the
//! two) counts for nothing. A marker or a record that is not read, or
//! that do not agree, say neither paid nor unpaid: its status, an upload
//! and a payment are unavailable, no spend released, no check started and
//! no upload of it dropped as idle, until the operator mends them. Nothing
//! mends them at start: each reading applies the rule.
//!
//! - `phase1.bin`, `phase2.bin`: its transcript, each written as `.part`
//!   and renamed once whole.
//! - `attempts`: how many times its check started, written before it
//!   starts: one cut short twice is refused, never started a third time.
//!   Where it is there and is no count, none is started.
//! - `keys/`: the keys `licash-setup verify` derived; `verified`, once its
//!   verifying key is the setup's.
//! - `sp1/`: the keys installed as SP1 proves with them (`licash-sp1
//!   setup-install`), the transcript deleted then.
//! - `test/`, `tests`: the prover's proof of the benchmark's statement
//!   under them, and its attempts ([`super::prover`]).
//! - `ready` once that proof verifies under the setup's key; `failed`, its
//!   reason, if it is refused at any step, its transcript and keys deleted
//!   then. Nothing is ever deleted of a setup that was ready: contracts may
//!   be open under it.
//!
//! What is not there says so; what is there and is not read (its
//! permissions, a directory in a file's place, a count that is none) says
//! nothing. A setup of which that is so is not taken for an upload begun:
//! nothing of it is dropped as idle, no check and no test proof of it
//! starts, and its status, an upload and a payment are unavailable, until
//! the operator mends it.
//!
//! An upload left idle is dropped whole, its directory with it; what was
//! paid for stays, and it may be uploaded again. An operator who wants a
//! refused setup taken again deletes its directory, and its payment is
//! used up if its transcript did not verify: it is paid for again. The
//! same of a transcript left whole on a payment used up, which the hub
//! neither checks nor refuses: one it refused, stopping before it kept
//! the refusal, or one a hub before took on that payment.
//! Setups held before payments (`setups/coins/`, left unused) are taken
//! as they are, those whole or further; an upload begun then is paid for
//! to go on.
//!
//! On BLS12-381 `keys/` are those `licash-setup-bls12-381 verify` derived,
//! and the second prover (`LICASH_HP_PROVER_BLS12_381`) installs and tests
//! them.
//!
//! A transcript is checked in a process of its own (`licash-setup`), its
//! memory and time bounded, one at a time: hours, and tens of gigabytes.
//! A transcript that verifies is an honest setup, whatever its holder
//! knows of it: its keys prove every statement the circuit holds, so a
//! holder can't make one under which the hub can't prove. Its own test
//! proof shows the rest (SP1's prover reads the keys as installed).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, ensure, Context as _, Result};
use bitcoin::TxOut;
use futures_util::StreamExt as _;
use lichen_babe::sp1::Key;
use lichen_babe::Suite;

use super::{NotPaid, Refused};
use crate::setup::{Part, Status};

/// The circuit version SP1's prover names a setup's directory by.
pub(super) const CIRCUIT_VERSION: &str = "v6.1.0";

/// Where the image keeps SP1's public setup, whose circuit a transcript is
/// checked against.
const PUBLIC: &str = "/usr/local/share/licash-sp1/groth16";

/// How many setups the hub takes at once short of checked: each holds
/// gigabytes until then.
const MAX_PENDING: usize = 2;

/// What the disk keeps free beyond a part, for the keys a check derives
/// ([`Setups::spare`]).
const DISK_SPARE: u64 = 8 << 30;
const DISK_SPARE_BLS12_381: u64 = 12 << 30;

/// The directory, in the hub's data, of the setups on `suite`.
pub(super) const fn dir_name(suite: Suite) -> &'static str {
    match suite {
        Suite::Bn254 => "setups",
        Suite::Bls12_381 => "setups-bls12-381",
    }
}

/// A setup: its curve and its key's digest.
pub(super) type Id = (Suite, [u8; 32]);

/// An upload of a setup that made no progress for this long is dropped:
/// what was paid for stays, and it may be uploaded again. One that holds no part yet, sooner: it
/// takes one of the [`MAX_PENDING`] places.
const IDLE: Duration = Duration::from_secs(3 * 24 * 3600);
const IDLE_EMPTY: Duration = Duration::from_secs(6 * 3600);

/// How often the worker looks for a setup to check without being told.
const LOOK: Duration = Duration::from_secs(60);

/// The most times a check starts, and a test proof runs, before the setup
/// is refused.
const ATTEMPTS: u32 = 2;
pub(super) const TESTS: u32 = 3;

/// The bounds a check runs within: its address space, and its time.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    pub memory: u64,
    pub time: Duration,
}

/// The GiB a check is bounded by, unless told, where the hub takes setups
/// on BLS12-381 ([`Bls12381`]), and the least it is told there: at full
/// size a check on BLS12-381 ran out of memory bounded by 64 and passed
/// bounded by 96, at a peak of 67.2 GiB (docs/sp1.md).
const MEMORY_GB_BLS12_381: u64 = 96;

impl Limits {
    /// `LICASH_SETUP_MEMORY_GB` (64) and `LICASH_SETUP_HOURS` (12) unless
    /// told: a check of SP1's circuit took 67 min and 49 GB on 32 threads,
    /// 92 min and 26 GB with Go held to 8 GB (docs/sp1.md). A value that
    /// is not a whole number is its default, warned of. Where the hub takes
    /// setups on BLS12-381 too (`bls12_381`), one bound for both curves,
    /// the memory is [`MEMORY_GB_BLS12_381`] unless told, and less, or a
    /// value that is not a whole number, is refused: 96 is the least bound
    /// a full-size check is known to pass within, nothing between it and 64
    /// tried, and a check cut short twice refuses the setup. `var` reads a
    /// variable of the environment, an empty one unset.
    fn from_env(var: impl Fn(&str) -> Option<String>, bls12_381: bool) -> Result<Self> {
        const GIB: u64 = 1 << 30;
        const MEMORY: &str = "LICASH_SETUP_MEMORY_GB";
        let var = |name: &str| var(name).filter(|v| !v.is_empty());
        // What it says, and that as a whole number of `unit`s if it is one
        // that fits.
        let read = |name: &str, unit: u64| {
            var(name).map(|said| {
                let value = said.parse::<u64>().ok().and_then(|n| n.checked_mul(unit));
                (said, value)
            })
        };
        let or = |name: &str, unit: u64, default: u64| match read(name, unit) {
            None => default * unit,
            Some((_, Some(value))) => value,
            Some((said, None)) => {
                tracing::warn!("{name}={said:?} is not a whole number: {default} instead");
                default * unit
            }
        };
        let memory = match bls12_381 {
            false => or(MEMORY, GIB, 64),
            true => match read(MEMORY, GIB) {
                None => MEMORY_GB_BLS12_381 * GIB,
                Some((_, Some(memory))) if memory >= MEMORY_GB_BLS12_381 * GIB => memory,
                Some((said, _)) => bail!(
                    "{MEMORY}={said:?}: a hub that takes setups on BLS12-381 bounds their check \
                     by {MEMORY_GB_BLS12_381} (GiB) or more, unset {MEMORY_GB_BLS12_381}: at full \
                     size one ran out of memory bounded by 64 and passed bounded by 96, at a peak \
                     of 67.2 GiB (docs/sp1.md, \"A setup of one's own on BLS12-381\")"
                ),
            },
        };
        Ok(Self {
            memory,
            time: Duration::from_secs(or("LICASH_SETUP_HOURS", 3600, 12)),
        })
    }
}

/// What the installer of BLS12-381 takes of the circuit's directory
/// (`install_for`, `sp1/host/src/setup.rs`).
const CIRCUIT_FILES: [&str; 3] = ["groth16_circuit.bin", "constraints.json", "groth16_vk.bin"];

/// What taking setups on BLS12-381 needs.
#[derive(Debug, PartialEq)]
pub(super) struct Bls12381 {
    /// `licash-setup-bls12-381`, which checks a transcript.
    pub verifier: String,
    /// The prover of BLS12-381, which installs its keys.
    pub installer: String,
    /// The directory of SP1's wrap circuit on BLS12-381, its files as SP1
    /// built them ([`CIRCUIT_FILES`]): SP1 has no public setup of it.
    pub circuit: PathBuf,
}

impl Bls12381 {
    /// None unless `LICASH_SETUP_BLS12_381` names the checker: then what
    /// else it takes, each refused if missing. `var` reads a variable of
    /// the environment.
    fn from_env(var: impl Fn(&str) -> Option<String>) -> Result<Option<Self>> {
        let var = |name: &str| var(name).filter(|v| !v.is_empty());
        let Some(verifier) = var("LICASH_SETUP_BLS12_381") else {
            return Ok(None);
        };
        let needed = |name: &str| {
            var(name).with_context(|| {
                format!("LICASH_SETUP_BLS12_381 takes setups on BLS12-381, which needs {name} too")
            })
        };
        let installer = needed("LICASH_HP_PROVER_BLS12_381")?;
        let circuit = PathBuf::from(needed("LICASH_SETUP_BLS12_381_CIRCUIT")?);
        for name in CIRCUIT_FILES {
            let file = circuit.join(name);
            ensure!(
                file.is_file(),
                "LICASH_SETUP_BLS12_381_CIRCUIT: no file {}",
                file.display()
            );
        }
        let vk = circuit.join("groth16_vk.bin");
        std::fs::read(&vk)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| crate::setup::key(Suite::Bls12_381, &bytes))
            .with_context(|| {
                format!(
                    "LICASH_SETUP_BLS12_381_CIRCUIT: no key of BLS12-381 in {}",
                    vk.display()
                )
            })?;
        Ok(Some(Self {
            verifier,
            installer,
            circuit,
        }))
    }
}

/// What sets the setups of one curve apart.
struct Curve {
    suite: Suite,
    dir: PathBuf,
    /// Checks a transcript.
    verifier: String,
    /// Installs its keys.
    installer: String,
    /// The directory of SP1's circuit, which a transcript is checked
    /// against: on BN254, SP1's public setup (its version directory).
    circuit: PathBuf,
}

impl Curve {
    /// The setups of anything held here.
    fn all(&self) -> Result<Vec<[u8; 32]>> {
        let mut all = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let name = entry?.file_name();
            if let Ok(id) = crate::parse_id(&name.to_string_lossy()) {
                all.push(id);
            }
        }
        all.sort();
        Ok(all)
    }
}

#[derive(Default)]
struct Busy {
    uploading: Vec<(Id, Part)>,
    verifying: Option<Id>,
    /// The parts admitted and not kept or refused yet ([`Promised`]).
    promised: Vec<(Id, Part)>,
}

/// The hub's setups: see the module.
pub(super) struct Setups {
    data: PathBuf,
    bn254: Curve,
    /// None unless the hub takes setups on BLS12-381.
    bls12_381: Option<Curve>,
    limits: Limits,
    busy: Mutex<Busy>,
    wake: Condvar,
    /// Held through an admission or a payment, so that those at once count
    /// the setups pending and the room left as each other leaves them, and
    /// a spend pays one setup.
    admitting: Mutex<()>,
    /// Held through a payment taken ([`Setups::pay_once`]): the look at
    /// whether its setup is paid for, the release of its spend and its
    /// recording, so that of two spends posted at once for one setup one
    /// is released.
    paying: Mutex<()>,
    /// The bytes free on the disk of a directory.
    pub(super) free: fn(&Path) -> std::io::Result<u64>,
}

/// The bytes free on the disk of `dir`.
fn free_on(dir: &Path) -> std::io::Result<u64> {
    let free = rustix::fs::statvfs(dir)?;
    Ok(free.f_bavail.saturating_mul(free.f_frsize))
}

fn hex(digest: &[u8; 32]) -> String {
    ::hex::encode(digest)
}

/// Whether the upload at `dir`, holding no part if `empty`, made no
/// progress (a part written to) within [`IDLE`], or [`IDLE_EMPTY`]. An
/// error if a time it was written at is there and is not read: it is not
/// told idle then, nor is one of which nothing is there.
fn idle(dir: &Path, empty: bool) -> std::io::Result<bool> {
    let mut files = vec![dir.to_owned()];
    for part in Part::ALL {
        files.push(dir.join(part.file()));
        files.push(dir.join(format!("{}.part", part.name())));
    }
    let mut last = None;
    for file in files {
        match std::fs::metadata(&file) {
            Ok(written) => last = last.max(Some(written.modified()?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let Some(last) = last else {
        return Ok(false);
    };
    let age = SystemTime::now().duration_since(last).unwrap_or_default();
    Ok(age >= if empty { IDLE_EMPTY } else { IDLE })
}

/// Write `bytes` to `path` whole, or not at all. Its directory is synced
/// before this returns, so that a loss of power does not keep what is
/// written next without it: where it is not synced the file is written
/// all the same, as it was before the directory was synced at all, and
/// that is logged.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let part = path.with_extension("tmp");
    let mut f = std::fs::File::create(&part)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&part, path)?;
    if let Some(dir) = path.parent() {
        if let Err(e) = std::fs::File::open(dir).and_then(|dir| dir.sync_all()) {
            tracing::error!(
                "{} is written, its directory not synced: {e}",
                path.display()
            );
        }
    }
    Ok(())
}

/// The x-only key of a P2TR `script`.
fn output_key(script: &bitcoin::Script) -> Option<bitcoin::XOnlyPublicKey> {
    match script.is_p2tr() {
        true => bitcoin::XOnlyPublicKey::from_slice(&script.as_bytes()[2..34]).ok(),
        false => None,
    }
}

/// Whether `signature` is a BIP-340 signature of `digest` by `coin`'s key:
/// a P2TR coin's owner's, as [`licash_wallet::Wallet::sign_with_coin`]
/// makes.
pub(super) fn signed_by(digest: [u8; 32], coin: &TxOut, signature: &[u8]) -> bool {
    let (Some(key), Ok(signature)) = (
        output_key(&coin.script_pubkey),
        bitcoin::secp256k1::schnorr::Signature::from_slice(signature),
    ) else {
        return false;
    };
    let message = bitcoin::secp256k1::Message::from_digest(digest);
    bitcoin::secp256k1::Secp256k1::verification_only()
        .verify_schnorr(&signature, &message, &key)
        .is_ok()
}

/// What the file at `path` holds: None if there is none, an error if it
/// is there and is not read.
fn read(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(held) => Ok(Some(held)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether the marker at `path`, a file written once what it says is so
/// (`verified`, `ready`, the keys installed), is there: an error if that
/// is not told, or if no file is in its place.
fn marked(path: &Path) -> std::io::Result<bool> {
    match std::fs::metadata(path) {
        Ok(marker) if marker.is_file() => Ok(true),
        Ok(_) => Err(std::io::Error::other("no file is in its place")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The count the file at `path` keeps (`attempts`, `tests`): 0 if there
/// is none, an error if it is there and is not read as one.
fn counted(path: &Path) -> Result<u32> {
    match read(path)? {
        None => Ok(0),
        Some(kept) => kept
            .trim()
            .parse()
            .with_context(|| format!("{kept:?} is no count")),
    }
}

/// What a holder is told of a setup whose transcript the hub holds whole
/// on a payment used up ([`Setups::verify`]).
const HELD_USED: &str = "the hub holds this setup's transcript on a payment used up: it neither \
                         checks it nor takes another payment for it until its operator has it \
                         taken again";

/// What is recorded of the payment for a setup's check: its marker
/// (`paid/<digest>`) and the record of the spend it names, read together
/// ([`Setups::payment`]).
enum Payment {
    /// No spend is named: not paid for.
    None,
    /// The spend named, whose record says it paid for the setup, its
    /// check not had: paid for.
    Due([u8; 32]),
    /// The spend named is used up, as its record says: the hub stopped
    /// before it dropped the marker. Not paid for.
    Used,
}

/// What a payment's record says before the digest of a setup on `suite`:
/// nothing on BN254, as the release before these writes and reads them.
const fn mark(suite: Suite) -> &'static str {
    match suite {
        Suite::Bn254 => "",
        Suite::Bls12_381 => "bls12-381:",
    }
}

/// How `payments/<proposal>` names the setup `digest` on `suite`.
fn named(suite: Suite, digest: &[u8; 32]) -> String {
    format!("{}{}", mark(suite), hex(digest))
}

/// What `payments/<proposal>` says its spend paid for, as [`Setups::pay`]
/// and [`Setups::refuse`] write it: the setup ([`named`]), and whether its
/// check was had (` used` after it). None of anything else.
fn recorded(of: &str) -> Option<(Id, bool)> {
    let (setup, used) = match of.strip_suffix(" used") {
        Some(setup) => (setup, true),
        None => (of, false),
    };
    let (suite, written) = match setup.strip_prefix(mark(Suite::Bls12_381)) {
        Some(digest) => (Suite::Bls12_381, digest),
        None => (Suite::Bn254, setup),
    };
    let digest = crate::parse_id(written).ok()?;
    (hex(&digest) == written).then_some(((suite, digest), used))
}

impl Setups {
    /// The setups in `data`, checked with `licash-setup` and installed
    /// with `licash-sp1` (`LICASH_SETUP` and `LICASH_HP_PROVER` unless
    /// told), against SP1's public setup in the image (or
    /// `SP1_GROTH16_CIRCUIT_PATH`), and those on BLS12-381 if told
    /// ([`Bls12381`]): a thread checks them, one at a time.
    pub fn start(data: &Path) -> Result<Arc<Self>> {
        let env =
            |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
        let public = Path::new(&env("SP1_GROTH16_CIRCUIT_PATH", PUBLIC)).join(CIRCUIT_VERSION);
        let bls12_381 = Bls12381::from_env(|name| std::env::var(name).ok())?;
        let limits = Limits::from_env(
            |name| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()),
            bls12_381.is_some(),
        )?;
        let mut setups = Self::with(
            data,
            env("LICASH_SETUP", "licash-setup"),
            env("LICASH_HP_PROVER", "licash-sp1"),
            public,
            limits,
        )?;
        if let Some(bls12_381) = bls12_381 {
            Arc::get_mut(&mut setups)
                .context("the setups held twice")?
                .take_bls12_381(bls12_381)?;
        }
        let worker = setups.clone();
        std::thread::Builder::new()
            .name("hub setups".into())
            .spawn(move || worker.run())
            .context("a thread for the setups")?;
        Ok(setups)
    }

    pub(super) fn with(
        data: &Path,
        verifier: String,
        installer: String,
        public: PathBuf,
        limits: Limits,
    ) -> Result<Arc<Self>> {
        let dir = data.join(dir_name(Suite::Bn254));
        std::fs::create_dir_all(dir.join("paid"))?;
        std::fs::create_dir_all(dir.join("payments"))?;
        Ok(Arc::new(Self {
            data: data.to_owned(),
            bn254: Curve {
                suite: Suite::Bn254,
                dir,
                verifier,
                installer,
                circuit: public,
            },
            bls12_381: None,
            limits,
            busy: Mutex::default(),
            wake: Condvar::new(),
            admitting: Mutex::default(),
            paying: Mutex::default(),
            free: free_on,
        }))
    }

    /// Take setups on BLS12-381 too.
    pub(super) fn take_bls12_381(&mut self, bls12_381: Bls12381) -> Result<()> {
        let dir = self.data.join(dir_name(Suite::Bls12_381));
        std::fs::create_dir_all(dir.join("paid"))?;
        self.bls12_381 = Some(Curve {
            suite: Suite::Bls12_381,
            dir,
            verifier: bls12_381.verifier,
            installer: bls12_381.installer,
            circuit: bls12_381.circuit,
        });
        Ok(())
    }

    fn curve(&self, suite: Suite) -> Option<&Curve> {
        match suite {
            Suite::Bn254 => Some(&self.bn254),
            Suite::Bls12_381 => self.bls12_381.as_ref(),
        }
    }

    fn curves(&self) -> impl Iterator<Item = &Curve> {
        std::iter::once(&self.bn254).chain(&self.bls12_381)
    }

    /// Whether the hub takes setups on `suite`.
    pub fn takes(&self, suite: Suite) -> bool {
        self.curve(suite).is_some()
    }

    fn busy(&self) -> MutexGuard<'_, Busy> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The directory of setup `digest` on `suite`.
    pub fn dir_of(&self, suite: Suite, digest: &[u8; 32]) -> PathBuf {
        self.data.join(dir_name(suite)).join(hex(digest))
    }

    /// The directory SP1 proves with setup `digest` from (`--setup`).
    pub fn installed(&self, suite: Suite, digest: &[u8; 32]) -> PathBuf {
        self.dir_of(suite, digest).join("sp1")
    }

    /// The key of setup `digest`, if contracts open under it.
    pub fn ready(&self, suite: Suite, digest: &[u8; 32]) -> Option<Key> {
        self.curve(suite)?;
        let dir = self.dir_of(suite, digest);
        if !dir.join("ready").exists() || dir.join("failed").exists() {
            return None;
        }
        key_at(suite, &self.installed(suite, digest))
            .ok()
            .filter(|k| k.digest() == *digest)
    }

    /// How far setup `digest` got, as its holder is told: one not paid for
    /// and not whole is [`Status::Unpaid`], whatever it holds. Unavailable
    /// where that is not read, of the setup ([`Setups::state`]) or of its
    /// payment where what comes next turns on it ([`Setups::payment`]). It
    /// waits out a refusal being kept, never told half of one.
    pub fn status(&self, suite: Suite, digest: &[u8; 32]) -> Result<Status, Refused> {
        let _admitting = self
            .admitting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Ok(match self.known(suite, digest)? {
            Status::Absent | Status::Uploading { .. } if !self.paid(suite, digest)? => {
                Status::Unpaid
            }
            // Not checked on a payment not read, nor on one used up
            // ([`Setups::verify`]): not told to be waiting for its check.
            Status::Queued if matches!(self.payment(suite, digest)?, Payment::Used) => {
                return Err(Refused::unavailable(HELD_USED));
            }
            state => state,
        })
    }

    /// How far setup `digest` got, for a message of the hub's own: why
    /// that is not told, if it is not.
    pub fn said(&self, suite: Suite, digest: &[u8; 32]) -> String {
        match self.status(suite, digest) {
            Ok(status) => format!("{status:?}"),
            Err(refused) => refused.reason,
        }
    }

    /// How far setup `digest` got, payment aside, by what is there. A
    /// file that is not there says so; one that is there and is not read,
    /// or is not what the hub writes there, says nothing: an error, on
    /// which nothing of the setup is started, deleted or taken.
    fn state(&self, suite: Suite, digest: &[u8; 32]) -> Result<Status> {
        if !self.takes(suite) {
            return Ok(Status::Absent);
        }
        let dir = self.dir_of(suite, digest);
        match std::fs::metadata(&dir) {
            Ok(held) if held.is_dir() => {}
            Ok(_) => bail!("no directory is in its place"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Status::Absent),
            Err(e) => return Err(e).context("its directory"),
        }
        if let Some(reason) = read(&dir.join("failed")).context("its `failed`")? {
            return Ok(Status::Failed { reason });
        }
        if marked(&dir.join("ready")).context("its `ready`")? {
            return Ok(Status::Ready);
        }
        let installed = self.installed(suite, digest).join(CIRCUIT_VERSION);
        if marked(&installed.join(".complete")).context("its keys installed")? {
            return Ok(Status::Testing);
        }
        if self.busy().verifying == Some((suite, *digest))
            || marked(&dir.join("verified")).context("its `verified`")?
        {
            return Ok(Status::Verifying);
        }
        let parts = held(&dir).context("its transcript")?;
        Ok(match parts.len() == Part::ALL.len() {
            true => Status::Queued,
            false => Status::Uploading { parts },
        })
    }

    /// [`Setups::state`] for a request: unavailable, and logged, where it
    /// is not read.
    fn known(&self, suite: Suite, digest: &[u8; 32]) -> Result<Status, Refused> {
        self.state(suite, digest).map_err(|e| {
            tracing::error!(setup = %hex(digest), "how far it got is not read: {e:#}");
            Refused::unavailable("the hub cannot read how far this setup got")
        })
    }

    /// Refuse setup `digest` for `reason`, for good: its transcript and
    /// the keys derived of it, gigabytes, deleted; those installed too
    /// unless `keep_installed` (its test proof failed, which may be the
    /// hub's fault: the operator may try it again, deleting `failed` and
    /// `tests`). Never of a setup that was ready: contracts may be open
    /// under it. Whether its refusal is kept.
    fn fail(&self, suite: Suite, digest: &[u8; 32], reason: &str, keep_installed: bool) -> bool {
        let dir = self.dir_of(suite, digest);
        if !matches!(marked(&dir.join("ready")), Ok(false)) {
            tracing::error!(
                setup = %hex(digest),
                "a setup ready, or not read to be otherwise, not refused: {reason}"
            );
            return false;
        }
        tracing::warn!(setup = %hex(digest), "a holder's setup refused: {reason}");
        if let Err(e) = write_whole(&dir.join("failed"), reason.as_bytes()) {
            tracing::error!(setup = %hex(digest), "its refusal not kept: {e:#}");
            return false;
        }
        for part in Part::ALL {
            let _ = std::fs::remove_file(dir.join(part.file()));
            let _ = std::fs::remove_file(dir.join(format!("{}.part", part.name())));
        }
        let _ = std::fs::remove_dir_all(dir.join("keys"));
        if !keep_installed {
            let _ = std::fs::remove_dir_all(self.installed(suite, digest));
        }
        true
    }

    /// That `length` bytes, said, may be part `part` of SP1's circuit's
    /// setup: checked before anything else of an upload.
    pub fn sized(suite: Suite, part: Part, length: Option<u64>) -> Result<u64, Refused> {
        let sizes = part.sizes(suite);
        match length {
            Some(n) if sizes.contains(&n) => Ok(n),
            Some(n) => Err(Refused::bad(format!(
                "{} of {n} bytes: SP1's circuit's is of {} to {}",
                part.name(),
                sizes.start(),
                sizes.end()
            ))),
            None => Err(Refused::bad("an upload of a setup says its length")),
        }
    }

    /// Before a part of setup `digest` is read: refused unless it is to be
    /// uploaded, of a size it may be, and the setup is paid for (402: pay
    /// it, [`Setups::pay`]; unavailable where its state or its payment is
    /// not read); and unless the hub has room for it, beside
    /// the room promised to the parts admitted before it and not kept yet.
    /// Its room is promised until the [`Promised`] is dropped: once it is
    /// kept or refused.
    pub fn admit(
        &self,
        suite: Suite,
        digest: &[u8; 32],
        part: Part,
        length: Option<u64>,
    ) -> Result<Promised<'_>, Refused> {
        let curve = self
            .curve(suite)
            .ok_or_else(|| Refused::unavailable("the hub takes no setup on this curve"))?;
        Self::sized(suite, part, length)?;
        let _admitting = self
            .admitting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Unavailable, not unpaid, where how far it got is not read.
        let state = self.known(suite, digest)?;
        if !self.paid(suite, digest)? {
            return Err(Refused {
                status: axum::http::StatusCode::PAYMENT_REQUIRED,
                reason: "this setup is not paid for: pay the hub first".into(),
            });
        }
        match state {
            Status::Absent => {
                if self.pending().map_err(Refused::unavailable)? >= MAX_PENDING {
                    return Err(Refused::unavailable(
                        "the hub is checking as many setups as it can: later",
                    ));
                }
            }
            Status::Uploading { parts } if !parts.contains(&part) => {}
            status => {
                return Err(Refused::stale(format!(
                    "{} is not to upload: the setup is {status:?}",
                    part.name()
                )))
            }
        }
        let free = (self.free)(&curve.dir).map_err(Refused::unavailable)?;
        let room = free.saturating_sub(self.promised());
        if room < part.sizes(suite).end().saturating_add(self.spare()) {
            return Err(Refused::unavailable("the hub has no room for a setup now"));
        }
        std::fs::create_dir_all(self.dir_of(suite, digest)).map_err(Refused::unavailable)?;
        let key = ((suite, *digest), part);
        self.busy().promised.push(key);
        Ok(Promised { setups: self, key })
    }

    /// Whether setup `digest` is paid for, its check not had yet: refused
    /// as unavailable if that is not read ([`Setups::payment`]).
    pub fn paid(&self, suite: Suite, digest: &[u8; 32]) -> Result<bool, Refused> {
        Ok(matches!(self.payment(suite, digest)?, Payment::Due(_)))
    }

    /// `paid/<digest>`, in the curve's directory: the spend that paid for
    /// the setup's check.
    fn marker_of(&self, suite: Suite, digest: &[u8; 32]) -> PathBuf {
        self.data
            .join(dir_name(suite))
            .join("paid")
            .join(hex(digest))
    }

    /// What is recorded of the payment for setup `digest`'s check. The
    /// record of a spend is the authority: once it reads used the spend
    /// buys nothing more, whatever marker names it. A marker or a record
    /// that is not read, a marker naming a spend of no record, or of a
    /// record naming another setup, say neither that it is paid for nor
    /// that it is not: unavailable, and logged, until the operator mends
    /// them. Nothing is written. On a curve not taken nothing is read of
    /// its setups: none is paid for.
    fn payment(&self, suite: Suite, digest: &[u8; 32]) -> Result<Payment, Refused> {
        if !self.takes(suite) {
            return Ok(Payment::None);
        }
        let setup = (suite, *digest);
        let unread = |why: String| {
            tracing::error!(setup = %hex(digest), "what paid for it is not read: {why}");
            Refused::unavailable("the hub cannot read what paid for this setup")
        };
        let proposal = match read(&self.marker_of(suite, digest)) {
            Ok(None) => return Ok(Payment::None),
            Ok(Some(named)) => crate::parse_id(named.trim())
                .map_err(|_| unread("its marker in paid/ names no spend".into()))?,
            Err(e) => return Err(unread(format!("its marker in paid/: {e}"))),
        };
        let spend = hex(&proposal);
        match read(&self.payment_of(&proposal)) {
            Ok(Some(of)) => match recorded(&of) {
                Some((paid, false)) if paid == setup => Ok(Payment::Due(proposal)),
                Some((paid, true)) if paid == setup => Ok(Payment::Used),
                Some(_) => Err(unread(format!("payments/{spend} names another setup"))),
                None => Err(unread(format!(
                    "payments/{spend} is not as the hub writes it"
                ))),
            },
            Ok(None) => Err(unread(format!("its marker names {spend}, of no record"))),
            Err(e) => Err(unread(format!("payments/{spend}: {e}"))),
        }
    }

    /// Take a payment for setup `digest`, unless it is paid for: `release`
    /// releases its spend (the money moves there) and answers its
    /// proposal, recorded ([`Setups::pay`]) before another payment is
    /// looked at. Of two spends posted at once for one setup the second
    /// finds it paid for, and nothing of it is released; none is released
    /// either for a setup whose payment ([`Setups::payment`]) or state
    /// ([`Setups::state`]) is not read. It waits for the release: called
    /// off the threads that serve.
    pub fn pay_once(
        &self,
        suite: Suite,
        digest: &[u8; 32],
        release: impl FnOnce() -> Result<[u8; 32], Refused>,
    ) -> Result<(), NotPaid> {
        if !self.takes(suite) {
            let unable = "the hub takes no setup on this curve";
            return Err(Refused::unavailable(unable).into());
        }
        let _paying = self.paying.lock().unwrap_or_else(PoisonError::into_inner);
        let state = self.known(suite, digest)?;
        match self.payment(suite, digest)? {
            Payment::Due(_) => return Ok(()),
            // Its operator's ([`Setups::verify`]): what another payment
            // would buy is not told.
            Payment::Used if state == Status::Queued => {
                return Err(Refused::unavailable(HELD_USED).into());
            }
            Payment::Used | Payment::None => {}
        }
        let spend = release()?;
        self.pay(suite, digest, &spend)
    }

    /// Record that the spend `proposal` paid for setup `digest`, before
    /// the holder is told: [`NotPaid::Used`] if it paid another setup, or
    /// this one's check was had already; nothing new if it is recorded.
    /// A record of the spend that is not read, or not as `recorded` reads
    /// one, says neither: unavailable, never used; so is a setup whose own
    /// payment is not read ([`Setups::payment`]), nothing recorded. Held to
    /// `payments/` first: a stop between the two leaves a payment the same
    /// spend completes. The marker of a spend used up is replaced.
    pub fn pay(&self, suite: Suite, digest: &[u8; 32], proposal: &[u8; 32]) -> Result<(), NotPaid> {
        if !self.takes(suite) {
            let unable = "the hub takes no setup on this curve";
            return Err(Refused::unavailable(unable).into());
        }
        let setup = (suite, *digest);
        let _paying = self
            .admitting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let payment = self.payment(suite, digest)?;
        let by_spend = self.payment_of(proposal);
        let read = |path: &Path| read(path).map_err(Refused::unavailable);
        match read(&by_spend)?.map(|of| recorded(&of).ok_or(())) {
            Some(Ok((paid, false))) if paid == setup => {}
            Some(Ok((paid, true))) if paid == setup => {
                return Err(NotPaid::Used(
                    "this spend paid for this setup's check, had: pay again",
                ))
            }
            Some(Ok(_)) => {
                return Err(NotPaid::Used(
                    "this spend paid for another setup: a spend pays one",
                ))
            }
            Some(Err(_)) => {
                tracing::error!(spend = %hex(proposal), "what a spend paid for is not read");
                let unread = "the hub cannot read what this spend paid for";
                return Err(Refused::unavailable(unread).into());
            }
            None => {
                let named = named(suite, digest);
                write_whole(&by_spend, named.as_bytes()).map_err(Refused::unavailable)?
            }
        }
        if !matches!(payment, Payment::Due(_)) {
            write_whole(&self.marker_of(suite, digest), hex(proposal).as_bytes())
                .map_err(Refused::unavailable)?;
        }
        Ok(())
    }

    /// `payments/<proposal>`: the setup that spend paid for.
    fn payment_of(&self, proposal: &[u8; 32]) -> PathBuf {
        self.bn254.dir.join("payments").join(hex(proposal))
    }

    /// Refuse setup `digest`, whose transcript its check refused for `why`:
    /// its verdict is had, and the payment its check began on, the spend
    /// `paying`, is used up, so that its holder pays again for another.
    /// The spend stays recorded. Each step is kept before the next: the
    /// spend's record (`<digest> used`, from when it buys nothing more),
    /// then the refusal, then its marker dropped. A stop after the first
    /// leaves the transcript whole on a payment used up, its operator's
    /// ([`Setups::verify`]); after the second, a marker that counts for
    /// nothing. Where the record is not rewritten, as the hub wrote it
    /// for this setup, the refusal is not kept: the check is the hub's to
    /// have again.
    fn refuse(&self, suite: Suite, digest: &[u8; 32], why: &str, paying: Option<[u8; 32]>) {
        let setup = (suite, *digest);
        // No payment is recorded for it meanwhile ([`Setups::pay`]).
        let _paying = self
            .admitting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(proposal) = paying else {
            self.fail(suite, digest, why, false);
            return;
        };
        let record = self.payment_of(&proposal);
        let used = match read(&record).map(|of| of.as_deref().and_then(recorded)) {
            Ok(Some((paid, true))) if paid == setup => Ok(()),
            Ok(Some((paid, false))) if paid == setup => {
                write_whole(&record, format!("{} used", named(suite, digest)).as_bytes())
            }
            Ok(_) => Err(anyhow::anyhow!("the record of its spend names it no more")),
            Err(e) => Err(e.into()),
        };
        if let Err(e) = used {
            tracing::error!(
                setup = %hex(digest),
                "its payment not used up, so its refusal not kept ({why}): {e:#}"
            );
            return;
        }
        if !self.fail(suite, digest, why, false) {
            return;
        }
        let marker = self.marker_of(suite, digest);
        if matches!(read(&marker), Ok(Some(named)) if named.trim() == hex(&proposal)) {
            if let Err(e) = std::fs::remove_file(&marker) {
                tracing::error!(setup = %hex(digest), "the marker of its payment, used up: {e:#}");
            }
        }
    }

    /// The bytes promised to the parts admitted and not kept yet: each at
    /// most of its size, less what of it is written already.
    /// What is kept free at every admission: the most a check of a curve
    /// taken here needs, the room promised to the others holding none for
    /// theirs.
    fn spare(&self) -> u64 {
        match self.takes(Suite::Bls12_381) {
            true => DISK_SPARE_BLS12_381,
            false => DISK_SPARE,
        }
    }

    fn promised(&self) -> u64 {
        let promised = self.busy().promised.clone();
        promised
            .iter()
            .map(|((suite, digest), part)| {
                let written = self
                    .dir_of(*suite, digest)
                    .join(format!("{}.part", part.name()));
                let written = std::fs::metadata(written).map_or(0, |m| m.len());
                part.sizes(*suite).end().saturating_sub(written)
            })
            .sum()
    }

    /// The setups taken and not checked yet: one whose state is not read
    /// too, which may hold a transcript.
    fn pending(&self) -> Result<usize> {
        let mut n = 0;
        for (suite, digest) in self.all()? {
            match self.state(suite, &digest) {
                Ok(Status::Uploading { .. } | Status::Queued | Status::Verifying) | Err(_) => {
                    n += 1
                }
                Ok(_) => {}
            }
        }
        Ok(n)
    }

    /// The setups the hub holds anything of.
    fn all(&self) -> Result<Vec<Id>> {
        let mut all = Vec::new();
        for curve in self.curves() {
            all.extend(curve.all()?.into_iter().map(|d| (curve.suite, d)));
        }
        Ok(all)
    }

    /// Keep `body`, `length` bytes, as part `part` of setup `digest`, once
    /// [`Setups::admit`]ted: whole, or not at all. Its status after.
    pub async fn keep(
        self: &Arc<Self>,
        suite: Suite,
        digest: [u8; 32],
        part: Part,
        length: u64,
        body: axum::body::Body,
    ) -> Result<Status, Refused> {
        let key = ((suite, digest), part);
        {
            let mut busy = self.busy();
            if busy.uploading.contains(&key) {
                return Err(Refused::stale(format!("{} is being uploaded", part.name())));
            }
            busy.uploading.push(key);
        }
        // Dropped as this ends, or as the request is cut short.
        let _uploading = Uploading {
            setups: self,
            key,
            part: self
                .dir_of(suite, &digest)
                .join(format!("{}.part", part.name())),
        };
        self.receive((suite, digest), part, length, body).await?;
        self.wake.notify_all();
        self.status(suite, &digest)
    }

    async fn receive(
        &self,
        (suite, digest): Id,
        part: Part,
        length: u64,
        body: axum::body::Body,
    ) -> Result<(), Refused> {
        let dir = self.dir_of(suite, &digest);
        let path = dir.join(format!("{}.part", part.name()));
        let file = std::fs::File::create(&path).map_err(Refused::unavailable)?;
        let (send, mut chunks) = tokio::sync::mpsc::channel::<axum::body::Bytes>(16);
        let writer = tokio::task::spawn_blocking(move || -> std::io::Result<std::fs::File> {
            let mut file = std::io::BufWriter::with_capacity(1 << 20, file);
            while let Some(chunk) = chunks.blocking_recv() {
                file.write_all(&chunk)?;
            }
            let file = file.into_inner().map_err(|e| e.into_error())?;
            file.sync_all()?;
            Ok(file)
        });
        let mut stream = body.into_data_stream();
        let mut got = 0u64;
        let read = async {
            while let Some(chunk) = stream.next().await {
                let chunk =
                    chunk.map_err(|e| Refused::bad(format!("the upload broke off: {e}")))?;
                got = got.saturating_add(chunk.len() as u64);
                if got > length {
                    return Err(Refused::bad("an upload longer than it said"));
                }
                if send.send(chunk).await.is_err() {
                    break;
                }
            }
            Ok(())
        };
        let read = read.await;
        drop(send);
        let written = writer.await.map_err(Refused::unavailable)?;
        let whole = read.and_then(|()| {
            written.map_err(Refused::unavailable)?;
            match got == length {
                true => Ok(()),
                false => Err(Refused::bad(format!("{got} bytes of the {length} it said"))),
            }
        });
        if let Err(e) = whole {
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
        std::fs::rename(&path, dir.join(part.file())).map_err(Refused::unavailable)?;
        tracing::info!(setup = %hex(&digest), part = part.name(), "a part of a holder's setup kept");
        Ok(())
    }

    fn run(self: Arc<Self>) {
        loop {
            if let Err(e) = self.round() {
                tracing::error!("the holders' setups: {e:#}");
            }
            let busy = self.busy();
            drop(
                self.wake
                    .wait_timeout(busy, LOOK)
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
    }

    /// Check the setups whole, install those checked, and drop the
    /// uploads left idle. Nothing of a setup whose state is not read
    /// ([`Setups::state`]) is started or deleted: logged, at each round,
    /// until the operator mends it.
    pub(super) fn round(&self) -> Result<()> {
        for (suite, digest) in self.all()? {
            let dir = self.dir_of(suite, &digest);
            let state = match self.state(suite, &digest) {
                Ok(state) => state,
                Err(e) => {
                    tracing::error!(setup = %hex(&digest), "how far it got is not read: {e:#}");
                    continue;
                }
            };
            match state {
                Status::Queued => self.verify(suite, &digest),
                Status::Verifying if dir.join("verified").exists() => {
                    if let Err(e) = self.install(suite, &digest) {
                        tracing::error!(setup = %hex(&digest), "its keys not installed: {e:#}");
                    }
                }
                // Its transcript, if the hub stopped before it was deleted.
                Status::Testing => {
                    for part in Part::ALL {
                        let _ = std::fs::remove_file(dir.join(part.file()));
                    }
                    if let Err(e) = counted(&dir.join("tests")) {
                        tracing::error!(
                            setup = %hex(&digest),
                            "its test proof is not made: its `tests`: {e:#}"
                        );
                    }
                }
                Status::Uploading { parts } => {
                    match idle(&dir, parts.is_empty()) {
                        Ok(true) => {}
                        Ok(false) => continue,
                        Err(e) => {
                            tracing::error!(
                                setup = %hex(&digest),
                                "whether its upload is idle is not read: {e:#}"
                            );
                            continue;
                        }
                    }
                    // Its holder cannot go on with it, where what paid for
                    // it is not read: not dropped for that.
                    if self.payment(suite, &digest).is_err() {
                        continue;
                    }
                    // No upload of it starts meanwhile.
                    let busy = self.busy();
                    if busy.uploading.iter().any(|(s, _)| *s == (suite, digest)) {
                        continue;
                    }
                    match std::fs::remove_dir_all(&dir) {
                        Ok(()) => {
                            tracing::info!(setup = %hex(&digest), "an upload left idle dropped")
                        }
                        Err(e) => tracing::error!(setup = %hex(&digest), "an idle upload: {e:#}"),
                    }
                    drop(busy);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Check setup `digest`'s transcript, deriving its keys: refused if it
    /// does not verify, or is of another key; else `verified`.
    fn verify(&self, suite: Suite, digest: &[u8; 32]) {
        let Some(curve) = self.curve(suite) else {
            return;
        };
        let circuit = curve.circuit.join("groth16_circuit.bin");
        if !circuit.exists() {
            // The hub's to mend: no attempt of hers counted meanwhile.
            tracing::error!(
                "no SP1 circuit at {}: no holder's setup is checked until there is",
                circuit.display()
            );
            return;
        }
        // The payment its check is had on, used up if it refuses the
        // transcript ([`Setups::refuse`]). None starts on one not read,
        // nor on one used up: its transcript is one the hub refused,
        // stopping before it kept the refusal, or one a hub before took on
        // that payment, and which is not told.
        let paying = match self.payment(suite, digest) {
            Ok(Payment::Due(proposal)) => Some(proposal),
            Ok(Payment::None) => None,
            Ok(Payment::Used) => {
                tracing::error!(
                    setup = %hex(digest),
                    "its transcript is whole on a payment used up: not checked, nor refused. \
                     Delete its directory for it to be paid for and uploaded again"
                );
                return;
            }
            Err(_) => return,
        };
        let dir = self.dir_of(suite, digest);
        // It may have had its attempts, where they are not read.
        let attempts = match counted(&dir.join("attempts")) {
            Ok(attempts) => attempts,
            Err(e) => {
                tracing::error!(
                    setup = %hex(digest),
                    "its check is not started: its `attempts`: {e:#}"
                );
                return;
            }
        };
        if attempts >= ATTEMPTS {
            self.fail(suite, digest, "its check was cut short twice", false);
            return;
        }
        let count = |n: u32| write_whole(&dir.join("attempts"), n.to_string().as_bytes());
        if let Err(e) = count(attempts + 1) {
            tracing::error!(setup = %hex(digest), "its check not started: {e:#}");
            return;
        }
        self.busy().verifying = Some((suite, *digest));
        let checked = self.check(curve, digest, &circuit);
        self.busy().verifying = None;
        match checked {
            Checked::Verified => {
                if let Err(e) = write_whole(&dir.join("verified"), b"") {
                    tracing::error!(setup = %hex(digest), "its check not kept: {e:#}");
                }
                tracing::info!(setup = %hex(digest), "a holder's setup checked");
            }
            // Its fault: its verdict is had, and paid for.
            Checked::Refused(why) => self.refuse(suite, digest, &why, paying),
            // The hub's fault, or not hers alone: tried again, as a check
            // cut short is, [`ATTEMPTS`] times at most.
            Checked::Unfinished(e) => {
                tracing::error!(setup = %hex(digest), "its check did not finish: {e:#}")
            }
            // The hub's alone: not counted.
            Checked::Unstarted(e) => {
                tracing::error!(setup = %hex(digest), "its check did not start: {e:#}");
                if let Err(e) = count(attempts) {
                    tracing::error!(setup = %hex(digest), "its attempts: {e:#}");
                }
            }
        }
    }

    /// Check setup `digest` of `curve` against SP1's `circuit`.
    fn check(&self, curve: &Curve, digest: &[u8; 32], circuit: &Path) -> Checked {
        let dir = self.dir_of(curve.suite, digest);
        let keys = dir.join("keys");
        let _ = std::fs::remove_dir_all(&keys);
        let mut command = std::process::Command::new(&curve.verifier);
        command.arg("verify").arg(circuit).arg(&dir).arg(&keys);
        let logged = (|| -> std::io::Result<()> {
            let log = std::fs::File::create(dir.join("verify.log"))?;
            command.stdout(log.try_clone()?).stderr(log);
            Ok(())
        })();
        if let Err(e) = logged {
            return Checked::Unstarted(anyhow::Error::new(e).context("its log"));
        }
        let status = match run_bounded(command, self.limits) {
            Ok(Ok(status)) => status,
            Ok(Err(e)) => return Checked::Unfinished(e),
            Err(e) => return Checked::Unstarted(e),
        };
        let said = std::fs::read_to_string(dir.join("verify.log")).unwrap_or_default();
        let last = said.lines().last().unwrap_or("").trim().to_owned();
        match status.code() {
            Some(0) => {}
            Some(VERIFY_REFUSED) => {
                return Checked::Refused(format!(
                    "its transcript does not verify ({status}): {last}"
                ))
            }
            // A fault of the machine (1: a file it could not read or
            // write), a crash (2, as Go's runtime exits, out of its memory
            // too), or killed.
            _ => {
                return Checked::Unfinished(anyhow::anyhow!(
                    "{} verify ended {status}: {last}",
                    match curve.suite {
                        Suite::Bn254 => "licash-setup",
                        Suite::Bls12_381 => &curve.verifier,
                    }
                ))
            }
        }
        match key_at_keys(curve.suite, &keys) {
            Ok(key) if key.digest() == *digest => Checked::Verified,
            Ok(key) => Checked::Refused(format!(
                "its transcript is of another key, {}",
                hex(&key.digest())
            )),
            Err(e) => Checked::Unfinished(e),
        }
    }

    /// Install setup `digest`'s keys as SP1 proves with them, then drop its
    /// transcript.
    fn install(&self, suite: Suite, digest: &[u8; 32]) -> Result<()> {
        let curve = self.curve(suite).context("no setup on this curve")?;
        let dir = self.dir_of(suite, digest);
        let mut command = std::process::Command::new(&curve.installer);
        command
            .arg("setup-install")
            .arg(dir.join("keys"))
            .arg(self.installed(suite, digest));
        if suite == Suite::Bls12_381 {
            command.arg(&curve.circuit).args(["--suite", "bls12-381"]);
        }
        let status = command
            .status()
            .with_context(|| format!("run {}", curve.installer))?;
        if !status.success() {
            bail!("{} setup-install: {status}", curve.installer);
        }
        let key = key_at(suite, &self.installed(suite, digest))?;
        if key.digest() != *digest {
            // Never: its keys were checked.
            self.fail(
                suite,
                digest,
                "its keys installed are of another key",
                false,
            );
            return Ok(());
        }
        for part in Part::ALL {
            let _ = std::fs::remove_file(dir.join(part.file()));
        }
        tracing::info!(setup = %hex(digest), "a holder's setup installed: its test proof next");
        Ok(())
    }

    /// The setups installed, not ready and not refused: for the prover to
    /// test ([`super::prover`]). Not one whose state, or whose count of
    /// test proofs, is not read: none is made of it until it is.
    pub fn to_test(&self) -> Vec<Id> {
        let all = self.all().unwrap_or_default();
        all.into_iter()
            .filter(|(suite, d)| matches!(self.state(*suite, d), Ok(Status::Testing)))
            .filter(|(suite, d)| counted(&self.dir_of(*suite, d).join("tests")).is_ok())
            .collect()
    }

    /// The test proof of setup `digest` at `proof` (its `proof.json`),
    /// of `program`: ready if it verifies under the setup's key, else
    /// refused.
    pub fn tested(&self, suite: Suite, digest: &[u8; 32], program: &[u8; 32], proof: &Path) {
        let verified = (|| -> Result<()> {
            let key = key_at(suite, &self.installed(suite, digest))?;
            let json: serde_json::Value = serde_json::from_slice(&std::fs::read(proof)?)?;
            let field = |name: &str| -> Result<Vec<u8>> {
                Ok(::hex::decode(
                    json[name].as_str().with_context(|| format!("no {name}"))?,
                )?)
            };
            if field("image_id")? != program {
                bail!("a test proof of another program");
            }
            let kind = lichen_babe::statement::Kind::Sp1Own(*program, Arc::new(key));
            let seal = lichen_babe::statement::proof_from_seal(kind.suite(), &field("seal")?)?;
            if !kind.verify(&field("journal")?, &seal) {
                bail!("a proof under its keys does not verify under its key");
            }
            Ok(())
        })();
        match verified {
            Ok(()) => match write_whole(&self.dir_of(suite, digest).join("ready"), b"") {
                Ok(()) => tracing::info!(setup = %hex(digest), "a holder's setup ready"),
                Err(e) => tracing::error!(setup = %hex(digest), "its readiness not kept: {e:#}"),
            },
            Err(e) => {
                self.fail(suite, digest, &format!("its test proof: {e:#}"), true);
            }
        }
    }

    /// A test proof of setup `digest` failed: whether to try again (else
    /// refused, after [`TESTS`]). Not where its count is not read, which
    /// is left as it is: it may have had them ([`Setups::to_test`]).
    pub fn test_failed(&self, suite: Suite, digest: &[u8; 32]) -> bool {
        let path = self.dir_of(suite, digest).join("tests");
        let tests = match counted(&path) {
            Ok(tests) => tests.saturating_add(1),
            Err(e) => {
                tracing::error!(
                    setup = %hex(digest),
                    "its test proof failed, not counted: {e:#}"
                );
                return false;
            }
        };
        let _ = write_whole(&path, tests.to_string().as_bytes());
        if tests >= TESTS {
            self.fail(
                suite,
                digest,
                &format!(
                    "its test proof failed {tests} times: see {}/{}/test/prover.log",
                    dir_name(suite),
                    hex(digest)
                ),
                true,
            );
            return false;
        }
        true
    }
}

/// What `licash-setup verify` exits with for a transcript it refuses: any
/// other failure is of the machine checking it.
const VERIFY_REFUSED: i32 = 3;

/// The end of a setup's check.
enum Checked {
    /// Its transcript verifies, of its key: `keys/`.
    Verified,
    /// Its fault: refused for good.
    Refused(String),
    /// It ran and did not finish (out of time, crashed, a file it could not
    /// read or write): tried again, [`ATTEMPTS`] times at most.
    Unfinished(anyhow::Error),
    /// It could not start: the hub's to mend, not counted.
    Unstarted(anyhow::Error),
}

/// The room promised to a part admitted ([`Setups::admit`]), in
/// [`Busy::promised`] until dropped: kept until its upload ends.
#[must_use = "the room of a part admitted is promised until it is dropped"]
pub(super) struct Promised<'a> {
    setups: &'a Setups,
    key: (Id, Part),
}

impl Drop for Promised<'_> {
    fn drop(&mut self) {
        let mut busy = self.setups.busy();
        if let Some(at) = busy.promised.iter().position(|k| *k == self.key) {
            busy.promised.swap_remove(at);
        }
    }
}

/// An upload under way of a part, in [`Busy::uploading`] until dropped:
/// its `.part` unlinked first unless kept, so that one cut short (its
/// time up) holds nothing back, its writer writing to no file of the next.
struct Uploading<'a> {
    setups: &'a Setups,
    key: (Id, Part),
    part: PathBuf,
}

impl Drop for Uploading<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.part);
        self.setups.busy().uploading.retain(|key| *key != self.key);
    }
}

/// The parts of the transcript at `dir` held whole: an error if of one
/// that is not told, or if one is there that its check could not read
/// (no file is in its place, which is not opened to tell, or it does not
/// open).
fn held(dir: &Path) -> std::io::Result<Vec<Part>> {
    let mut parts = Vec::new();
    for part in Part::ALL {
        let path = dir.join(part.file());
        let file = match std::fs::metadata(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if !file.is_file() {
            return Err(std::io::Error::other(format!("{} is no file", part.file())));
        }
        match std::fs::File::open(&path) {
            Ok(_) => parts.push(part),
            // Dropped meanwhile.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(parts)
}

/// The key a check derived, at `keys`.
fn key_at_keys(suite: Suite, keys: &Path) -> Result<Key> {
    let bytes = std::fs::read(keys.join("groth16_vk.bin")).context("no verifying key derived")?;
    crate::setup::key(suite, &bytes)
}

/// The key of the setup installed at `dir`.
fn key_at(suite: Suite, dir: &Path) -> Result<Key> {
    key_at_keys(suite, &dir.join(CIRCUIT_VERSION))
}

/// Run `command` within `limits`: its address space bounded, and killed
/// once its time is up. Err if it could not start; its status, or why it
/// has none, else.
fn run_bounded(
    mut command: std::process::Command,
    limits: Limits,
) -> Result<Result<std::process::ExitStatus>> {
    // Go's collector does not see the bound: told three quarters of it (the
    // rest for what is not its heap), it collects harder near it rather
    // than crash at it. The operator's own `GOMEMLIMIT` stands.
    if std::env::var_os("GOMEMLIMIT").is_none() {
        command.env(
            "GOMEMLIMIT",
            format!("{}MiB", (limits.memory / 4 * 3) >> 20),
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let memory = limits.memory;
        // SAFETY: setrlimit is async-signal-safe; nothing is allocated.
        unsafe {
            command.pre_exec(move || {
                let limit = rustix::process::Rlimit {
                    current: Some(memory),
                    maximum: Some(memory),
                };
                rustix::process::setrlimit(rustix::process::Resource::As, limit)
                    .map_err(std::io::Error::from)
            });
        }
    }
    let mut child = command.spawn().context("run licash-setup")?;
    let until = Instant::now() + limits.time;
    Ok(loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(e) => break Err(e.into()),
        }
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            break Err(anyhow::anyhow!(
                "its check took longer than {} h",
                limits.time.as_secs() / 3600
            ));
        }
        std::thread::sleep(Duration::from_secs(1));
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A program at `dir` that exits `code`, as a verifier.
    fn exits(dir: &Path, code: i32) -> String {
        let path = dir.join(format!("exit-{code}.sh"));
        std::fs::write(&path, format!("#!/bin/sh\nexit {code}\n")).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path.to_str().unwrap().into()
    }

    /// A check is told to collect its heap within three quarters of its
    /// memory, unless the hub's operator says otherwise.
    #[test]
    fn a_check_is_told_its_memory() {
        let dir = tempfile::tempdir().unwrap();
        let said = dir.path().join("said");
        let path = dir.path().join("say.sh");
        let script = format!("#!/bin/sh\necho \"$GOMEMLIMIT\" > {}\n", said.display());
        std::fs::write(&path, script).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        let limits = Limits {
            memory: 64 << 30,
            time: Duration::from_secs(60),
        };
        let status = run_bounded(std::process::Command::new(&path), limits);
        assert!(status.unwrap().unwrap().success());
        let expected = std::env::var("GOMEMLIMIT").unwrap_or_else(|_| "49152MiB".into());
        assert_eq!(std::fs::read_to_string(said).unwrap().trim(), expected);
    }

    /// A check's memory is 64 GiB unless told, a value not read 64 too;
    /// where setups on BLS12-381 are taken, 96 unless told, and less, or a
    /// value not read, refuses the start, naming why.
    #[test]
    fn a_check_on_bls12_381_is_bounded_by_96_gib_at_least() {
        let limits = |memory: Option<&str>, bls12_381: bool| {
            Limits::from_env(
                |name| match name {
                    "LICASH_SETUP_MEMORY_GB" => memory.map(String::from),
                    _ => None,
                },
                bls12_381,
            )
        };
        let gib = |memory, bls12_381| limits(memory, bls12_381).unwrap().memory >> 30;
        let overflow = u64::MAX.to_string();
        // The last but one as a value not of Unicode reads.
        let not_read = [
            "lots",
            "96GiB",
            "96.5",
            "-96",
            " 96",
            "9\u{FFFD}6",
            &overflow,
        ];
        for absent in [None, Some("")] {
            assert_eq!(gib(absent, false), 64);
            assert_eq!(gib(absent, true), 96);
        }
        for told in ["96", "97", "128", "1024"] {
            assert_eq!(gib(Some(told), false), told.parse::<u64>().unwrap());
            assert_eq!(gib(Some(told), true), told.parse::<u64>().unwrap());
        }
        for less in ["95", "64", "8", "0"] {
            assert_eq!(gib(Some(less), false), less.parse::<u64>().unwrap());
        }
        for wrong in not_read {
            assert_eq!(gib(Some(wrong), false), 64);
        }
        for refused in ["95", "64", "8", "0"].into_iter().chain(not_read) {
            let why = format!("{:#}", limits(Some(refused), true).unwrap_err());
            for said in [
                format!("LICASH_SETUP_MEMORY_GB={refused:?}"),
                "by 96 (GiB) or more".into(),
                "67.2 GiB".into(),
                "docs/sp1.md".into(),
            ] {
                assert!(why.contains(&said), "{why}");
            }
        }
        for bls12_381 in [false, true] {
            let time = limits(None, bls12_381).unwrap().time;
            assert_eq!(time, Duration::from_secs(12 * 3600));
        }
    }

    /// Setups of a disk without limit, whatever the host's: a test of
    /// room sets its own.
    fn setups(dir: &Path, verifier: &str, installer: &str) -> Arc<Setups> {
        let public = dir.join("public");
        std::fs::create_dir_all(&public).unwrap();
        std::fs::write(public.join("groth16_circuit.bin"), b"circuit").unwrap();
        let limits = Limits {
            memory: 1 << 30,
            time: Duration::from_secs(60),
        };
        let mut s = Setups::with(dir, verifier.into(), installer.into(), public, limits).unwrap();
        Arc::get_mut(&mut s).unwrap().free = |_| Ok(u64::MAX);
        s
    }

    /// Setup `digest` paid for by the spend `proposal` (its byte).
    fn paid_by(s: &Setups, digest: &[u8; 32], proposal: u8) {
        s.pay(BN, digest, &[proposal; 32]).unwrap();
    }

    /// Why the spend `proposal` (its byte), posted for setup `digest`, is
    /// said to buy no check of it.
    fn used(s: &Setups, digest: &[u8; 32], proposal: u8) -> &'static str {
        match s.pay(BN, digest, &[proposal; 32]) {
            Err(NotPaid::Used(why)) => why,
            other => panic!("not said used: {other:?}"),
        }
    }

    /// An upload is taken only of a setup paid for, and of a size SP1's
    /// circuit's may be: one not paid for is told so (402), and is
    /// unpaid whatever it holds.
    #[test]
    fn an_upload_is_taken_of_a_setup_paid_for() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let d = [7; 32];
        let len = Some(*Part::Phase1.sizes(BN).start());
        let refused = |r: Result<Promised<'_>, Refused>| r.err().expect("refused");
        let unpaid = refused(s.admit(BN, &d, Part::Phase1, len));
        assert_eq!(unpaid.status, axum::http::StatusCode::PAYMENT_REQUIRED);
        assert!(unpaid.reason.contains("not paid"), "{}", unpaid.reason);
        assert_eq!(s.status(BN, &d).unwrap(), Status::Unpaid);
        assert!(!s.dir_of(BN, &d).exists());
        paid_by(&s, &d, 1);
        assert_eq!(s.status(BN, &d).unwrap(), Status::Absent);
        // Of a size it may be only.
        assert!(refused(s.admit(BN, &d, Part::Phase1, None))
            .reason
            .contains("length"));
        let of_10 = refused(s.admit(BN, &d, Part::Phase1, Some(10)));
        assert!(of_10.reason.contains("of 10 bytes"), "{}", of_10.reason);
        assert_eq!(s.status(BN, &d).unwrap(), Status::Absent);
        drop(s.admit(BN, &d, Part::Phase1, len).unwrap());
        assert_eq!(
            s.status(BN, &d).unwrap(),
            Status::Uploading { parts: vec![] }
        );
        // Again: the same setup. Another, not paid for, is not taken.
        drop(s.admit(BN, &d, Part::Phase1, len).unwrap());
        let other = refused(s.admit(BN, &[8; 32], Part::Phase1, len));
        assert_eq!(other.status, axum::http::StatusCode::PAYMENT_REQUIRED);
    }

    /// A spend pays one setup, once: again for that one it is told so;
    /// for another it is refused. The payment is kept beside the setup,
    /// not in it.
    #[test]
    fn a_spend_pays_one_setup() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let (d, e) = ([7; 32], [8; 32]);
        paid_by(&s, &d, 1);
        // Again, as a holder whose answer was lost asks it.
        paid_by(&s, &d, 1);
        assert!(s.paid(BN, &d).unwrap());
        let another = used(&s, &e, 1);
        assert!(another.contains("another setup"), "{another}");
        assert!(!s.paid(BN, &e).unwrap());
        assert_eq!(s.status(BN, &e).unwrap(), Status::Unpaid);
        // Its payment survives its upload dropped.
        let len = Some(*Part::Phase1.sizes(BN).start());
        drop(s.admit(BN, &d, Part::Phase1, len).unwrap());
        std::fs::remove_dir_all(s.dir_of(BN, &d)).unwrap();
        assert!(s.paid(BN, &d).unwrap());
        assert_eq!(s.status(BN, &d).unwrap(), Status::Absent);
        // The same spend, a stop after `payments/` kept it: completed.
        let f = [9; 32];
        write_whole(&s.payment_of(&[2; 32]), hex(&f).as_bytes()).unwrap();
        assert!(!s.paid(BN, &f).unwrap());
        paid_by(&s, &f, 2);
        assert!(s.paid(BN, &f).unwrap());
    }

    /// One payment buys one verdict: a transcript that does not verify
    /// uses it up, a hub's failure or an idle drop does not.
    #[test]
    fn a_refused_transcript_uses_up_its_payment() {
        let d = [7; 32];
        let queued = |verifier: &dyn Fn(&Path) -> String| {
            let tmp = tempfile::tempdir().unwrap();
            let s = setups(tmp.path(), &verifier(tmp.path()), "false");
            paid_by(&s, &d, 1);
            let dir = s.dir_of(BN, &d);
            std::fs::create_dir_all(&dir).unwrap();
            for part in Part::ALL {
                std::fs::write(dir.join(part.file()), b"x").unwrap();
            }
            (tmp, s)
        };
        // Refused: used up, its spend still recorded: no other setup, nor
        // this one again, is paid for by it.
        let (_tmp, s) = queued(&|dir| exits(dir, VERIFY_REFUSED));
        s.round().unwrap();
        assert!(matches!(s.status(BN, &d).unwrap(), Status::Failed { .. }));
        assert!(!s.paid(BN, &d).unwrap());
        let again = used(&s, &d, 1);
        assert!(again.contains("pay again"), "{again}");
        let other = used(&s, &[8; 32], 1);
        assert!(other.contains("another setup"), "{other}");
        // Paid for again, by another spend, once the operator took it again.
        std::fs::remove_dir_all(s.dir_of(BN, &d)).unwrap();
        assert_eq!(s.status(BN, &d).unwrap(), Status::Unpaid);
        paid_by(&s, &d, 2);
        assert_eq!(s.status(BN, &d).unwrap(), Status::Absent);
        // The hub's failure (a crash, twice): kept, as a check never
        // had is not paid for twice.
        let (_tmp, s) = queued(&|dir| exits(dir, 2));
        for _ in 0..3 {
            s.round().unwrap();
        }
        assert!(matches!(s.status(BN, &d).unwrap(), Status::Failed { .. }));
        assert!(s.paid(BN, &d).unwrap());
    }

    /// A spend is said to buy no check of a setup only where its record
    /// reads so: of that setup's check, had, or of another setup, its check
    /// had or not. A record that reads otherwise, or is not read, says
    /// nothing of the spend: the hub cannot serve, takes no payment by it
    /// and leaves the record as it is.
    #[test]
    fn a_spend_is_said_used_only_where_its_record_reads_so() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let (d, e) = ([0xa7; 32], [0xb8; 32]);
        let record = |proposal: u8, of: &[u8]| {
            std::fs::write(s.payment_of(&[proposal; 32]), of).unwrap();
        };
        record(1, format!("{} used", hex(&d)).as_bytes());
        assert!(used(&s, &d, 1).contains("pay again"));
        record(2, hex(&e).as_bytes());
        assert!(used(&s, &d, 2).contains("another setup"));
        record(3, format!("{} used", hex(&e)).as_bytes());
        assert!(used(&s, &d, 3).contains("another setup"));
        let unserved = |proposal: u8| match s.pay(BN, &d, &[proposal; 32]) {
            Err(NotPaid::Refused(refused)) => {
                assert_eq!(
                    refused.status,
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    "{}",
                    refused.reason
                );
                assert!(!s.paid(BN, &d).unwrap());
            }
            other => panic!("a record not read was acted on: {other:?}"),
        };
        let unread: [Vec<u8>; 10] = [
            Vec::new(),
            b"used".to_vec(),
            hex(&d)[..63].into(),
            format!("{}0", hex(&d)).into(),
            hex(&d).to_uppercase().into(),
            format!("{}\n", hex(&d)).into(),
            format!("{} used\n", hex(&d)).into(),
            format!("{}  used", hex(&e)).into(),
            format!("{} spent", hex(&e)).into(),
            [hex(&d).as_bytes(), &[0xff]].concat(),
        ];
        for of in unread {
            record(4, &of);
            unserved(4);
            assert_eq!(std::fs::read(s.payment_of(&[4; 32])).unwrap(), of);
        }
        std::fs::create_dir(s.payment_of(&[5; 32])).unwrap();
        unserved(5);
        // Its own record, a stop having kept no more: the payment it is.
        record(6, hex(&d).as_bytes());
        paid_by(&s, &d, 6);
        assert!(s.paid(BN, &d).unwrap());
    }

    /// What a payment by the spend `proposal` (its byte), posted for setup
    /// `digest` on `suite`, is answered, and whether its spend was released.
    fn posted(
        s: &Setups,
        suite: Suite,
        digest: &[u8; 32],
        proposal: u8,
    ) -> (Result<(), NotPaid>, bool) {
        let mut released = false;
        let answer = s.pay_once(suite, digest, || {
            released = true;
            Ok([proposal; 32])
        });
        (answer, released)
    }

    /// The status `answer` is refused with.
    fn refusal<T>(answer: Result<T, impl Into<NotPaid>>) -> axum::http::StatusCode {
        match answer.map(drop).map_err(Into::into) {
            Err(NotPaid::Refused(refused)) => refused.status,
            other => panic!("not refused: {other:?}"),
        }
    }

    /// `paid/<digest>`: the spend that paid for the setup's check.
    fn marker(s: &Setups, suite: Suite, digest: &[u8; 32]) -> PathBuf {
        s.data.join(dir_name(suite)).join("paid").join(hex(digest))
    }

    /// Setup `digest` on `suite`, both parts of its transcript there.
    fn whole(s: &Setups, suite: Suite, digest: &[u8; 32]) {
        let dir = s.dir_of(suite, digest);
        std::fs::create_dir_all(&dir).unwrap();
        for part in Part::ALL {
            std::fs::write(dir.join(part.file()), b"x").unwrap();
        }
    }

    fn attempts(s: &Setups, suite: Suite, digest: &[u8; 32]) -> Option<String> {
        std::fs::read_to_string(s.dir_of(suite, digest).join("attempts")).ok()
    }

    const UNAVAILABLE: axum::http::StatusCode = axum::http::StatusCode::SERVICE_UNAVAILABLE;
    const UNPAID: axum::http::StatusCode = axum::http::StatusCode::PAYMENT_REQUIRED;

    /// One payment buys one verdict wherever the hub stopped as it used it
    /// up: the record of its spend, once it reads used, says so whatever
    /// marker is left. The setup taken again by the operator is not paid
    /// for: its spend again is said used, another pays for it.
    #[test]
    fn a_payment_used_up_buys_no_check_whatever_marker_is_left() {
        let (d, p) = ([7; 32], [1; 32]);
        for suite in [BN, BLS] {
            let len = Some(*Part::Phase1.sizes(suite).start());
            // The hub stopped once the record was rewritten, the marker left,
            // or once the marker was dropped too.
            for left in [true, false] {
                let tmp = tempfile::tempdir().unwrap();
                let s = both(tmp.path(), ["false", "false"], ["false", "false"]);
                s.pay(suite, &d, &p).unwrap();
                std::fs::create_dir_all(s.dir_of(suite, &d)).unwrap();
                let why = b"its transcript does not verify";
                std::fs::write(s.dir_of(suite, &d).join("failed"), why).unwrap();
                std::fs::write(s.payment_of(&p), format!("{} used", named(suite, &d))).unwrap();
                if !left {
                    std::fs::remove_file(marker(&s, suite, &d)).unwrap();
                }
                assert!(!s.paid(suite, &d).unwrap(), "{left}");
                // Taken again, as docs/hub.md tells its operator.
                std::fs::remove_dir_all(s.dir_of(suite, &d)).unwrap();
                assert_eq!(s.status(suite, &d).unwrap(), Status::Unpaid, "{left}");
                assert_eq!(refusal(s.admit(suite, &d, Part::Phase1, len)), UNPAID);
                let (again, _) = posted(&s, suite, &d, 1);
                assert!(
                    matches!(again, Err(NotPaid::Used(why)) if why.contains("pay again")),
                    "{left}: {again:?}"
                );
                assert_eq!(s.status(suite, &d).unwrap(), Status::Unpaid, "{left}");
                let (other, released) = posted(&s, suite, &d, 2);
                assert!(other.is_ok() && released, "{left}: {other:?}");
                assert_eq!(s.status(suite, &d).unwrap(), Status::Absent, "{left}");
                assert_eq!(
                    std::fs::read_to_string(marker(&s, suite, &d)).unwrap(),
                    hex(&[2; 32])
                );
                drop(s.admit(suite, &d, Part::Phase1, len).unwrap());
            }
        }
    }

    /// A refusal is kept only once its payment is used up: where the
    /// record of its spend cannot be rewritten, the transcript is not
    /// refused nor deleted and the payment stands, the check the hub's to
    /// have again.
    #[test]
    fn a_refusal_is_not_kept_before_its_payment_is_used_up() {
        let (d, p) = ([7; 32], [1; 32]);
        for suite in [BN, BLS] {
            let tmp = tempfile::tempdir().unwrap();
            let refuses = exits(tmp.path(), VERIFY_REFUSED);
            let s = both(tmp.path(), [&refuses, &refuses], ["false", "false"]);
            s.pay(suite, &d, &p).unwrap();
            whole(&s, suite, &d);
            // What `write_whole` writes to before it renames: in its way.
            let in_the_way = s.payment_of(&p).with_extension("tmp");
            std::fs::create_dir(&in_the_way).unwrap();
            s.round().unwrap();
            assert_eq!(s.status(suite, &d).unwrap(), Status::Queued);
            assert_eq!(held(&s.dir_of(suite, &d)).unwrap().len(), Part::ALL.len());
            assert_eq!(
                std::fs::read_to_string(s.payment_of(&p)).unwrap(),
                named(suite, &d)
            );
            assert!(s.paid(suite, &d).unwrap());
            // Mended: checked again, refused, and its payment used up.
            std::fs::remove_dir(&in_the_way).unwrap();
            s.round().unwrap();
            assert!(matches!(
                s.status(suite, &d).unwrap(),
                Status::Failed { .. }
            ));
            assert_eq!(attempts(&s, suite, &d).as_deref(), Some("2"));
            assert_eq!(
                std::fs::read_to_string(s.payment_of(&p)).unwrap(),
                format!("{} used", named(suite, &d))
            );
            assert!(!marker(&s, suite, &d).exists());
            assert!(!s.paid(suite, &d).unwrap());
        }
    }

    /// A transcript whole on a payment used up is one the hub refused,
    /// stopping before it kept the refusal, or one a hub before took on
    /// that payment: which, is not told. It is not checked, nor refused,
    /// and no other payment is taken for it, until its operator has it
    /// taken again.
    #[test]
    fn a_transcript_whole_on_a_payment_used_up_waits_for_the_operator() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), &exits(tmp.path(), VERIFY_REFUSED), "false");
        let (d, p) = ([7; 32], [1; 32]);
        paid_by(&s, &d, 1);
        whole(&s, BN, &d);
        std::fs::write(s.dir_of(BN, &d).join("attempts"), b"1").unwrap();
        std::fs::write(s.payment_of(&p), format!("{} used", hex(&d))).unwrap();
        for _ in 0..3 {
            s.round().unwrap();
        }
        assert_eq!(attempts(&s, BN, &d).as_deref(), Some("1"));
        assert_eq!(refusal(s.status(BN, &d)), UNAVAILABLE);
        assert_eq!(held(&s.dir_of(BN, &d)).unwrap().len(), Part::ALL.len());
        let (other, released) = posted(&s, BN, &d, 2);
        assert_eq!(refusal(other), UNAVAILABLE);
        assert!(!released);
        assert!(!s.payment_of(&[2; 32]).exists());
        // Taken again: paid for again, by another spend.
        std::fs::remove_dir_all(s.dir_of(BN, &d)).unwrap();
        assert_eq!(s.status(BN, &d).unwrap(), Status::Unpaid);
        let (other, released) = posted(&s, BN, &d, 2);
        assert!(other.is_ok() && released, "{other:?}");
        assert_eq!(s.status(BN, &d).unwrap(), Status::Absent);
    }

    /// A marker or a record of its spend that is not read, or that do not
    /// agree, say neither that a setup is paid for nor that it is not: its
    /// status, an upload and a payment are answered unavailable, no spend
    /// released; no check starts on it, and nothing of the two is changed.
    #[test]
    fn a_payment_that_is_not_read_is_neither_paid_nor_unpaid() {
        let (d, e, p) = ([7; 32], [8; 32], [1; 32]);
        type Damage = fn(&Path, &Path);
        let other_setup: Damage = |_, record| std::fs::write(record, hex(&[8; 32])).unwrap();
        let cases: [(&str, Damage); 6] = [
            ("a marker that is a directory", |marker, _| {
                std::fs::remove_file(marker).unwrap();
                std::fs::create_dir(marker).unwrap();
            }),
            ("a marker naming no spend", |marker, _| {
                std::fs::write(marker, b"a spend").unwrap();
            }),
            ("a marker naming a spend of no record", |_, record| {
                std::fs::remove_file(record).unwrap();
            }),
            ("a record of another setup", other_setup),
            ("a record not as the hub writes one", |_, record| {
                std::fs::write(record, b"paid").unwrap();
            }),
            ("a record that is a directory", |_, record| {
                std::fs::remove_file(record).unwrap();
                std::fs::create_dir(record).unwrap();
            }),
        ];
        let kept = |path: &Path| (path.is_dir(), std::fs::read(path).ok());
        for ((case, damage), suite) in cases.into_iter().flat_map(|c| [(c, BN), (c, BLS)]) {
            let tmp = tempfile::tempdir().unwrap();
            let refuses = exits(tmp.path(), VERIFY_REFUSED);
            let s = both(tmp.path(), [&refuses, &refuses], ["false", "false"]);
            let len = Some(*Part::Phase1.sizes(suite).start());
            let case = format!("{suite:?}: {case}");
            s.pay(suite, &d, &p).unwrap();
            damage(&marker(&s, suite, &d), &s.payment_of(&p));
            let before = (kept(&marker(&s, suite, &d)), kept(&s.payment_of(&p)));
            assert_eq!(refusal(s.status(suite, &d)), UNAVAILABLE, "{case}");
            assert_eq!(
                refusal(s.admit(suite, &d, Part::Phase1, len)),
                UNAVAILABLE,
                "{case}"
            );
            let (other, released) = posted(&s, suite, &d, 2);
            assert_eq!(refusal(other), UNAVAILABLE, "{case}");
            assert!(!released, "{case}");
            assert_eq!(refusal(s.pay(suite, &d, &[2; 32])), UNAVAILABLE, "{case}");
            assert!(!s.payment_of(&[2; 32]).exists(), "{case}");
            // An upload of it left idle, which its holder cannot go on
            // with, is not dropped.
            let part = s.dir_of(suite, &d).join(Part::Phase1.file());
            std::fs::create_dir_all(s.dir_of(suite, &d)).unwrap();
            std::fs::write(&part, b"x").unwrap();
            aged(&s.dir_of(suite, &d), 2 * IDLE);
            s.round().unwrap();
            assert!(part.exists(), "{case}");
            // Whole: not checked, and not refused.
            whole(&s, suite, &d);
            for _ in 0..3 {
                s.round().unwrap();
            }
            assert_eq!(attempts(&s, suite, &d), None, "{case}");
            assert_eq!(refusal(s.status(suite, &d)), UNAVAILABLE, "{case}");
            assert_eq!(held(&s.dir_of(suite, &d)).unwrap().len(), Part::ALL.len());
            let after = (kept(&marker(&s, suite, &d)), kept(&s.payment_of(&p)));
            assert_eq!(before, after, "{case}");
            // Another setup is served as ever.
            assert_eq!(s.status(suite, &e).unwrap(), Status::Unpaid, "{case}");
        }
    }

    /// A refusal uses up the payment its check began on: one taken while
    /// a transcript taken unpaid (an upload from before payments) is
    /// checked is not used up by that check.
    #[test]
    fn a_refusal_uses_up_the_payment_its_check_began_on() {
        let (d, q) = ([7; 32], [2; 32]);
        for suite in [BN, BLS] {
            let tmp = tempfile::tempdir().unwrap();
            // A check during which the spend `q` is recorded as paying for
            // the setup, as `Setups::pay` does it, and that refuses it.
            let verifier = tmp.path().join("paid-meanwhile.sh");
            let script = format!(
                "#!/bin/sh\nprintf %s {record} > \"$3/../../setups/payments/{q}\"\n\
                 printf %s {q} > \"$3/../paid/{d}\"\nexit {VERIFY_REFUSED}\n",
                d = hex(&d),
                q = hex(&q),
                record = named(suite, &d),
            );
            std::fs::write(&verifier, script).unwrap();
            let mut perms = std::fs::metadata(&verifier).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
            std::fs::set_permissions(&verifier, perms).unwrap();
            let verifier = verifier.to_str().unwrap();
            let s = both(tmp.path(), [verifier, verifier], ["false", "false"]);
            whole(&s, suite, &d);
            s.round().unwrap();
            assert!(matches!(
                s.status(suite, &d).unwrap(),
                Status::Failed { .. }
            ));
            assert_eq!(
                std::fs::read_to_string(s.payment_of(&q)).unwrap(),
                named(suite, &d)
            );
            assert!(s.paid(suite, &d).unwrap());
        }
    }

    /// `dir` and what it holds, each last written `by` ago.
    fn aged(dir: &Path, by: Duration) {
        let age = |path: &Path| {
            let f = std::fs::File::open(path).unwrap();
            f.set_modified(SystemTime::now() - by).unwrap();
        };
        if dir.is_dir() {
            for entry in std::fs::read_dir(dir).unwrap() {
                age(&entry.unwrap().path());
            }
        }
        age(dir);
    }

    /// What is under `dir`, and what each file holds.
    fn tree(dir: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let mut found = vec![(dir.to_owned(), std::fs::read(dir).ok())];
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries {
                found.extend(tree(&entry.unwrap().path()));
            }
        }
        found.sort();
        found
    }

    /// Give `path` the permissions `mode`. With none (0), whether that
    /// keeps this process from reading it: it does not keep root.
    fn locked(path: &Path, mode: u32) -> bool {
        let mut perms = std::fs::metadata(path).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, mode);
        std::fs::set_permissions(path, perms).unwrap();
        mode != 0 || (std::fs::read(path).is_err() && std::fs::read_dir(path).is_err())
    }

    /// Setup `digest` installed, its test proof to make.
    fn installed(s: &Setups, suite: Suite, digest: &[u8; 32]) {
        let keys = s.installed(suite, digest).join(CIRCUIT_VERSION);
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::write(keys.join(".complete"), b"").unwrap();
    }

    /// A setup whose state is there and is not read is not taken for an
    /// upload begun: nothing of it is dropped as idle, no check of it
    /// starts, and its status, an upload and a payment are answered
    /// unavailable, no spend released. It holds its place meanwhile.
    #[test]
    fn a_setup_whose_state_is_not_read_waits_for_the_operator() {
        let d = [7; 32];
        // What is made of the setup's directory, and what of it (itself,
        // if nothing is named) is then kept from being read, if anything.
        type Made = fn(&Path);
        let cases: [(&str, Made, Option<String>); 10] = [
            (
                "a refusal that is a directory",
                |dir| std::fs::create_dir(dir.join("failed")).unwrap(),
                None,
            ),
            (
                "a refusal that is no text",
                |dir| std::fs::write(dir.join("failed"), [0xff, 0xfe]).unwrap(),
                None,
            ),
            (
                "a refusal not to be read",
                |dir| std::fs::write(dir.join("failed"), b"its check was cut short twice").unwrap(),
                Some("failed".into()),
            ),
            (
                "a transcript whole, a part of it not to be read",
                |dir| {
                    for part in Part::ALL {
                        std::fs::write(dir.join(part.file()), b"x").unwrap();
                    }
                },
                Some(Part::Phase1.file()),
            ),
            (
                "a directory where it is marked checked",
                |dir| std::fs::create_dir(dir.join("verified")).unwrap(),
                None,
            ),
            (
                "a directory where its keys are marked installed",
                |dir| {
                    let version = dir.join("sp1").join(CIRCUIT_VERSION);
                    std::fs::create_dir_all(version.join(".complete")).unwrap();
                },
                None,
            ),
            (
                "a directory where it is marked ready",
                |dir| std::fs::create_dir(dir.join("ready")).unwrap(),
                None,
            ),
            (
                "a part that is a directory",
                |dir| {
                    std::fs::write(dir.join(Part::Phase2.file()), b"x").unwrap();
                    std::fs::create_dir(dir.join(Part::Phase1.file())).unwrap();
                },
                None,
            ),
            (
                "a ready setup not to be read",
                |dir| std::fs::write(dir.join("ready"), b"").unwrap(),
                Some(String::new()),
            ),
            (
                "a file in its directory's place",
                |dir| {
                    std::fs::remove_dir_all(dir).unwrap();
                    std::fs::write(dir, b"").unwrap();
                },
                None,
            ),
        ];
        let cases = cases
            .iter()
            .flat_map(|c| [(c, BN), (c, BLS)])
            .map(|((case, made, kept_from), suite)| (case, made, kept_from.clone(), suite));
        for (case, made, kept_from, suite) in cases {
            let tmp = tempfile::tempdir().unwrap();
            let fails = exits(tmp.path(), 2);
            let s = both(tmp.path(), [&fails, &fails], ["false", "false"]);
            let len = Some(*Part::Phase1.sizes(suite).start());
            let case = format!("{suite:?}: {case}");
            let dir = s.dir_of(suite, &d);
            std::fs::create_dir_all(dir.join("keys")).unwrap();
            std::fs::write(dir.join("attempts"), b"2").unwrap();
            made(&dir);
            aged(&dir, 2 * IDLE);
            let before = tree(&dir);
            let kept_from = kept_from.map(|name| dir.join(name));
            let lock = |mode: u32| match &kept_from {
                Some(path) if path.exists() => locked(path, mode),
                _ => true,
            };
            if !lock(0) {
                lock(0o755);
                continue;
            }
            for _ in 0..3 {
                s.round().unwrap();
            }
            lock(0o755);
            assert_eq!(tree(&dir), before, "{case}");
            lock(0);
            assert_eq!(refusal(s.status(suite, &d)), UNAVAILABLE, "{case}");
            assert_eq!(
                refusal(s.admit(suite, &d, Part::Phase1, len)),
                UNAVAILABLE,
                "{case}"
            );
            let (payment, released) = posted(&s, suite, &d, 1);
            assert_eq!(refusal(payment), UNAVAILABLE, "{case}");
            assert!(!released, "{case}");
            assert_eq!(s.pending().unwrap(), 1, "{case}");
            assert!(s.to_test().is_empty(), "{case}");
            assert!(s.ready(suite, &d).is_none(), "{case}");
            // Another setup is served as ever, in the place left.
            assert_eq!(s.status(suite, &[8; 32]).unwrap(), Status::Unpaid, "{case}");
            s.pay(suite, &[8; 32], &[2; 32]).unwrap();
            drop(s.admit(suite, &[8; 32], Part::Phase1, len).unwrap());
            lock(0o755);
            assert_eq!(tree(&dir), before, "{case}");
        }
    }

    /// What is no file in a part's place (a pipe, which is waited on by
    /// whoever opens it) is not opened: its setup's state is not read, and
    /// neither a request nor the round waits on it.
    #[test]
    fn a_pipe_in_a_parts_place_is_not_opened() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), &exits(tmp.path(), 2), "false");
        let d = [7; 32];
        std::fs::create_dir_all(s.dir_of(BN, &d)).unwrap();
        let pipe = s.dir_of(BN, &d).join(Part::Phase1.file());
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.is_ok_and(|made| made.success()));
        assert_eq!(refusal(s.status(BN, &d)), UNAVAILABLE);
        s.round().unwrap();
        assert!(std::fs::symlink_metadata(&pipe).is_ok());
        assert_eq!(s.pending().unwrap(), 1);
    }

    /// A check whose attempts are there and are not read as a count is
    /// not started: it may have had them. Nothing of it is refused nor
    /// deleted, and the count is left as it is.
    #[test]
    fn a_check_whose_attempts_are_not_read_is_not_started() {
        let d = [7; 32];
        // What `attempts` is, and whether it is then kept from being read.
        type Made = fn(&Path);
        let cases: [(&str, Made, bool); 5] = [
            ("no number", |at| std::fs::write(at, b"two").unwrap(), false),
            (
                "a number and more",
                |at| std::fs::write(at, b"2 of 2").unwrap(),
                false,
            ),
            ("nothing", |at| std::fs::write(at, b"").unwrap(), false),
            ("a directory", |at| std::fs::create_dir(at).unwrap(), false),
            (
                "not to be read",
                |at| std::fs::write(at, b"1").unwrap(),
                true,
            ),
        ];
        for (case, made, kept_from) in cases {
            let tmp = tempfile::tempdir().unwrap();
            let s = setups(tmp.path(), &exits(tmp.path(), 2), "false");
            whole(&s, BN, &d);
            let attempts = s.dir_of(BN, &d).join("attempts");
            made(&attempts);
            let before = tree(&s.dir_of(BN, &d));
            if kept_from && !locked(&attempts, 0) {
                continue;
            }
            for _ in 0..3 {
                s.round().unwrap();
            }
            assert_eq!(s.status(BN, &d).unwrap(), Status::Queued, "{case}");
            if kept_from {
                locked(&attempts, 0o644);
            }
            assert_eq!(tree(&s.dir_of(BN, &d)), before, "{case}");
        }
    }

    /// An upload is told idle by the times it was written at: where none
    /// is read, it is not.
    #[test]
    fn an_upload_whose_times_are_not_read_is_not_told_idle() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("file");
        std::fs::write(&file, b"").unwrap();
        // Under a file: nothing of it is read. And none there at all.
        assert!(idle(&file.join("upload"), true).is_err());
        assert!(!idle(&tmp.path().join("none"), true).unwrap());
    }

    /// A setup whose test proofs are there and are not read as a count is
    /// not tested again: it may have had them. Nothing of it is refused,
    /// and the count is left as it is.
    #[test]
    fn a_setup_whose_tests_are_not_counted_is_not_tested_again() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "true", "true");
        let d = [7; 32];
        installed(&s, BN, &d);
        let tests = s.dir_of(BN, &d).join("tests");
        assert_eq!(s.to_test(), vec![(BN, d)]);
        std::fs::write(&tests, b"three").unwrap();
        assert!(s.to_test().is_empty());
        assert!(!s.test_failed(BN, &d));
        assert_eq!(std::fs::read(&tests).unwrap(), b"three");
        assert_eq!(s.status(BN, &d).unwrap(), Status::Testing);
        // Mended: tested again, and refused once it had them all.
        std::fs::write(&tests, (TESTS - 2).to_string()).unwrap();
        assert_eq!(s.to_test(), vec![(BN, d)]);
        assert!(s.test_failed(BN, &d));
        assert!(!s.test_failed(BN, &d));
        assert!(matches!(s.status(BN, &d).unwrap(), Status::Failed { .. }));
    }

    /// A hub of the release before keeps its setups, in each state that
    /// release left them in: what each is told to be and whether it is
    /// paid for are the same, a round deletes and rewrites nothing, and a
    /// transcript whole from before payments is checked as it was.
    #[test]
    fn a_hub_of_the_release_before_keeps_its_setups() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), &exits(tmp.path(), 2), "false");
        let data = tmp.path().join("setups");
        let made = |d: &[u8; 32], files: &[(&str, &[u8])]| {
            std::fs::create_dir_all(s.dir_of(BN, d)).unwrap();
            for (name, held) in files {
                std::fs::write(s.dir_of(BN, d).join(name), held).unwrap();
            }
        };
        // As `pay` wrote them, and as `used` left them.
        let paid_for = |d: &[u8; 32], proposal: u8, used: bool| {
            let of = match used {
                true => format!("{} used", hex(d)),
                false => hex(d),
            };
            std::fs::write(s.payment_of(&[proposal; 32]), of).unwrap();
            if !used {
                std::fs::write(marker(&s, BN, d), hex(&[proposal; 32])).unwrap();
            }
        };
        let cut = "its check was cut short twice";
        let unverified = "its transcript does not verify (exit status: 3): ";
        // Ready: paid for, and from before payments, its coin kept.
        let (ready, ready_before) = ([0x10; 32], [0x11; 32]);
        for d in [ready, ready_before] {
            installed(&s, BN, &d);
            made(&d, &[("attempts", b"1"), ("verified", b""), ("ready", b"")]);
        }
        paid_for(&ready, 1, false);
        made(&ready_before, &[("coin", b"txid:0")]);
        std::fs::create_dir_all(data.join("coins")).unwrap();
        std::fs::write(data.join("coins/txid:0"), hex(&ready_before)).unwrap();
        // Its test proof to make, one failed.
        let testing = [0x12; 32];
        installed(&s, BN, &testing);
        made(
            &testing,
            &[("attempts", b"1"), ("verified", b""), ("tests", b"1")],
        );
        paid_for(&testing, 2, false);
        // Checked, its keys to install.
        let verifying = [0x13; 32];
        whole(&s, BN, &verifying);
        std::fs::create_dir_all(s.dir_of(BN, &verifying).join("keys")).unwrap();
        made(&verifying, &[("attempts", b"1"), ("verified", b"")]);
        paid_for(&verifying, 3, false);
        // Uploads under way: paid for, and from before payments.
        let (uploading, uploading_before) = ([0x14; 32], [0x15; 32]);
        made(&uploading, &[(&Part::Phase1.file(), b"x")]);
        paid_for(&uploading, 4, false);
        made(
            &uploading_before,
            &[(&Part::Phase1.file(), b"x"), ("coin", b"txid:1")],
        );
        // Refused for the hub's part, its payment kept; refused of its
        // transcript, its payment used up, and so again once the release
        // before stopped as it used it up, the marker left.
        let (hubs, hers, stopped) = ([0x16; 32], [0x17; 32], [0x18; 32]);
        made(
            &hubs,
            &[
                ("attempts", b"2"),
                ("failed", cut.as_bytes()),
                ("verify.log", b""),
            ],
        );
        paid_for(&hubs, 6, false);
        for (d, proposal) in [(hers, 7), (stopped, 8)] {
            made(&d, &[("attempts", b"1"), ("failed", unverified.as_bytes())]);
            paid_for(&d, proposal, true);
        }
        std::fs::write(marker(&s, BN, &stopped), hex(&[8; 32])).unwrap();
        // Paid for, its upload not begun, or dropped as idle.
        let absent = [0x19; 32];
        paid_for(&absent, 9, false);
        let all = [
            ready,
            ready_before,
            testing,
            verifying,
            uploading,
            uploading_before,
            hubs,
            hers,
            stopped,
            absent,
        ];
        let told = || all.map(|d| s.status(BN, &d).unwrap());
        let paid = || all.map(|d| s.paid(BN, &d).unwrap());
        let expected = [
            Status::Ready,
            Status::Ready,
            Status::Testing,
            Status::Verifying,
            Status::Uploading {
                parts: vec![Part::Phase1],
            },
            Status::Unpaid,
            Status::Failed { reason: cut.into() },
            Status::Failed {
                reason: unverified.into(),
            },
            Status::Failed {
                reason: unverified.into(),
            },
            Status::Absent,
        ];
        // But for the marker over a spend used up, which counts no more.
        let paid_as_before = [
            true, false, true, true, true, false, true, false, false, true,
        ];
        let before = tree(&data);
        assert_eq!(told(), expected);
        assert_eq!(paid(), paid_as_before);
        for _ in 0..3 {
            s.round().unwrap();
        }
        assert_eq!(tree(&data), before);
        assert_eq!(told(), expected);
        assert_eq!(paid(), paid_as_before);
        assert_eq!(s.to_test(), vec![(BN, testing)]);
        assert_eq!(s.pending().unwrap(), 3);
        // A transcript whole from before payments: checked, not paid for.
        let queued = [0x1a; 32];
        whole(&s, BN, &queued);
        made(&queued, &[("coin", b"txid:2")]);
        assert_eq!(s.status(BN, &queued).unwrap(), Status::Queued);
        s.round().unwrap();
        assert_eq!(attempts(&s, BN, &queued).as_deref(), Some("1"));
        assert_eq!(s.status(BN, &queued).unwrap(), Status::Queued);
    }

    /// An upload begun before payments, with none paid for, is told to be
    /// paid for to go on; a setup whole is checked as it was.
    #[test]
    fn an_upload_begun_before_payments_is_paid_for_to_go_on() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let (d, e) = ([7; 32], [8; 32]);
        // Its coin, as the release before payments kept it.
        std::fs::create_dir_all(tmp.path().join("setups/coins")).unwrap();
        std::fs::create_dir_all(s.dir_of(BN, &d)).unwrap();
        std::fs::write(s.dir_of(BN, &d).join("coin"), b"txid:0").unwrap();
        std::fs::write(s.dir_of(BN, &d).join(Part::Phase1.file()), b"x").unwrap();
        assert_eq!(s.status(BN, &d).unwrap(), Status::Unpaid);
        // Still a place taken, until it is idle.
        assert_eq!(s.pending().unwrap(), 1);
        let len = Some(*Part::Phase2.sizes(BN).start());
        assert!(s.admit(BN, &d, Part::Phase2, len).is_err());
        paid_by(&s, &d, 1);
        assert_eq!(
            s.status(BN, &d).unwrap(),
            Status::Uploading {
                parts: vec![Part::Phase1]
            }
        );
        drop(s.admit(BN, &d, Part::Phase2, len).unwrap());
        // Whole: checked, paid for or not.
        std::fs::create_dir_all(s.dir_of(BN, &e)).unwrap();
        for part in Part::ALL {
            std::fs::write(s.dir_of(BN, &e).join(part.file()), b"x").unwrap();
        }
        assert_eq!(s.status(BN, &e).unwrap(), Status::Queued);
    }

    fn put(
        s: &Arc<Setups>,
        d: [u8; 32],
        part: Part,
        bytes: Vec<u8>,
        length: u64,
    ) -> Result<Status, Refused> {
        let body = axum::body::Body::from(bytes);
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(s.keep(BN, d, part, length, body))
    }

    /// A part is kept whole or not at all; once both are, the setup is
    /// checked. One that doesn't verify is refused, its reason said.
    #[test]
    fn a_setup_whole_is_checked_and_one_that_does_not_verify_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), &exits(tmp.path(), VERIFY_REFUSED), "false");
        let d = [7; 32];
        paid_by(&s, &d, 1);
        std::fs::create_dir_all(s.dir_of(BN, &d)).unwrap();
        assert!(put(&s, d, Part::Phase1, vec![1; 10], 11).is_err());
        assert!(put(&s, d, Part::Phase1, vec![1; 12], 11).is_err());
        assert_eq!(
            s.status(BN, &d).unwrap(),
            Status::Uploading { parts: vec![] }
        );
        assert_eq!(
            put(&s, d, Part::Phase1, vec![1; 11], 11).unwrap(),
            Status::Uploading {
                parts: vec![Part::Phase1]
            }
        );
        assert_eq!(
            put(&s, d, Part::Phase2, vec![2; 5], 5).unwrap(),
            Status::Queued
        );
        s.round().unwrap();
        match s.status(BN, &d).unwrap() {
            Status::Failed { reason } => assert!(reason.contains("does not verify"), "{reason}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            std::fs::read_to_string(s.dir_of(BN, &d).join("attempts")).unwrap(),
            "1"
        );
        assert!(s.ready(BN, &d).is_none());
    }

    /// A setup refused keeps none of its gigabytes: its transcript and its
    /// keys are deleted, its reason kept.
    #[test]
    fn a_setup_refused_keeps_no_transcript_nor_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), &exits(tmp.path(), VERIFY_REFUSED), "false");
        let d = [7; 32];
        let dir = s.dir_of(BN, &d);
        std::fs::create_dir_all(dir.join("keys")).unwrap();
        std::fs::create_dir_all(s.installed(BN, &d)).unwrap();
        for part in Part::ALL {
            std::fs::write(dir.join(part.file()), b"x").unwrap();
        }
        s.round().unwrap();
        assert!(matches!(s.status(BN, &d).unwrap(), Status::Failed { .. }));
        assert!(held(&dir).unwrap().is_empty());
        assert!(!dir.join("keys").exists() && !s.installed(BN, &d).exists());
        assert!(dir.join("verify.log").exists());
    }

    /// A check that crashed or could not run is the hub's to try again,
    /// not her setup refused: until it was cut short twice.
    #[test]
    fn a_check_that_crashed_is_tried_again_not_refused() {
        let d = [7; 32];
        let queued = |verifier: &dyn Fn(&Path) -> String| {
            let tmp = tempfile::tempdir().unwrap();
            let s = setups(tmp.path(), &verifier(tmp.path()), "false");
            let dir = s.dir_of(BN, &d);
            std::fs::create_dir_all(&dir).unwrap();
            for part in Part::ALL {
                std::fs::write(dir.join(part.file()), b"x").unwrap();
            }
            (tmp, s)
        };
        let attempts = |s: &Setups| std::fs::read_to_string(s.dir_of(BN, &d).join("attempts")).ok();
        // Crashed (2), failed of the machine (1), derived no key: tried
        // again, until cut short twice.
        for verifier in [2, 1, 0] {
            let (_tmp, s) = queued(&|dir| exits(dir, verifier));
            s.round().unwrap();
            assert_eq!(s.status(BN, &d).unwrap(), Status::Queued, "{verifier}");
            s.round().unwrap();
            assert_eq!(s.status(BN, &d).unwrap(), Status::Queued, "{verifier}");
            assert_eq!(attempts(&s).as_deref(), Some("2"));
            s.round().unwrap();
            match s.status(BN, &d).unwrap() {
                Status::Failed { reason } => assert!(reason.contains("cut short"), "{reason}"),
                other => panic!("{verifier}: {other:?}"),
            }
        }
        // Not started (no verifier, no SP1 circuit to check against): not
        // counted, the hub's to mend.
        let (_tmp, s) = queued(&|dir| dir.join("none").to_str().unwrap().into());
        for _ in 0..3 {
            s.round().unwrap();
        }
        assert_eq!(s.status(BN, &d).unwrap(), Status::Queued);
        assert_eq!(attempts(&s).as_deref(), Some("0"));
        let (tmp, s) = queued(&|dir| exits(dir, 0));
        std::fs::remove_file(tmp.path().join("public/groth16_circuit.bin")).unwrap();
        for _ in 0..3 {
            s.round().unwrap();
        }
        assert_eq!(s.status(BN, &d).unwrap(), Status::Queued);
        assert_eq!(attempts(&s), None);
    }

    /// An upload idle is dropped whole, its place among the setups pending
    /// freed: one holding no part sooner. What was paid for stays: it may
    /// be uploaded again.
    #[test]
    fn an_idle_upload_is_dropped_and_frees_its_place() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let (d, e) = ([7; 32], [8; 32]);
        let len = Some(*Part::Phase1.sizes(BN).start());
        paid_by(&s, &d, 1);
        drop(s.admit(BN, &d, Part::Phase1, len).unwrap());
        // Another, holding a part.
        std::fs::create_dir_all(s.dir_of(BN, &e)).unwrap();
        std::fs::write(s.dir_of(BN, &e).join(Part::Phase1.file()), b"x").unwrap();
        assert_eq!(s.pending().unwrap(), 2);
        let age = |path: &Path, by: Duration| {
            let f = std::fs::File::open(path).unwrap();
            f.set_modified(SystemTime::now() - by).unwrap();
        };
        // Its directory and files, each.
        let aged = |dir: &Path, by: Duration| {
            for entry in std::fs::read_dir(dir).unwrap() {
                age(&entry.unwrap().path(), by);
            }
            age(dir, by);
        };
        // Recent: kept.
        s.round().unwrap();
        assert_eq!(s.pending().unwrap(), 2);
        // Of no part, 6 hours idle: dropped; of a part, kept for days.
        aged(&s.dir_of(BN, &d), IDLE_EMPTY);
        aged(&s.dir_of(BN, &e), IDLE_EMPTY);
        s.round().unwrap();
        assert_eq!(s.status(BN, &d).unwrap(), Status::Absent);
        assert!(!s.dir_of(BN, &d).exists());
        assert_eq!(s.pending().unwrap(), 1);
        aged(&s.dir_of(BN, &e), IDLE);
        s.round().unwrap();
        assert_eq!(s.pending().unwrap(), 0);
        // Paid for still: uploaded again with no new payment.
        assert!(s.paid(BN, &d).unwrap());
        drop(s.admit(BN, &d, Part::Phase1, len).unwrap());
    }

    /// A status is not read while a refusal may be half kept: it waits
    /// for what [`Setups::refuse`] holds.
    #[test]
    fn a_status_waits_for_a_refusal_being_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let refusing = s.admitting.lock().unwrap();
        let (told, status) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| told.send(s.status(BN, &[7; 32]).unwrap()));
            assert!(status.recv_timeout(Duration::from_millis(200)).is_err());
            drop(refusing);
            let told = status.recv_timeout(Duration::from_secs(10));
            assert_eq!(told.unwrap(), Status::Unpaid);
        });
    }

    /// Admissions at once take no more than the places among the setups
    /// pending, and no room promised to a part admitted before and not
    /// kept yet.
    #[test]
    fn admissions_at_once_take_no_more_than_the_places_and_the_room() {
        let len = Some(*Part::Phase1.sizes(BN).start());
        // `n` admissions at once, of setups 10, 11, ... paid for: the
        // setups admitted.
        let at_once = |s: &Arc<Setups>, n: u8| -> Vec<[u8; 32]> {
            let start = std::sync::Barrier::new(n.into());
            std::thread::scope(|scope| {
                let admitting: Vec<_> = (0..n)
                    .map(|i| {
                        let d = [10 + i; 32];
                        paid_by(s, &d, i + 1);
                        let (s, start) = (s.clone(), &start);
                        scope.spawn(move || {
                            start.wait();
                            let admitted = s.admit(BN, &d, Part::Phase1, len);
                            admitted.is_ok().then_some(d)
                        })
                    })
                    .collect();
                let admitted = admitting.into_iter().map(|t| t.join().unwrap());
                admitted.flatten().collect()
            })
        };
        // As many as there are places.
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        assert_eq!(at_once(&s, 8).len(), MAX_PENDING);
        assert_eq!(s.pending().unwrap(), MAX_PENDING);
        // Room for two parts of the first phase: a part of the second
        // waits for one of them to be kept or refused.
        let tmp = tempfile::tempdir().unwrap();
        let mut s = setups(tmp.path(), "false", "false");
        Arc::get_mut(&mut s).unwrap().free = |_| Ok(DISK_SPARE + 2 * Part::Phase1.sizes(BN).end());
        let (d, e) = ([7; 32], [8; 32]);
        paid_by(&s, &d, 1);
        paid_by(&s, &e, 2);
        let admit = |d: &[u8; 32], part: Part| {
            let len = Some(*part.sizes(BN).start());
            s.admit(BN, d, part, len)
        };
        let first = admit(&d, Part::Phase1).unwrap();
        let _second = admit(&e, Part::Phase1).unwrap();
        let refused = admit(&d, Part::Phase2).err().unwrap();
        assert!(refused.reason.contains("no room"), "{}", refused.reason);
        drop(first);
        drop(admit(&d, Part::Phase2).unwrap());
    }

    /// An upload cut short (its request's time up) leaves no part behind
    /// and holds nothing back: the part may be uploaded again at once.
    #[test]
    fn an_upload_cut_short_holds_nothing_back() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let d = [7; 32];
        paid_by(&s, &d, 1);
        std::fs::create_dir_all(s.dir_of(BN, &d)).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let stalled = futures_util::stream::once(async {
            Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"abc"))
        })
        .chain(futures_util::stream::pending());
        let body = axum::body::Body::from_stream(stalled);
        let cut = runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_millis(300),
                s.keep(BN, d, Part::Phase1, 11, body),
            )
            .await
        });
        assert!(cut.is_err());
        assert!(s.busy().uploading.is_empty());
        assert!(!s.dir_of(BN, &d).join("phase1.part").exists());
        assert_eq!(
            put(&s, d, Part::Phase1, vec![1; 11], 11).unwrap(),
            Status::Uploading {
                parts: vec![Part::Phase1]
            }
        );
    }

    /// A check cut short twice (the hub stopped during it) is not started
    /// a third time.
    #[test]
    fn a_check_cut_short_twice_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "true", "false");
        let d = [7; 32];
        let dir = s.dir_of(BN, &d);
        std::fs::create_dir_all(&dir).unwrap();
        for part in Part::ALL {
            std::fs::write(dir.join(part.file()), b"x").unwrap();
        }
        std::fs::write(dir.join("attempts"), b"2").unwrap();
        assert_eq!(s.status(BN, &d).unwrap(), Status::Queued);
        s.round().unwrap();
        assert_eq!(
            s.status(BN, &d).unwrap(),
            Status::Failed {
                reason: "its check was cut short twice".into()
            }
        );
    }

    /// A test proof that fails is tried again, then the setup refused; a
    /// test proof that isn't of its key refuses it.
    #[test]
    fn a_setup_whose_test_proof_fails_or_does_not_verify_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "true", "true");
        let d = [7; 32];
        std::fs::create_dir_all(s.dir_of(BN, &d)).unwrap();
        for _ in 1..TESTS {
            assert!(s.test_failed(BN, &d));
        }
        std::fs::create_dir_all(s.installed(BN, &d)).unwrap();
        assert!(!s.test_failed(BN, &d));
        assert!(matches!(s.status(BN, &d).unwrap(), Status::Failed { .. }));
        // Its keys kept, for the operator to try it again.
        assert!(s.installed(BN, &d).exists());
        let e = [8; 32];
        std::fs::create_dir_all(s.dir_of(BN, &e)).unwrap();
        let proof = tmp.path().join("proof.json");
        std::fs::write(&proof, b"{}").unwrap();
        s.tested(BN, &e, &[1; 32], &proof);
        assert!(matches!(s.status(BN, &e).unwrap(), Status::Failed { .. }));
        assert!(s.ready(BN, &e).is_none());
    }

    const BN: Suite = Suite::Bn254;
    const BLS: Suite = Suite::Bls12_381;

    /// A stand-in `name` in `dir`, adding its name and arguments to
    /// `dir/calls`, then running `then`.
    fn logs(dir: &Path, name: &str, then: &str) -> String {
        let path = dir.join(name);
        // Written by another process, lest a fork by another test keep
        // this one's handle open ("Text file busy").
        let mut writer = std::process::Command::new("sh")
            .arg("-c")
            .arg(r#"cat > "$0" && chmod 755 "$0""#)
            .arg(&path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let calls = dir.join("calls");
        let script = format!(
            "#!/bin/sh\necho \"{name} $@\" >> {}\n{then}\n",
            calls.display()
        );
        let stdin = writer.stdin.take().unwrap();
        { stdin }.write_all(script.as_bytes()).unwrap();
        assert!(writer.wait().unwrap().success());
        path.to_str().unwrap().into()
    }

    /// What the stand-ins of `dir` were run with, its path left out.
    fn calls(dir: &Path) -> Vec<String> {
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap_or_default();
        let here = format!("{}/", dir.display());
        calls.lines().map(|l| l.replace(&here, "")).collect()
    }

    /// [`setups`], taking setups on BLS12-381 too.
    fn both(dir: &Path, checkers: [&str; 2], installers: [&str; 2]) -> Arc<Setups> {
        let circuit = dir.join("circuit");
        std::fs::create_dir_all(&circuit).unwrap();
        std::fs::write(circuit.join("groth16_circuit.bin"), b"circuit").unwrap();
        let mut s = setups(dir, checkers[0], installers[0]);
        Arc::get_mut(&mut s)
            .unwrap()
            .take_bls12_381(Bls12381 {
                verifier: checkers[1].into(),
                installer: installers[1].into(),
                circuit,
            })
            .unwrap();
        s
    }

    /// Every file and directory under `dir`, and the files' bytes.
    fn listed(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        let mut all = std::collections::BTreeMap::new();
        let mut dirs = vec![dir.to_owned()];
        while let Some(next) = dirs.pop() {
            for entry in std::fs::read_dir(next).unwrap() {
                let path = entry.unwrap().path();
                let name = path.strip_prefix(dir).unwrap().display().to_string();
                if path.is_dir() {
                    all.insert(format!("{name}/"), Vec::new());
                    dirs.push(path);
                } else {
                    all.insert(name, std::fs::read(&path).unwrap());
                }
            }
        }
        all
    }

    /// A hub not told of BLS12-381 keeps a BN254 setup where the release
    /// before did, and runs the same commands with the same arguments.
    #[test]
    fn without_bls12_381_a_bn254_setup_runs_as_before() {
        let tmp = tempfile::tempdir().unwrap();
        let verifier = logs(tmp.path(), "verify", "exit 0");
        let installer = logs(tmp.path(), "install", "exit 0");
        let data = tmp.path().join("data");
        let public = tmp.path().join("public");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&public).unwrap();
        std::fs::write(public.join("groth16_circuit.bin"), b"circuit").unwrap();
        let limits = Limits {
            memory: 1 << 30,
            time: Duration::from_secs(60),
        };
        let s = Setups::with(&data, verifier, installer, public, limits).unwrap();
        let d = [7; 32];
        paid_by(&s, &d, 1);
        whole(&s, BN, &d);
        s.round().unwrap();
        std::fs::write(s.dir_of(BN, &d).join("verified"), b"").unwrap();
        s.round().unwrap();
        let at = format!("data/setups/{}", hex(&d));
        assert_eq!(
            calls(tmp.path()),
            [
                format!("verify verify public/groth16_circuit.bin {at} {at}/keys"),
                format!("install setup-install {at}/keys {at}/sp1"),
            ]
        );
        let made: Vec<_> = listed(&data).into_keys().collect();
        let dir = format!("setups/{}", hex(&d));
        assert_eq!(
            made,
            [
                "setups/".to_string(),
                format!("{dir}/"),
                format!("{dir}/attempts"),
                format!("{dir}/phase1.bin"),
                format!("{dir}/phase2.bin"),
                format!("{dir}/verified"),
                format!("{dir}/verify.log"),
                "setups/paid/".into(),
                format!("setups/paid/{}", hex(&d)),
                "setups/payments/".into(),
                format!("setups/payments/{}", hex(&[1; 32])),
            ]
        );
    }

    /// Setups on BLS12-381 are taken only if their checker is named, and
    /// then only with all else they take.
    #[test]
    fn bls12_381_is_configured_whole_or_not_at_all() {
        const DEV_KEY: &[u8] = include_bytes!(
            "../../../../crates/licash-contract/tests/data/sp1-bls12-381-dev/sp1_bls12_381_dev_groth16_vk.bin"
        );
        let tmp = tempfile::tempdir().unwrap();
        let circuit = tmp.path().to_str().unwrap().to_owned();
        let all = [
            ("LICASH_SETUP_BLS12_381", "checker"),
            ("LICASH_HP_PROVER_BLS12_381", "prover"),
            ("LICASH_SETUP_BLS12_381_CIRCUIT", circuit.as_str()),
        ];
        let with = |name: &'static str, value: Option<&'static str>| {
            Bls12381::from_env(|var| match var == name {
                true => value.map(String::from),
                false => all.iter().find(|v| v.0 == var).map(|v| v.1.into()),
            })
        };
        let refused = |name, value| format!("{:#}", with(name, value).unwrap_err());
        for off in [None, Some("")] {
            assert_eq!(with("LICASH_SETUP_BLS12_381", off).unwrap(), None);
        }
        let write = |name: &str, bytes: &[u8]| {
            std::fs::write(tmp.path().join(name), bytes).unwrap();
        };
        let whole = || {
            write("groth16_circuit.bin", b"circuit");
            write("constraints.json", b"[]");
            write("groth16_vk.bin", DEV_KEY);
        };
        whole();
        assert_eq!(
            with("none", None).unwrap(),
            Some(Bls12381 {
                verifier: "checker".into(),
                installer: "prover".into(),
                circuit: tmp.path().into(),
            })
        );
        for name in CIRCUIT_FILES {
            let file = tmp.path().join(name);
            let no_file = format!("no file {}", file.display());
            std::fs::remove_file(&file).unwrap();
            let why = refused("none", None);
            assert!(why.contains(&no_file), "{why}");
            std::fs::create_dir(&file).unwrap();
            let why = refused("none", None);
            assert!(why.contains(&no_file), "{why}");
            std::fs::remove_dir(&file).unwrap();
            whole();
        }
        // Not a key, one cut short, and one of the length of BN254's.
        for wrong in [&b"key"[..], &DEV_KEY[..DEV_KEY.len() - 1], &[0; 492]] {
            write("groth16_vk.bin", wrong);
            let why = refused("none", None);
            let vk = tmp.path().join("groth16_vk.bin");
            assert!(
                why.contains(&format!("no key of BLS12-381 in {}", vk.display())),
                "{why}"
            );
        }
        whole();
        for name in [
            "LICASH_HP_PROVER_BLS12_381",
            "LICASH_SETUP_BLS12_381_CIRCUIT",
        ] {
            for missing in [None, Some("")] {
                let why = refused(name, missing);
                assert!(why.contains(&format!("needs {name}")), "{why}");
            }
        }
    }

    /// The same digest on the two curves is two setups, each in its
    /// directory, with its own payment and status.
    #[test]
    fn setups_of_one_digest_are_kept_apart_by_curve() {
        let tmp = tempfile::tempdir().unwrap();
        let s = both(tmp.path(), ["false", "false"], ["false", "false"]);
        let d = [7; 32];
        assert_ne!(s.dir_of(BN, &d), s.dir_of(BLS, &d));
        assert_eq!(
            s.dir_of(BLS, &d),
            tmp.path().join("setups-bls12-381").join(hex(&d))
        );
        s.pay(BLS, &d, &[1; 32]).unwrap();
        assert!(s.paid(BLS, &d).unwrap() && !s.paid(BN, &d).unwrap());
        assert_eq!(s.status(BLS, &d).unwrap(), Status::Absent);
        assert_eq!(s.status(BN, &d).unwrap(), Status::Unpaid);
        whole(&s, BLS, &d);
        assert_eq!(s.status(BLS, &d).unwrap(), Status::Queued);
        assert_eq!(s.status(BN, &d).unwrap(), Status::Unpaid);
        s.pay(BN, &d, &[2; 32]).unwrap();
        assert_eq!(s.status(BN, &d).unwrap(), Status::Absent);
        assert_eq!(s.status(BLS, &d).unwrap(), Status::Queued);
    }

    /// What the release before reads of a payment's record: the setup on
    /// BN254 and whether used, nothing else.
    fn read_before(of: &str) -> Option<[u8; 32]> {
        let setup = of.strip_suffix(" used").unwrap_or(of);
        let digest = crate::parse_id(setup).ok()?;
        (hex(&digest) == setup).then_some(digest)
    }

    /// One ledger for both curves: a spend pays one setup on one of them.
    /// A setup on BLS12-381 is recorded as the release before reads as no
    /// setup, so it takes the spend for none.
    #[test]
    fn a_spend_pays_one_setup_across_the_curves() {
        let tmp = tempfile::tempdir().unwrap();
        let refuses = exits(tmp.path(), VERIFY_REFUSED);
        let s = both(tmp.path(), [&refuses, &refuses], ["false", "false"]);
        let d = [7; 32];
        let says = |suite, proposal: u8| match s.pay(suite, &d, &[proposal; 32]) {
            Err(NotPaid::Used(why)) => why,
            other => panic!("not said used: {other:?}"),
        };
        let record = |proposal: u8| std::fs::read_to_string(s.payment_of(&[proposal; 32]));
        s.pay(BN, &d, &[1; 32]).unwrap();
        s.pay(BLS, &d, &[2; 32]).unwrap();
        assert!(says(BLS, 1).contains("another setup"));
        assert!(says(BN, 2).contains("another setup"));
        assert_eq!(record(1).unwrap(), hex(&d));
        assert_eq!(record(2).unwrap(), format!("bls12-381:{}", hex(&d)));
        assert_eq!(read_before(&record(1).unwrap()), Some(d));
        assert_eq!(read_before(&record(2).unwrap()), None);
        whole(&s, BLS, &d);
        s.round().unwrap();
        assert!(matches!(s.status(BLS, &d).unwrap(), Status::Failed { .. }));
        assert!(!s.paid(BLS, &d).unwrap() && s.paid(BN, &d).unwrap());
        assert_eq!(record(2).unwrap(), format!("bls12-381:{} used", hex(&d)));
        assert_eq!(read_before(&record(2).unwrap()), None);
        assert!(says(BLS, 2).contains("pay again"));
        assert!(says(BN, 2).contains("another setup"));
    }

    /// The payments the release before recorded read as they did, whether
    /// or not BLS12-381 is taken.
    #[test]
    fn the_payments_of_the_release_before_read_as_they_did() {
        let (d, e) = ([7; 32], [8; 32]);
        for bls in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let s = match bls {
                true => both(tmp.path(), ["false", "false"], ["false", "false"]),
                false => setups(tmp.path(), "false", "false"),
            };
            let write = |path: &str, of: &str| {
                std::fs::write(tmp.path().join("setups").join(path), of).unwrap();
            };
            write(&format!("payments/{}", hex(&[1; 32])), &hex(&d));
            write(&format!("paid/{}", hex(&d)), &hex(&[1; 32]));
            write(
                &format!("payments/{}", hex(&[2; 32])),
                &format!("{} used", hex(&e)),
            );
            assert!(s.paid(BN, &d).unwrap());
            paid_by(&s, &d, 1);
            assert!(used(&s, &e, 2).contains("pay again"));
            assert!(used(&s, &d, 2).contains("another setup"));
            assert!(used(&s, &e, 1).contains("another setup"));
        }
    }

    /// With BLS12-381 no longer taken, nothing of its setups is read,
    /// changed or deleted, and its payments still count.
    #[test]
    fn switched_off_its_setups_are_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let (d, e) = ([7; 32], [8; 32]);
        let s = both(tmp.path(), ["false", "false"], ["false", "false"]);
        s.pay(BLS, &d, &[1; 32]).unwrap();
        whole(&s, BLS, &d);
        // An idle upload, which a round would drop.
        std::fs::create_dir_all(s.dir_of(BLS, &e)).unwrap();
        let long_ago = SystemTime::now() - IDLE;
        let idle = std::fs::File::open(s.dir_of(BLS, &e)).unwrap();
        idle.set_modified(long_ago).unwrap();
        let left = listed(&tmp.path().join("setups-bls12-381"));
        drop(s);
        let s = setups(tmp.path(), "true", "true");
        s.round().unwrap();
        assert_eq!(listed(&tmp.path().join("setups-bls12-381")), left);
        assert_eq!(s.status(BLS, &d).unwrap(), Status::Unpaid);
        assert!(!s.paid(BLS, &d).unwrap() && s.ready(BLS, &d).is_none());
        assert!(s.to_test().is_empty());
        assert_eq!(s.pending().unwrap(), 0);
        assert!(matches!(s.pay(BLS, &d, &[1; 32]), Err(NotPaid::Refused(_))));
        let (answer, released) = posted(&s, BLS, &d, 3);
        assert_eq!(refusal(answer), UNAVAILABLE);
        assert!(!released);
        assert!(used(&s, &d, 1).contains("another setup"));
        assert_eq!(listed(&tmp.path().join("setups-bls12-381")), left);
    }

    /// The places among the setups pending and the disk's room are shared
    /// by the curves; BLS12-381's keys keep more spare.
    #[test]
    fn the_places_and_the_room_are_shared_by_the_curves() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = both(tmp.path(), ["false", "false"], ["false", "false"]);
        let bn = *Part::Phase1.sizes(BN).start();
        let bls = *Part::Phase1.sizes(BLS).start();
        Arc::get_mut(&mut s).unwrap().free = |_| {
            Ok(DISK_SPARE_BLS12_381
                + Part::Phase1.sizes(Suite::Bls12_381).end()
                + Part::Phase1.sizes(Suite::Bn254).end()
                - 1)
        };
        let (d, e) = ([7; 32], [8; 32]);
        s.pay(BN, &d, &[1; 32]).unwrap();
        s.pay(BLS, &d, &[2; 32]).unwrap();
        s.pay(BN, &e, &[3; 32]).unwrap();
        s.pay(BLS, &e, &[4; 32]).unwrap();
        let first = s.admit(BN, &d, Part::Phase1, Some(bn)).unwrap();
        let refused = s.admit(BLS, &d, Part::Phase1, Some(bls)).err().unwrap();
        assert!(refused.reason.contains("no room"), "{}", refused.reason);
        drop(first);
        drop(s.admit(BLS, &d, Part::Phase1, Some(bls)).unwrap());
        // One of each curve pending: no third of either.
        for suite in [BN, BLS] {
            let length = Some(*Part::Phase1.sizes(suite).start());
            let refused = s.admit(suite, &e, Part::Phase1, length).err().unwrap();
            assert!(
                refused.reason.contains("as many setups"),
                "{}",
                refused.reason
            );
        }
    }

    /// A hub taking BLS12-381 keeps its spare free whichever curve is
    /// admitted, in either order; one that does not keeps BN254's.
    #[test]
    fn the_larger_spare_is_kept_at_every_admission_where_bls12_381_is_taken() {
        let admits = |s: &Setups, suite, digest| {
            let length = Some(*Part::Phase1.sizes(suite).start());
            s.admit(suite, digest, Part::Phase1, length).map(drop)
        };
        let (d, e) = ([7; 32], [8; 32]);
        for [first, second] in [[BN, BLS], [BLS, BN]] {
            for short in [0, 1] {
                let tmp = tempfile::tempdir().unwrap();
                let mut s = both(tmp.path(), ["false", "false"], ["false", "false"]);
                let held = Arc::get_mut(&mut s).unwrap();
                held.free = match short {
                    0 => |_| {
                        let parts = Part::Phase1.sizes(Suite::Bn254).end()
                            + Part::Phase1.sizes(Suite::Bls12_381).end();
                        Ok(DISK_SPARE_BLS12_381 + parts)
                    },
                    _ => |_| {
                        let parts = Part::Phase1.sizes(Suite::Bn254).end()
                            + Part::Phase1.sizes(Suite::Bls12_381).end();
                        Ok(DISK_SPARE_BLS12_381 + parts - 1)
                    },
                };
                s.pay(first, &d, &[1; 32]).unwrap();
                s.pay(second, &e, &[2; 32]).unwrap();
                let length = Some(*Part::Phase1.sizes(first).start());
                let held = s.admit(first, &d, Part::Phase1, length).unwrap();
                assert_eq!(admits(&s, second, &e).is_ok(), short == 0, "{first:?}");
                drop(held);
            }
        }
        for (free, taken) in [(0, true), (1, false)] {
            let tmp = tempfile::tempdir().unwrap();
            let mut s = setups(tmp.path(), "false", "false");
            Arc::get_mut(&mut s).unwrap().free = match free {
                0 => |_| Ok(DISK_SPARE + Part::Phase1.sizes(Suite::Bn254).end()),
                _ => |_| Ok(DISK_SPARE + Part::Phase1.sizes(Suite::Bn254).end() - 1),
            };
            s.pay(BN, &d, &[1; 32]).unwrap();
            assert_eq!(admits(&s, BN, &d).is_ok(), taken);
        }
    }

    /// A part of the other curve's size is refused before a byte is kept.
    #[test]
    fn a_part_of_the_other_curves_size_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let s = both(tmp.path(), ["false", "false"], ["false", "false"]);
        let d = [7; 32];
        s.pay(BN, &d, &[1; 32]).unwrap();
        s.pay(BLS, &d, &[2; 32]).unwrap();
        let refused = |suite, part, length| {
            let refused = s.admit(suite, &d, part, Some(length)).err().unwrap();
            assert_eq!(refused.status, axum::http::StatusCode::BAD_REQUEST);
            assert!(!s.dir_of(suite, &d).exists());
        };
        refused(BLS, Part::Phase1, *Part::Phase1.sizes(BN).start());
        refused(BN, Part::Phase1, *Part::Phase1.sizes(BLS).start());
        refused(BLS, Part::Phase2, *Part::Phase2.sizes(BN).start());
        refused(BN, Part::Phase2, *Part::Phase2.sizes(BLS).end());
    }

    /// Both curves' setups are checked by the one worker, one after the
    /// other, each by its checker against its circuit, and installed its
    /// own way.
    #[test]
    fn each_curve_is_checked_and_installed_its_own_way() {
        let tmp = tempfile::tempdir().unwrap();
        let verifier = logs(tmp.path(), "verify", "exit 0");
        let bls_verifier = logs(tmp.path(), "bls-verify", "exit 0");
        let installer = logs(tmp.path(), "install", "exit 0");
        let bls_installer = logs(tmp.path(), "bls-install", "exit 0");
        let s = both(
            tmp.path(),
            [&verifier, &bls_verifier],
            [&installer, &bls_installer],
        );
        let d = [7; 32];
        whole(&s, BLS, &d);
        whole(&s, BN, &d);
        s.round().unwrap();
        for suite in [BN, BLS] {
            std::fs::write(s.dir_of(suite, &d).join("verified"), b"").unwrap();
        }
        s.round().unwrap();
        let bn = format!("setups/{}", hex(&d));
        let bls = format!("setups-bls12-381/{}", hex(&d));
        assert_eq!(
            calls(tmp.path()),
            [
                format!("verify verify public/groth16_circuit.bin {bn} {bn}/keys"),
                format!("bls-verify verify circuit/groth16_circuit.bin {bls} {bls}/keys"),
                format!("install setup-install {bn}/keys {bn}/sp1"),
                format!(
                    "bls-install setup-install {bls}/keys {bls}/sp1 {}/circuit --suite bls12-381",
                    tmp.path().display()
                )
                .replace(&format!("{}/", tmp.path().display()), ""),
            ]
        );
    }

    /// A marker naming a spend recorded for the setup of its digest on the
    /// other curve buys no check of it: nothing of either is changed.
    #[test]
    fn a_marker_naming_a_spend_of_the_other_curve_buys_no_check() {
        let (d, p) = ([7; 32], [1; 32]);
        for (paid_on, marked_on) in [(BN, BLS), (BLS, BN)] {
            let tmp = tempfile::tempdir().unwrap();
            let refuses = exits(tmp.path(), VERIFY_REFUSED);
            let s = both(tmp.path(), [&refuses, &refuses], ["false", "false"]);
            s.pay(paid_on, &d, &p).unwrap();
            std::fs::write(marker(&s, marked_on, &d), hex(&p)).unwrap();
            whole(&s, marked_on, &d);
            let record = std::fs::read(s.payment_of(&p)).unwrap();
            s.round().unwrap();
            assert_eq!(attempts(&s, marked_on, &d), None);
            assert_eq!(held(&s.dir_of(marked_on, &d)).unwrap().len(), 2);
            assert_eq!(refusal(s.status(marked_on, &d)), UNAVAILABLE);
            assert_eq!(refusal(s.paid(marked_on, &d)), UNAVAILABLE);
            let (other, released) = posted(&s, marked_on, &d, 2);
            assert_eq!(refusal(other), UNAVAILABLE);
            assert!(!released);
            assert_eq!(std::fs::read(s.payment_of(&p)).unwrap(), record);
            assert!(s.paid(paid_on, &d).unwrap());
        }
    }
}
