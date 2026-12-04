//! The holders' own Groth16 setups the hub keeps ([`crate::setup`]), each
//! in `<data>/setups/<digest>/`:
//!
//! - `coin`: the coin that signed for it (`txid:vout`), the first time;
//!   `setups/coins/<txid>:<vout>` names the setup each coin is spent on,
//!   once and for all.
//! - `phase1.bin`, `phase2.bin`: its transcript, each written as `.part`
//!   and renamed once whole.
//! - `attempts`: how many times its check started, written before it
//!   starts: one cut short twice is refused, never started a third time.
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
//! An upload left idle is dropped whole, its directory with it; its coin
//! stays bound to it (`coins/`), and may upload it again. An operator who
//! wants a refused setup taken again deletes its directory.
//!
//! A transcript is checked in a process of its own (`licash-setup`), its
//! memory and time bounded, one at a time: hours, and tens of gigabytes.
//! A transcript that verifies is an honest setup, whatever its holder
//! knows of it: its keys prove every statement the circuit holds, so a
//! holder can't make one under which the hub can't prove. Its own test
//! proof shows the rest (SP1's prover reads the keys as installed).

use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, Context as _, Result};
use bitcoin::{OutPoint, TxOut};
use futures_util::StreamExt as _;
use lichen_babe::sp1::Key;

use super::Refused;
use crate::setup::{upload_digest, Part, Status};

/// The circuit version SP1's prover names a setup's directory by.
pub(super) const CIRCUIT_VERSION: &str = "v6.1.0";

/// Where the image keeps SP1's public setup, whose circuit a transcript is
/// checked against.
const PUBLIC: &str = "/usr/local/share/licash-sp1/groth16";

/// How many setups the hub takes at once short of checked: each holds
/// gigabytes until then.
const MAX_PENDING: usize = 2;

/// What the disk keeps free beyond a part, for the keys a check derives.
const DISK_SPARE: u64 = 8 << 30;

/// An upload of a setup that made no progress for this long is dropped:
/// its coin may upload it again. One that holds no part yet, sooner: it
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

impl Limits {
    /// `LICASH_SETUP_MEMORY_GB` (64) and `LICASH_SETUP_HOURS` (12) unless
    /// told: a check of SP1's circuit took 67 min and 49 GB on 32 threads,
    /// 92 min and 26 GB with Go held to 8 GB (docs/sp1.md).
    fn from_env() -> Self {
        let number = |name: &str, default: u64| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        };
        Self {
            memory: number("LICASH_SETUP_MEMORY_GB", 64) << 30,
            time: Duration::from_secs(number("LICASH_SETUP_HOURS", 12) * 3600),
        }
    }
}

#[derive(Default)]
struct Busy {
    uploading: HashSet<([u8; 32], Part)>,
    verifying: Option<[u8; 32]>,
    /// The parts admitted and not kept or refused yet ([`Promised`]).
    promised: Vec<([u8; 32], Part)>,
}

/// The hub's setups: see the module.
pub(super) struct Setups {
    dir: PathBuf,
    /// `licash-setup`, which checks a transcript.
    verifier: String,
    /// `licash-sp1`, which installs its keys.
    installer: String,
    /// SP1's public setup (its version directory), its circuit's.
    public: PathBuf,
    limits: Limits,
    busy: Mutex<Busy>,
    wake: Condvar,
    /// Held through an admission, so that those at once count the setups
    /// pending, the room left and the coins bound as each other leaves
    /// them.
    admitting: Mutex<()>,
    /// The bytes free on the disk of a directory.
    free: fn(&Path) -> std::io::Result<u64>,
}

/// The bytes free on the disk of `dir`.
fn free_on(dir: &Path) -> std::io::Result<u64> {
    let free = rustix::fs::statvfs(dir)?;
    Ok(free.f_bavail.saturating_mul(free.f_frsize))
}

fn hex(digest: &[u8; 32]) -> String {
    ::hex::encode(digest)
}

/// Whether the upload at `dir` made no progress (its coin bound, a part
/// written to) within [`IDLE`], or [`IDLE_EMPTY`] if it holds no part.
fn idle(dir: &Path) -> bool {
    let mut files = vec![dir.to_owned(), dir.join("coin")];
    for part in Part::ALL {
        files.push(dir.join(part.file()));
        files.push(dir.join(format!("{}.part", part.name())));
    }
    let last = files
        .iter()
        .filter_map(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok())
        .max();
    let Some(last) = last else {
        return true;
    };
    let age = SystemTime::now().duration_since(last).unwrap_or_default();
    age >= if held(dir).is_empty() {
        IDLE_EMPTY
    } else {
        IDLE
    }
}

/// Write `bytes` to `path` whole, or not at all.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let part = path.with_extension("tmp");
    let mut f = std::fs::File::create(&part)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&part, path)?;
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

impl Setups {
    /// The setups in `data`, checked with `licash-setup` and installed
    /// with `licash-sp1` (`LICASH_SETUP` and `LICASH_HP_PROVER` unless
    /// told), against SP1's public setup in the image (or
    /// `SP1_GROTH16_CIRCUIT_PATH`): a thread checks them, one at a time.
    pub fn start(data: &Path) -> Result<Arc<Self>> {
        let env =
            |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
        let public = Path::new(&env("SP1_GROTH16_CIRCUIT_PATH", PUBLIC)).join(CIRCUIT_VERSION);
        let setups = Self::with(
            data,
            env("LICASH_SETUP", "licash-setup"),
            env("LICASH_HP_PROVER", "licash-sp1"),
            public,
            Limits::from_env(),
        )?;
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
        let dir = data.join("setups");
        std::fs::create_dir_all(dir.join("coins"))?;
        Ok(Arc::new(Self {
            dir,
            verifier,
            installer,
            public,
            limits,
            busy: Mutex::default(),
            wake: Condvar::new(),
            admitting: Mutex::default(),
            free: free_on,
        }))
    }

    fn busy(&self) -> MutexGuard<'_, Busy> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The directory of setup `digest`.
    pub fn dir_of(&self, digest: &[u8; 32]) -> PathBuf {
        self.dir.join(hex(digest))
    }

    /// The directory SP1 proves with setup `digest` from (`--setup`).
    pub fn installed(&self, digest: &[u8; 32]) -> PathBuf {
        self.dir_of(digest).join("sp1")
    }

    /// The key of setup `digest`, if contracts open under it.
    pub fn ready(&self, digest: &[u8; 32]) -> Option<Key> {
        let dir = self.dir_of(digest);
        if !dir.join("ready").exists() || dir.join("failed").exists() {
            return None;
        }
        key_at(&self.installed(digest))
            .ok()
            .filter(|k| k.digest() == *digest)
    }

    pub fn status(&self, digest: &[u8; 32]) -> Status {
        let dir = self.dir_of(digest);
        if !dir.exists() {
            return Status::Absent;
        }
        if let Ok(reason) = std::fs::read_to_string(dir.join("failed")) {
            return Status::Failed { reason };
        }
        if dir.join("ready").exists() {
            return Status::Ready;
        }
        if self
            .installed(digest)
            .join(CIRCUIT_VERSION)
            .join(".complete")
            .exists()
        {
            return Status::Testing;
        }
        if self.busy().verifying == Some(*digest) || dir.join("verified").exists() {
            return Status::Verifying;
        }
        let parts = held(&dir);
        match parts.len() == Part::ALL.len() {
            true => Status::Queued,
            false => Status::Uploading { parts },
        }
    }

    /// Refuse setup `digest` for `reason`, for good: its transcript and
    /// the keys derived of it, gigabytes, deleted; those installed too
    /// unless `keep_installed` (its test proof failed, which may be the
    /// hub's fault: the operator may try it again, deleting `failed` and
    /// `tests`). Never of a setup that was ready: contracts may be open
    /// under it.
    fn fail(&self, digest: &[u8; 32], reason: &str, keep_installed: bool) {
        let dir = self.dir_of(digest);
        if dir.join("ready").exists() {
            tracing::error!(setup = %hex(digest), "a ready setup not refused: {reason}");
            return;
        }
        tracing::warn!(setup = %hex(digest), "a holder's setup refused: {reason}");
        if let Err(e) = write_whole(&dir.join("failed"), reason.as_bytes()) {
            tracing::error!(setup = %hex(digest), "its refusal not kept: {e:#}");
            return;
        }
        for part in Part::ALL {
            let _ = std::fs::remove_file(dir.join(part.file()));
            let _ = std::fs::remove_file(dir.join(format!("{}.part", part.name())));
        }
        let _ = std::fs::remove_dir_all(dir.join("keys"));
        if !keep_installed {
            let _ = std::fs::remove_dir_all(self.installed(digest));
        }
    }

    /// That `length` bytes, said, may be part `part` of SP1's circuit's
    /// setup: checked before anything else of an upload.
    pub fn sized(part: Part, length: Option<u64>) -> Result<u64, Refused> {
        let sizes = part.sizes();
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
    /// uploaded, of a size it may be, by `outpoint`, a coin of the chain
    /// `coin` says (unspent, confirmed, P2TR, worth `fee` sat at least)
    /// whose key signed for it, which signed for no other setup; and
    /// unless the hub has room for it, beside the room promised to the
    /// parts admitted before it and not kept yet. Bound to the coin from
    /// then on, its room promised until the [`Promised`] is dropped: once
    /// it is kept or refused.
    #[allow(clippy::too_many_arguments)]
    pub fn admit(
        &self,
        digest: &[u8; 32],
        part: Part,
        length: Option<u64>,
        outpoint: &OutPoint,
        coin: Option<&TxOut>,
        signature: &[u8],
        fee: u64,
    ) -> Result<Promised<'_>, Refused> {
        Self::sized(part, length)?;
        let coin = coin.ok_or_else(|| {
            Refused::bad(format!(
                "{outpoint}: no confirmed coin unspent on the hub's chain"
            ))
        })?;
        if coin.value.to_sat() < fee {
            return Err(Refused::bad(format!(
                "{outpoint}: worth less than the hub's fee for her own setup, {fee} sat"
            )));
        }
        let upload = upload_digest(digest, &outpoint.txid, outpoint.vout);
        if !signed_by(upload, coin, signature) {
            return Err(Refused::bad(format!(
                "{outpoint}: no P2TR coin whose key signed for this setup"
            )));
        }
        let _admitting = self
            .admitting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match self.status(digest) {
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
        let free = (self.free)(&self.dir).map_err(Refused::unavailable)?;
        let room = free.saturating_sub(self.promised());
        if room < part.sizes().end().saturating_add(DISK_SPARE) {
            return Err(Refused::unavailable("the hub has no room for a setup now"));
        }
        self.bind(digest, outpoint).map_err(|e| match e {
            Bound::Other(why) => Refused::bad(why),
            Bound::Failed(e) => Refused::unavailable(e),
        })?;
        let key = (*digest, part);
        self.busy().promised.push(key);
        Ok(Promised { setups: self, key })
    }

    /// The bytes promised to the parts admitted and not kept yet: each at
    /// most of its size, less what of it is written already.
    fn promised(&self) -> u64 {
        let promised = self.busy().promised.clone();
        promised
            .iter()
            .map(|(digest, part)| {
                let written = self.dir_of(digest).join(format!("{}.part", part.name()));
                let written = std::fs::metadata(written).map_or(0, |m| m.len());
                part.sizes().end().saturating_sub(written)
            })
            .sum()
    }

    /// The setups taken and not checked yet.
    fn pending(&self) -> Result<usize> {
        let mut n = 0;
        for digest in self.all()? {
            match self.status(&digest) {
                Status::Uploading { .. } | Status::Queued | Status::Verifying => n += 1,
                _ => {}
            }
        }
        Ok(n)
    }

    /// The setups the hub holds anything of.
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

    /// Bind setup `digest` to the coin `outpoint`, as both are, or were.
    fn bind(&self, digest: &[u8; 32], outpoint: &OutPoint) -> Result<(), Bound> {
        let named = format!("{}:{}", outpoint.txid, outpoint.vout);
        let by_coin = self.dir.join("coins").join(&named);
        match std::fs::read_to_string(&by_coin) {
            Ok(of) if of == hex(digest) => {}
            Ok(_) => {
                return Err(Bound::Other(format!(
                    "{outpoint}: signed for another setup at this hub"
                )))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Bound::Failed(e.into())),
        }
        let dir = self.dir_of(digest);
        match std::fs::read_to_string(dir.join("coin")) {
            // Its idle clock started again ([`idle`]).
            Ok(of) if of == named => {
                return write_whole(&dir.join("coin"), named.as_bytes()).map_err(Bound::Failed)
            }
            Ok(_) => return Err(Bound::Other("a setup another coin signed for".into())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Bound::Failed(e.into())),
        }
        let bound = (|| -> Result<()> {
            write_whole(&by_coin, hex(digest).as_bytes())?;
            std::fs::create_dir_all(&dir)?;
            write_whole(&dir.join("coin"), named.as_bytes())
        })();
        bound.map_err(Bound::Failed)
    }

    /// Keep `body`, `length` bytes, as part `part` of setup `digest`, once
    /// [`Setups::admit`]ted: whole, or not at all. Its status after.
    pub async fn keep(
        self: &Arc<Self>,
        digest: [u8; 32],
        part: Part,
        length: u64,
        body: axum::body::Body,
    ) -> Result<Status, Refused> {
        if !self.busy().uploading.insert((digest, part)) {
            return Err(Refused::stale(format!("{} is being uploaded", part.name())));
        }
        // Dropped as this ends, or as the request is cut short.
        let _uploading = Uploading {
            setups: self,
            key: (digest, part),
            part: self.dir_of(&digest).join(format!("{}.part", part.name())),
        };
        self.receive(digest, part, length, body).await?;
        self.wake.notify_all();
        Ok(self.status(&digest))
    }

    async fn receive(
        &self,
        digest: [u8; 32],
        part: Part,
        length: u64,
        body: axum::body::Body,
    ) -> Result<(), Refused> {
        let dir = self.dir_of(&digest);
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
    /// uploads left idle.
    pub(super) fn round(&self) -> Result<()> {
        for digest in self.all()? {
            let dir = self.dir_of(&digest);
            match self.status(&digest) {
                Status::Queued => self.verify(&digest),
                Status::Verifying if dir.join("verified").exists() => {
                    if let Err(e) = self.install(&digest) {
                        tracing::error!(setup = %hex(&digest), "its keys not installed: {e:#}");
                    }
                }
                // Its transcript, if the hub stopped before it was deleted.
                Status::Testing => {
                    for part in Part::ALL {
                        let _ = std::fs::remove_file(dir.join(part.file()));
                    }
                }
                Status::Uploading { .. } if idle(&dir) => {
                    // No upload of it starts meanwhile.
                    let busy = self.busy();
                    if busy.uploading.iter().any(|(d, _)| *d == digest) {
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
    fn verify(&self, digest: &[u8; 32]) {
        let circuit = self.public.join("groth16_circuit.bin");
        if !circuit.exists() {
            // The hub's to mend: no attempt of hers counted meanwhile.
            tracing::error!(
                "no SP1 circuit at {}: no holder's setup is checked until there is",
                circuit.display()
            );
            return;
        }
        let dir = self.dir_of(digest);
        let attempts: u32 = std::fs::read_to_string(dir.join("attempts"))
            .ok()
            .and_then(|a| a.trim().parse().ok())
            .unwrap_or(0);
        if attempts >= ATTEMPTS {
            return self.fail(digest, "its check was cut short twice", false);
        }
        let count = |n: u32| write_whole(&dir.join("attempts"), n.to_string().as_bytes());
        if let Err(e) = count(attempts + 1) {
            tracing::error!(setup = %hex(digest), "its check not started: {e:#}");
            return;
        }
        self.busy().verifying = Some(*digest);
        let checked = self.check(digest, &circuit);
        self.busy().verifying = None;
        match checked {
            Checked::Verified => {
                if let Err(e) = write_whole(&dir.join("verified"), b"") {
                    tracing::error!(setup = %hex(digest), "its check not kept: {e:#}");
                }
                tracing::info!(setup = %hex(digest), "a holder's setup checked");
            }
            Checked::Refused(why) => self.fail(digest, &why, false),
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

    /// Check setup `digest` against SP1's `circuit`.
    fn check(&self, digest: &[u8; 32], circuit: &Path) -> Checked {
        let dir = self.dir_of(digest);
        let keys = dir.join("keys");
        let _ = std::fs::remove_dir_all(&keys);
        let mut command = std::process::Command::new(&self.verifier);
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
                    "licash-setup verify ended {status}: {last}"
                ))
            }
        }
        match key_at_keys(&keys) {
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
    fn install(&self, digest: &[u8; 32]) -> Result<()> {
        let dir = self.dir_of(digest);
        let status = std::process::Command::new(&self.installer)
            .arg("setup-install")
            .arg(dir.join("keys"))
            .arg(self.installed(digest))
            .status()
            .with_context(|| format!("run {}", self.installer))?;
        if !status.success() {
            bail!("{} setup-install: {status}", self.installer);
        }
        let key = key_at(&self.installed(digest))?;
        if key.digest() != *digest {
            // Never: its keys were checked.
            self.fail(digest, "its keys installed are of another key", false);
            return Ok(());
        }
        for part in Part::ALL {
            let _ = std::fs::remove_file(dir.join(part.file()));
        }
        tracing::info!(setup = %hex(digest), "a holder's setup installed: its test proof next");
        Ok(())
    }

    /// The setups installed, not ready and not refused: for the prover to
    /// test ([`super::prover`]).
    pub fn to_test(&self) -> Vec<[u8; 32]> {
        let all = self.all().unwrap_or_default();
        all.into_iter()
            .filter(|d| self.status(d) == Status::Testing)
            .collect()
    }

    /// The test proof of setup `digest` at `proof` (its `proof.json`),
    /// of `program`: ready if it verifies under the setup's key, else
    /// refused.
    pub fn tested(&self, digest: &[u8; 32], program: &[u8; 32], proof: &Path) {
        let verified = (|| -> Result<()> {
            let key = key_at(&self.installed(digest))?;
            let json: serde_json::Value = serde_json::from_slice(&std::fs::read(proof)?)?;
            let field = |name: &str| -> Result<Vec<u8>> {
                Ok(::hex::decode(
                    json[name].as_str().with_context(|| format!("no {name}"))?,
                )?)
            };
            if field("image_id")? != program {
                bail!("a test proof of another program");
            }
            let seal = lichen_babe::statement::proof_from_seal(&field("seal")?)?;
            let kind = lichen_babe::statement::Kind::Sp1Own(*program, Arc::new(key));
            if !kind.verify(&field("journal")?, &seal) {
                bail!("a proof under its keys does not verify under its key");
            }
            Ok(())
        })();
        match verified {
            Ok(()) => match write_whole(&self.dir_of(digest).join("ready"), b"") {
                Ok(()) => tracing::info!(setup = %hex(digest), "a holder's setup ready"),
                Err(e) => tracing::error!(setup = %hex(digest), "its readiness not kept: {e:#}"),
            },
            Err(e) => self.fail(digest, &format!("its test proof: {e:#}"), true),
        }
    }

    /// A test proof of setup `digest` failed: whether to try again (else
    /// refused, after [`TESTS`]).
    pub fn test_failed(&self, digest: &[u8; 32]) -> bool {
        let path = self.dir_of(digest).join("tests");
        let tests: u32 = std::fs::read_to_string(&path)
            .ok()
            .and_then(|a| a.trim().parse().ok())
            .unwrap_or(0)
            + 1;
        let _ = write_whole(&path, tests.to_string().as_bytes());
        if tests >= TESTS {
            self.fail(
                digest,
                &format!(
                    "its test proof failed {tests} times: see setups/{}/test/prover.log",
                    hex(digest)
                ),
                true,
            );
            return false;
        }
        true
    }
}

enum Bound {
    Other(String),
    Failed(anyhow::Error),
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
    key: ([u8; 32], Part),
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
    key: ([u8; 32], Part),
    part: PathBuf,
}

impl Drop for Uploading<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.part);
        self.setups.busy().uploading.remove(&self.key);
    }
}

/// The parts of the transcript at `dir` held whole.
fn held(dir: &Path) -> Vec<Part> {
    Part::ALL
        .into_iter()
        .filter(|p| dir.join(p.file()).exists())
        .collect()
}

/// The key a check derived, at `keys`.
fn key_at_keys(keys: &Path) -> Result<Key> {
    let bytes = std::fs::read(keys.join("groth16_vk.bin")).context("no verifying key derived")?;
    Key::from_gnark(&bytes)
}

/// The key of the setup installed at `dir`.
fn key_at(dir: &Path) -> Result<Key> {
    key_at_keys(&dir.join(CIRCUIT_VERSION))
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
    use bitcoin::hashes::Hash as _;
    use bitcoin::secp256k1::{Keypair, Secp256k1};

    fn coin(keypair: &Keypair, sats: u64) -> TxOut {
        let key = keypair.x_only_public_key().0;
        TxOut {
            value: bitcoin::Amount::from_sat(sats),
            script_pubkey: bitcoin::ScriptBuf::new_p2tr_tweaked(
                bitcoin::key::TweakedPublicKey::dangerous_assume_tweaked(key),
            ),
        }
    }

    fn sign(keypair: &Keypair, digest: &[u8; 32], o: &OutPoint) -> Vec<u8> {
        let message =
            bitcoin::secp256k1::Message::from_digest(upload_digest(digest, &o.txid, o.vout));
        Secp256k1::new()
            .sign_schnorr_no_aux_rand(&message, keypair)
            .as_ref()
            .to_vec()
    }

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

    const FEE: u64 = 40_000;

    /// An upload is taken only of a size SP1's circuit's may be, from a
    /// confirmed P2TR coin worth the fee whose key signed for the setup;
    /// a coin signs for one setup ever, a setup is one coin's.
    #[test]
    fn an_upload_is_a_coins_worth_the_fee_signed_for_one_setup() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let secp = Secp256k1::new();
        let keypair = Keypair::from_seckey_slice(&secp, &[3; 32]).unwrap();
        let other = Keypair::from_seckey_slice(&secp, &[4; 32]).unwrap();
        let o = OutPoint::new(bitcoin::Txid::from_byte_array([1; 32]), 0);
        let (d, e) = ([7; 32], [8; 32]);
        let len = Some(*Part::Phase1.sizes().start());
        let c = coin(&keypair, FEE);
        let sig = sign(&keypair, &d, &o);
        let admit = |d: &[u8; 32], len, c: Option<&TxOut>, sig: &[u8]| {
            s.admit(d, Part::Phase1, len, &o, c, sig, FEE)
                .err()
                .map(|r| r.reason)
        };
        let refused = |r: Option<String>, why: &str| {
            let r = r.expect("refused");
            assert!(r.contains(why), "{r}");
        };
        refused(admit(&d, None, Some(&c), &sig), "length");
        refused(admit(&d, Some(10), Some(&c), &sig), "of 10 bytes");
        refused(admit(&d, len, None, &sig), "no confirmed coin");
        refused(
            admit(&d, len, Some(&coin(&keypair, FEE - 1)), &sig),
            "worth less",
        );
        refused(admit(&d, len, Some(&coin(&other, FEE)), &sig), "signed");
        refused(admit(&e, len, Some(&c), &sig), "signed");
        assert_eq!(s.status(&d), Status::Absent);
        assert_eq!(admit(&d, len, Some(&c), &sig), None);
        assert_eq!(s.status(&d), Status::Uploading { parts: vec![] });
        // Again: the same coin, the same setup.
        assert_eq!(admit(&d, len, Some(&c), &sig), None);
        // The coin signs for no other setup.
        refused(
            admit(&e, len, Some(&c), &sign(&keypair, &e, &o)),
            "another setup",
        );
        // Nor is the setup another coin's.
        let p = OutPoint::new(bitcoin::Txid::from_byte_array([2; 32]), 0);
        let by_other = s.admit(
            &d,
            Part::Phase1,
            len,
            &p,
            Some(&c),
            &sign(&keypair, &d, &p),
            FEE,
        );
        assert!(by_other.err().unwrap().reason.contains("another coin"));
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
            .block_on(s.keep(d, part, length, body))
    }

    /// A part is kept whole or not at all; once both are, the setup is
    /// checked. One that doesn't verify is refused, its reason said.
    #[test]
    fn a_setup_whole_is_checked_and_one_that_does_not_verify_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), &exits(tmp.path(), VERIFY_REFUSED), "false");
        let d = [7; 32];
        std::fs::create_dir_all(s.dir_of(&d)).unwrap();
        assert!(put(&s, d, Part::Phase1, vec![1; 10], 11).is_err());
        assert!(put(&s, d, Part::Phase1, vec![1; 12], 11).is_err());
        assert_eq!(s.status(&d), Status::Uploading { parts: vec![] });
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
        match s.status(&d) {
            Status::Failed { reason } => assert!(reason.contains("does not verify"), "{reason}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            std::fs::read_to_string(s.dir_of(&d).join("attempts")).unwrap(),
            "1"
        );
        assert!(s.ready(&d).is_none());
    }

    /// A setup refused keeps none of its gigabytes: its transcript and its
    /// keys are deleted, its reason kept.
    #[test]
    fn a_setup_refused_keeps_no_transcript_nor_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), &exits(tmp.path(), VERIFY_REFUSED), "false");
        let d = [7; 32];
        let dir = s.dir_of(&d);
        std::fs::create_dir_all(dir.join("keys")).unwrap();
        std::fs::create_dir_all(s.installed(&d)).unwrap();
        for part in Part::ALL {
            std::fs::write(dir.join(part.file()), b"x").unwrap();
        }
        s.round().unwrap();
        assert!(matches!(s.status(&d), Status::Failed { .. }));
        assert!(held(&dir).is_empty());
        assert!(!dir.join("keys").exists() && !s.installed(&d).exists());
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
            let dir = s.dir_of(&d);
            std::fs::create_dir_all(&dir).unwrap();
            for part in Part::ALL {
                std::fs::write(dir.join(part.file()), b"x").unwrap();
            }
            (tmp, s)
        };
        let attempts = |s: &Setups| std::fs::read_to_string(s.dir_of(&d).join("attempts")).ok();
        // Crashed (2), failed of the machine (1), derived no key: tried
        // again, until cut short twice.
        for verifier in [2, 1, 0] {
            let (_tmp, s) = queued(&|dir| exits(dir, verifier));
            s.round().unwrap();
            assert_eq!(s.status(&d), Status::Queued, "{verifier}");
            s.round().unwrap();
            assert_eq!(s.status(&d), Status::Queued, "{verifier}");
            assert_eq!(attempts(&s).as_deref(), Some("2"));
            s.round().unwrap();
            match s.status(&d) {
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
        assert_eq!(s.status(&d), Status::Queued);
        assert_eq!(attempts(&s).as_deref(), Some("0"));
        let (tmp, s) = queued(&|dir| exits(dir, 0));
        std::fs::remove_file(tmp.path().join("public/groth16_circuit.bin")).unwrap();
        for _ in 0..3 {
            s.round().unwrap();
        }
        assert_eq!(s.status(&d), Status::Queued);
        assert_eq!(attempts(&s), None);
    }

    /// An upload idle is dropped whole, its place among the setups pending
    /// freed: one holding no part sooner. Its coin may upload it again.
    #[test]
    fn an_idle_upload_is_dropped_and_frees_its_place() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let secp = Secp256k1::new();
        let keypair = Keypair::from_seckey_slice(&secp, &[3; 32]).unwrap();
        let o = OutPoint::new(bitcoin::Txid::from_byte_array([1; 32]), 0);
        let (d, e) = ([7; 32], [8; 32]);
        let len = Some(*Part::Phase1.sizes().start());
        let c = coin(&keypair, FEE);
        drop(
            s.admit(
                &d,
                Part::Phase1,
                len,
                &o,
                Some(&c),
                &sign(&keypair, &d, &o),
                FEE,
            )
            .unwrap(),
        );
        // Another, holding a part.
        std::fs::create_dir_all(s.dir_of(&e)).unwrap();
        std::fs::write(s.dir_of(&e).join(Part::Phase1.file()), b"x").unwrap();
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
        aged(&s.dir_of(&d), IDLE_EMPTY);
        aged(&s.dir_of(&e), IDLE_EMPTY);
        s.round().unwrap();
        assert_eq!(s.status(&d), Status::Absent);
        assert!(!s.dir_of(&d).exists());
        assert_eq!(s.pending().unwrap(), 1);
        aged(&s.dir_of(&e), IDLE);
        s.round().unwrap();
        assert_eq!(s.pending().unwrap(), 0);
        // Its coin uploads it again, and signs for no other.
        drop(
            s.admit(
                &d,
                Part::Phase1,
                len,
                &o,
                Some(&c),
                &sign(&keypair, &d, &o),
                FEE,
            )
            .unwrap(),
        );
        let other = s.admit(
            &e,
            Part::Phase1,
            len,
            &o,
            Some(&c),
            &sign(&keypair, &e, &o),
            FEE,
        );
        assert!(other.err().unwrap().reason.contains("another setup"));
    }

    /// Admissions at once take no more than the places among the setups
    /// pending, bind a coin to one setup only, and take no room promised
    /// to a part admitted before and not kept yet.
    #[test]
    fn admissions_at_once_take_no_more_than_the_places_and_the_room() {
        let secp = Secp256k1::new();
        let keypair = Keypair::from_seckey_slice(&secp, &[3; 32]).unwrap();
        let c = coin(&keypair, FEE);
        let len = Some(*Part::Phase1.sizes().start());
        let outpoint = |i: u8| OutPoint::new(bitcoin::Txid::from_byte_array([i; 32]), 0);
        // `n` admissions at once, of setups 10, 11, ..., the coin of each
        // `coin_of` it: the setups admitted.
        let at_once = |s: &Arc<Setups>, n: u8, coin_of: fn(u8) -> u8| -> Vec<[u8; 32]> {
            let start = std::sync::Barrier::new(n.into());
            std::thread::scope(|scope| {
                let admitting: Vec<_> = (0..n)
                    .map(|i| {
                        let (d, o) = ([10 + i; 32], outpoint(coin_of(i)));
                        let (s, start, c) = (s.clone(), &start, &c);
                        scope.spawn(move || {
                            let sig = sign(&keypair, &d, &o);
                            start.wait();
                            let admitted = s.admit(&d, Part::Phase1, len, &o, Some(c), &sig, FEE);
                            admitted.is_ok().then_some(d)
                        })
                    })
                    .collect();
                let admitted = admitting.into_iter().map(|t| t.join().unwrap());
                admitted.flatten().collect()
            })
        };
        // As many as there are places, of setups of coins of their own.
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        assert_eq!(at_once(&s, 8, |i| i + 1).len(), MAX_PENDING);
        assert_eq!(s.pending().unwrap(), MAX_PENDING);
        // One, of setups of one coin.
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let admitted = at_once(&s, 8, |_| 1);
        assert_eq!(admitted.len(), 1);
        assert_eq!(s.pending().unwrap(), 1);
        let by_coin =
            std::fs::read_to_string(s.dir.join("coins").join(format!("{}:0", outpoint(1).txid)));
        assert_eq!(by_coin.unwrap(), hex(&admitted[0]));
        // Room for two parts of the first phase: a part of the second
        // waits for one of them to be kept or refused.
        let tmp = tempfile::tempdir().unwrap();
        let mut s = setups(tmp.path(), "false", "false");
        Arc::get_mut(&mut s).unwrap().free = |_| Ok(DISK_SPARE + 2 * Part::Phase1.sizes().end());
        let (d, e) = ([7; 32], [8; 32]);
        let (o, p) = (outpoint(1), outpoint(2));
        let admit = |d: &[u8; 32], part: Part, o: &OutPoint| {
            let len = Some(*part.sizes().start());
            s.admit(d, part, len, o, Some(&c), &sign(&keypair, d, o), FEE)
        };
        let first = admit(&d, Part::Phase1, &o).unwrap();
        let _second = admit(&e, Part::Phase1, &p).unwrap();
        let refused = admit(&d, Part::Phase2, &o).err().unwrap();
        assert!(refused.reason.contains("no room"), "{}", refused.reason);
        drop(first);
        drop(admit(&d, Part::Phase2, &o).unwrap());
    }

    /// An upload cut short (its request's time up) leaves no part behind
    /// and holds nothing back: the part may be uploaded again at once.
    #[test]
    fn an_upload_cut_short_holds_nothing_back() {
        let tmp = tempfile::tempdir().unwrap();
        let s = setups(tmp.path(), "false", "false");
        let d = [7; 32];
        std::fs::create_dir_all(s.dir_of(&d)).unwrap();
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
                s.keep(d, Part::Phase1, 11, body),
            )
            .await
        });
        assert!(cut.is_err());
        assert!(s.busy().uploading.is_empty());
        assert!(!s.dir_of(&d).join("phase1.part").exists());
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
        let dir = s.dir_of(&d);
        std::fs::create_dir_all(&dir).unwrap();
        for part in Part::ALL {
            std::fs::write(dir.join(part.file()), b"x").unwrap();
        }
        std::fs::write(dir.join("attempts"), b"2").unwrap();
        assert_eq!(s.status(&d), Status::Queued);
        s.round().unwrap();
        assert_eq!(
            s.status(&d),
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
        std::fs::create_dir_all(s.dir_of(&d)).unwrap();
        for _ in 1..TESTS {
            assert!(s.test_failed(&d));
        }
        std::fs::create_dir_all(s.installed(&d)).unwrap();
        assert!(!s.test_failed(&d));
        assert!(matches!(s.status(&d), Status::Failed { .. }));
        // Its keys kept, for the operator to try it again.
        assert!(s.installed(&d).exists());
        let e = [8; 32];
        std::fs::create_dir_all(s.dir_of(&e)).unwrap();
        let proof = tmp.path().join("proof.json");
        std::fs::write(&proof, b"{}").unwrap();
        s.tested(&e, &[1; 32], &proof);
        assert!(matches!(s.status(&e), Status::Failed { .. }));
        assert!(s.ready(&e).is_none());
    }
}
