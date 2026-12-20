//! A wallet's extra codes: codes to be paid in notes at, each of its own
//! keys, derived from the wallet's seed and its number, so that no two of
//! them, nor any of them and the wallet's own code, show one owner. One
//! for each pseudonym, say.
//!
//! An extra code names no mailbox: it is paid at its hubs' inboxes only,
//! where a payment waits as long as the hub keeps it
//! ([`licash_api::inbox::Terms::kept_for`]) at most. Each is
//! kept by a wallet of its own, an ordinary wallet file beside this one
//! (`<file>.codes/<number>.sqlite`) of a seed derived from this wallet's,
//! which collects what is paid to it ([`Wallet::collect_codes`]) and pays
//! it at once to this wallet's own code, less its hub's fee: so this
//! wallet's notes are all of its own keys, as every build of it takes
//! them, and a build without extra codes never opens their files.
//!
//! The codes made are listed in this wallet's file (`codes`, version
//! [`VERSION`]), made as the first is: a file of another version of it has
//! no extra codes for this build. A code listed whose file is missing (the
//! wallet restored from a backup, say) has it made again, its hubs' inboxes
//! looked through from their start.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

use licash::{
    address::{Address, OwnerKeys},
    amount::Msat,
    crypto::tagged_hash,
    spend::ChainProfile,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::{
    hub_url, in_lane, now, Error, Invoice, Lane, Paid, PaymentCode, PaymentNote, Received, Sent,
    Transport, Wallet,
};

/// The most characters of a code's label.
pub const MAX_LABEL: usize = 40;

const COMPONENT: &str = "codes";
const VERSION: i64 = 1;

/// No foreign keys, indexes or triggers: nothing an earlier build writing
/// the wallet's tables could ever trip over.
const SCHEMA: &str = "
-- The wallet's extra codes, by number, from 1: what its owner calls each.
CREATE TABLE codes (
    idx INTEGER PRIMARY KEY,
    label TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
";

/// An extra code of the wallet ([`Wallet::add_code`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraCode {
    /// Its number, from 1: the same code again, from the same seed.
    pub index: u32,
    pub label: String,
    pub created_at: i64,
    /// The address it is paid at, which no other code of the wallet shares.
    pub address: Address,
}

/// What [`Wallet::collect_codes`] did.
#[derive(Debug, Default)]
pub struct CodesCollected {
    /// The payments taken at each code, by its number.
    pub received: Vec<(u32, Received)>,
    /// What each code paid this wallet of what it held, by its number.
    pub swept: Vec<(u32, Paid)>,
    /// The codes not looked through, or whose notes were not paid on, and
    /// why: looked at again next time.
    pub failed: Vec<(u32, String)>,
}

/// What happened at an extra code ([`Wallet::code_activity`]).
#[derive(Clone, Debug)]
pub struct CodeActivity {
    pub code: ExtraCode,
    /// The payments taken there, newest first.
    pub received: Vec<Received>,
    /// What their notes say, by payment id in hex.
    pub notes: BTreeMap<String, PaymentNote>,
    /// Its payments to this wallet, of what it was paid: each, by its id,
    /// taken by this wallet as a payment of that id.
    pub swept: Vec<Sent>,
}

/// The numbers and labels of the extra codes in `c`, by number.
pub(crate) fn listed(c: &Connection) -> Result<Vec<(u32, String)>, Error> {
    if component_version(c)? != Some(VERSION) {
        return Ok(Vec::new());
    }
    let mut stmt = c.prepare("SELECT idx, label FROM codes ORDER BY idx")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Add to `tx` the extra codes `codes` (number and label) it has not: none
/// is changed. Refused if the file keeps codes as a later version does.
pub(crate) fn restore(tx: &Transaction<'_>, codes: &[(u32, String)]) -> Result<(), Error> {
    if codes.is_empty() {
        return Ok(());
    }
    if !writable(tx)? {
        return Err(Error::Invalid(
            "extra codes, the wallet's file keeping them as a later version does".into(),
        ));
    }
    for (index, label) in codes {
        tx.execute(
            "INSERT INTO codes (idx, label, created_at) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
            params![index, code_label(label)?, licash_store::now()],
        )?;
    }
    Ok(())
}

impl<T: Transport> Wallet<T> {
    /// The wallet's extra codes, by number.
    pub fn codes(&self) -> Result<Vec<ExtraCode>, Error> {
        let rows: Vec<(i64, String, i64)> = self.store.read(|c| {
            if component_version(c)? != Some(VERSION) {
                return Ok(Vec::new());
            }
            let mut stmt = c.prepare("SELECT idx, label, created_at FROM codes ORDER BY idx")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        rows.into_iter()
            .map(|(index, label, created_at)| {
                let index = u32::try_from(index).map_err(crate::invalid)?;
                Ok(ExtraCode {
                    index,
                    label,
                    created_at,
                    address: self.code_keys(index)?.address(),
                })
            })
            .collect()
    }

    /// A new extra code, called `label` (its words one space apart, at most
    /// [`MAX_LABEL`] characters): the next number's, its wallet made and
    /// at this wallet's hubs, their inboxes looked through from where this
    /// wallet's are, as nothing was paid to it before.
    pub async fn add_code(&self, label: &str) -> Result<ExtraCode, Error> {
        let label = code_label(label)?;
        let _alone = self.code_wallets.lock().await;
        let index = self.store.write(|tx| {
            if !writable(tx)? {
                return Err(Error::Invalid(
                    "extra codes, the wallet's file keeping them as a later version does".into(),
                ));
            }
            let last: i64 =
                tx.query_row("SELECT COALESCE(MAX(idx), 0) FROM codes", [], |r| r.get(0))?;
            tx.execute(
                "INSERT INTO codes (idx, label, created_at) VALUES (?1, ?2, ?3)",
                params![last + 1, label, licash_store::now()],
            )?;
            u32::try_from(last + 1).map_err(crate::invalid)
        })?;
        let wallet = self.code_wallet(index)?;
        for (url, _) in self.hubs()? {
            if let Err(e) = wallet.add_trusted_hub(&url).await {
                tracing::warn!(%url, index, "a hub of an extra code not added yet: {e}");
            }
        }
        // Looked through from where this wallet is: nothing paid it before.
        for (url, _) in wallet.hubs()? {
            if let Some(after) = self.inbox_after(&url)? {
                wallet.start_inbox_at(&url, after)?;
            }
        }
        let code = self.codes()?.into_iter().find(|c| c.index == index);
        code.ok_or_else(|| Error::Setup("an extra code made, then gone".into()))
    }

    /// The payment code of extra code `index` at the first
    /// [`crate::CODE_HUBS`] of `hubs`, as [`Wallet::payment_code`] says,
    /// naming no mailbox.
    pub fn extra_code(&self, index: u32, hubs: &[String]) -> Result<PaymentCode, Error> {
        let code = self.codes()?.into_iter().find(|c| c.index == index);
        let code = code.ok_or_else(|| Error::Invalid(format!("no extra code {index}")))?;
        self.code_of(code.address, false, hubs)
    }

    /// Collect what was paid to each extra code at its hubs, this wallet's,
    /// and pay what each holds to this wallet, at its hub, as a payment it
    /// collects there: [`Wallet::collect_inbox`] does, then takes it. Its hub's fee is taken from it: what holds no more than the
    /// fee waits for more. Once at a time: none while another collects.
    pub async fn collect_codes(&self) -> Result<CodesCollected, Error> {
        self.collect_codes_with(&crate::delivery::Collection::default())
            .await
    }

    pub(crate) async fn collect_codes_with(
        &self,
        collection: &crate::delivery::Collection,
    ) -> Result<CodesCollected, Error> {
        let mut collected = CodesCollected::default();
        let Some(_once) = Once::take(&self.collecting_codes) else {
            return Ok(collected);
        };
        for code in self.codes()? {
            let index = code.index;
            if let Err(e) = self.collect_code(index, &mut collected, collection).await {
                tracing::warn!(index, "extra code not collected: {e}");
                collected.failed.push((index, e.to_string()));
            }
        }
        Ok(collected)
    }

    /// Take `payment`, handed over rather than collected at its hub's inbox,
    /// at the extra code it pays, if it pays one: kept by that code's
    /// wallet, which pays it on to this one as it does what it collects
    /// ([`Wallet::collect_codes`]). Its hub must be one this wallet trusts:
    /// added to that code's wallet if it has not yet. Else as
    /// [`Wallet::receive`] fails: [`Error::PaysNothing`] if it pays none.
    pub async fn receive_at_code(
        &self,
        payment: &licash_api::Payment,
    ) -> Result<(u32, Received), Error> {
        // Under a keyset of a hub trusted here: its URL as this wallet has it.
        let _alone = self.code_wallets.lock().await;
        let url = self.open_payment(payment)?.url;
        for code in self.codes()? {
            let wallet = self.code_wallet(code.index)?;
            let received = match wallet.receive(payment) {
                Err(Error::UnknownHub(_)) => {
                    wallet.add_trusted_hub(&url).await?;
                    wallet.receive(payment)
                }
                received => received,
            };
            match received {
                Err(Error::PaysNothing) => continue,
                received => return received.map(|r| (code.index, r)),
            }
        }
        Err(Error::PaysNothing)
    }

    async fn collect_code(
        &self,
        index: u32,
        collected: &mut CodesCollected,
        collection: &crate::delivery::Collection,
    ) -> Result<(), Error> {
        let _alone = self.code_wallets.lock().await;
        let wallet = self.code_wallet(index)?;
        // Its payments to this wallet under way, first: their notes held
        // until done. In a lane of their own, as each payment on.
        in_lane(Lane::Fresh, wallet.resume()).await?;
        let added: Vec<String> = wallet.hubs()?.into_iter().map(|(url, _)| url).collect();
        for (url, _) in &self.hubs()? {
            if !added.contains(url) {
                if let Err(e) = wallet.add_trusted_hub(url).await {
                    tracing::warn!(%url, index, "a hub of an extra code not added yet: {e}");
                }
            }
        }
        let inboxed = wallet.collect_own_inbox(collection).await?;
        for (url, reason) in inboxed.failed {
            collected.failed.push((index, format!("{url}: {reason}")));
        }
        collected
            .received
            .extend(inboxed.received.into_iter().map(|r| (index, r)));
        // On regtest, for tests, at once.
        let waits = self.network() != ChainProfile::Core30DefaultRegtest;
        let (receipts, sends) = (wallet.receipts()?, wallet.sends()?);
        let (seed, me) = (self.code_seed(index), self.address());
        for balance in wallet.balance()? {
            let url = balance.hub;
            let Some(amount) = sweepable(balance.available, |a| wallet.send_fee(&url, a).ok())
            else {
                continue;
            };
            let due = sweep_due(&seed, &url, &receipts, &sends, &me);
            if waits && due.is_some_and(|due| now() < due) {
                continue;
            }
            let code = self.code_of(me, false, std::slice::from_ref(&url))?;
            let code = code.licash.ok_or_else(|| Error::Setup("no code".into()))?;
            // Apart from the payments it took, and its other payments on.
            let paying = wallet.pay_code(&url, &code, amount);
            match in_lane(Lane::Fresh, paying).await {
                Ok(paid) => {
                    // Not kept at the hub: taken here, as no inbox has it.
                    if !paid.kept {
                        match self.receive(&paid.payment) {
                            Ok(_) | Err(Error::AlreadyReceived) => {}
                            Err(e) => tracing::warn!(index, "an extra code's payment: {e}"),
                        }
                    }
                    collected.swept.push((index, paid));
                }
                Err(e) => collected.failed.push((index, format!("{url}: {e}"))),
            }
        }
        Ok(())
    }

    /// Ask the provider at `provider` for an invoice paying extra code
    /// `index` `amount` at the hub at `url`, as [`Wallet::invoice_through`]
    /// asks one for this wallet: the provider learns that code's address,
    /// never this wallet's. Its notes are claimed by that code's wallet,
    /// once paid ([`Wallet::follow_code_invoice`], or as
    /// [`Wallet::collect_codes`] looks), and paid on to this wallet as
    /// what it collects is.
    pub async fn invoice_at_code(
        &self,
        index: u32,
        provider: &str,
        url: &str,
        amount: Msat,
        memo: Option<&str>,
    ) -> Result<Invoice, Error> {
        if !self.codes()?.iter().any(|c| c.index == index) {
            return Err(Error::Invalid(format!("no extra code {index}")));
        }
        let url = hub_url(url)?;
        // A hub of this wallet's, trusted here.
        let _alone = self.code_wallets.lock().await;
        if !self.trusts(&url)? {
            return Err(Error::UnknownHub(url));
        }
        let wallet = self.code_wallet(index)?;
        if !wallet.hubs()?.iter().any(|(u, _)| *u == url) {
            wallet.add_trusted_hub(&url).await?;
        }
        wallet.invoice_through(provider, &url, amount, memo).await
    }

    /// Take the invoice of `hash` asked for extra code `index` on
    /// ([`Wallet::invoice_at_code`]), as [`Wallet::follow_invoice`] does
    /// this wallet's: where it stands. While that code's wallet is in use,
    /// as it is collected, where it stood last.
    pub async fn follow_code_invoice(&self, index: u32, hash: &str) -> Result<Invoice, Error> {
        if !self.codes()?.iter().any(|c| c.index == index) {
            return Err(Error::Invalid(format!("no extra code {index}")));
        }
        let Ok(_alone) = self.code_wallets.try_lock() else {
            let hash = hash.to_ascii_lowercase();
            let invoices = self.code_invoices(index)?;
            return (invoices.into_iter().find(|i| i.hash == hash))
                .ok_or(Error::UnknownPayment(hash));
        };
        self.code_wallet(index)?.follow_invoice(hash).await
    }

    /// The invoices asked for extra code `index`
    /// ([`Wallet::invoice_at_code`]), newest first.
    pub fn code_invoices(&self, index: u32) -> Result<Vec<Invoice>, Error> {
        if !self.codes()?.iter().any(|c| c.index == index) {
            return Err(Error::Invalid(format!("no extra code {index}")));
        }
        if !licash_store::exists(&self.code_file(index)) {
            return Ok(Vec::new());
        }
        self.code_wallet(index)?.invoices()
    }

    /// What happened at each extra code: the payments taken there, what
    /// their notes say, and what it paid this wallet.
    pub fn code_activity(&self) -> Result<Vec<CodeActivity>, Error> {
        let mut activity = Vec::new();
        for code in self.codes()? {
            if !licash_store::exists(&self.code_file(code.index)) {
                activity.push(CodeActivity {
                    code,
                    received: Vec::new(),
                    notes: BTreeMap::new(),
                    swept: Vec::new(),
                });
                continue;
            }
            let wallet = self.code_wallet(code.index)?;
            let address = self.address();
            let swept = wallet.sends()?.into_iter();
            activity.push(CodeActivity {
                received: wallet.receipts()?,
                notes: wallet.payment_notes()?,
                swept: swept.filter(|s| s.payee == address).collect(),
                code,
            });
        }
        Ok(activity)
    }

    /// The owner's keys of extra code `index`.
    fn code_keys(&self, index: u32) -> Result<OwnerKeys, Error> {
        Ok(OwnerKeys::from_seed(&self.code_seed(index))?)
    }

    fn code_seed(&self, index: u32) -> [u8; 32] {
        tagged_hash(
            "licash/code/seed",
            &[&self.keys.codes, &index.to_be_bytes()],
        )
    }

    /// The owner's keys of the extra code at `address`, if one of this
    /// wallet's is.
    pub(crate) fn code_owner(&self, address: &Address) -> Result<Option<OwnerKeys>, Error> {
        let code = self.codes()?.into_iter().find(|c| c.address == *address);
        code.map(|c| self.code_keys(c.index)).transpose()
    }

    /// The file of the wallet of extra code `index`.
    fn code_file(&self, index: u32) -> PathBuf {
        let mut dir = self.store.path().as_os_str().to_owned();
        dir.push(".codes");
        PathBuf::from(dir).join(format!("{index}.sqlite"))
    }

    pub(super) fn remove_code_hub(
        &self,
        tx: &Transaction<'_>,
        codes: &[ExtraCode],
        url: &str,
    ) -> Result<(), Error> {
        match component_version(tx)? {
            None => return Ok(()),
            Some(VERSION) => (),
            Some(_) => {
                return Err(Error::Invalid(
                    "update the wallet to check its extra codes".into(),
                ))
            }
        }
        let urls = {
            let mut query = tx.prepare(
                "SELECT url FROM hub_urls WHERE hub = (SELECT hub FROM hub_urls WHERE url = ?1)",
            )?;
            let rows = query.query_map([url], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        // The parent stays trusted until every child is done. If interrupted,
        // the next collection adds the parent's hubs back to its children.
        for code in codes {
            if !licash_store::exists(&self.code_file(code.index)) {
                continue;
            }
            self.code_wallet(code.index)?.store.write(|tx| {
                for url in &urls {
                    if let Some(hub) = crate::remove::removable(tx, url)? {
                        tx.execute("UPDATE hubs SET trusted = 0 WHERE id = ?1", [hub])?;
                        break;
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// The wallet of extra code `index`, reaching its hubs by this
    /// wallet's transport, collecting as this one does
    /// ([`Wallet::collect_minimum`]): made if missing.
    fn code_wallet(&self, index: u32) -> Result<Wallet<Lent<'_, T>>, Error> {
        let path = self.code_file(index);
        let seed = self.code_seed(index);
        let mut wallet = if licash_store::exists(&path) {
            Wallet::open_with_seed(&path, &seed, Lent(&self.transport))?
        } else {
            if let Some(dir) = path.parent() {
                private_dir(dir)?;
            }
            Wallet::create_without_seed(&path, &seed, self.network, Lent(&self.transport))?
        };
        wallet.set_collect_minimum(self.collect_minimum());
        // Its address is the code's, handed out as it is.
        wallet.one_time_receives = false;
        Ok(wallet)
    }

    /// The last entry of the inbox of the hub at `url` the wallet looked
    /// through, if any.
    fn inbox_after(&self, url: &str) -> Result<Option<i64>, Error> {
        let url = hub_url(url)?;
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT h.inbox_after FROM hub_urls u JOIN hubs h ON h.id = u.hub
                 WHERE u.url = ?1",
                [url],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
        })
    }

    /// Look through the inbox of the hub at `url` after entry `after`, if
    /// the wallet never looked through it.
    pub(crate) fn start_inbox_at(&self, url: &str, after: i64) -> Result<(), Error> {
        let url = hub_url(url)?;
        self.store.write(|tx| {
            tx.execute(
                "UPDATE hubs SET inbox_after = ?2
                 WHERE inbox_after IS NULL AND id = (SELECT hub FROM hub_urls WHERE url = ?1)",
                params![url, after],
            )?;
            Ok(())
        })
    }
}

/// How long, in seconds, an extra code holds a payment it took before
/// paying it on: at least the least, at most the most, a time of the
/// payment's own unknown to the hub, so that the hub cannot tell which
/// payment on follows which payment taken by when they came.
pub const SWEEP_AFTER: (i64, i64) = (60, 30 * 60);

/// When the extra code of `seed` is to pay on what it holds at the hub at
/// `url`: once the first payment it took there since it last paid this
/// wallet, `me`, has waited its time ([`SWEEP_AFTER`]). None if it took
/// none since: what it holds waited already.
fn sweep_due(
    seed: &[u8; 32],
    url: &str,
    receipts: &[Received],
    sends: &[Sent],
    me: &Address,
) -> Option<i64> {
    let paid_on = sends
        .iter()
        .filter(|s| {
            s.hub == url && s.payee == *me && !matches!(s.state, crate::State::Abandoned(_))
        })
        .map(|s| s.created_at)
        .max();
    receipts
        .iter()
        .filter(|r| r.hub == url && paid_on.is_none_or(|at| r.received_at > at))
        .map(|r| r.received_at.saturating_add(sweep_delay(seed, &r.id)))
        .min()
}

/// How long the extra code of `seed` holds payment `id` ([`SWEEP_AFTER`]).
fn sweep_delay(seed: &[u8; 32], id: &str) -> i64 {
    let (least, most) = SWEEP_AFTER;
    let hash = tagged_hash("licash/code/sweep", &[seed, id.as_bytes()]);
    let mut drawn = [0; 8];
    drawn.copy_from_slice(&hash[..8]);
    let span = u64::try_from(most - least + 1).unwrap_or(1);
    least + i64::try_from(u64::from_be_bytes(drawn) % span).unwrap_or(0)
}

/// The most of `available` notes a wallet can pay, its hub's fee on top
/// (`fee_of` an amount: none if it cannot be paid): none if it cannot pay
/// anything. What is left of `available` is the fee, and what the notes
/// cannot make into change.
pub(crate) fn sweepable(available: Msat, fee_of: impl Fn(Msat) -> Option<Msat>) -> Option<Msat> {
    let fits = |amount: u64| {
        let amount = Msat::from_msat(amount);
        fee_of(amount).is_some_and(|fee| amount.saturating_add(fee) <= available)
    };
    let (mut low, mut high) = (0u64, available.msat());
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        if fits(mid) {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    (low > 0).then_some(Msat::from_msat(low))
}

/// `label` as kept: its words one space apart, at most [`MAX_LABEL`]
/// characters, not empty.
pub(crate) fn code_label(label: &str) -> Result<String, Error> {
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    if label.is_empty() {
        return Err(Error::Invalid("a code's label says nothing".into()));
    }
    if label.chars().count() > MAX_LABEL {
        return Err(Error::Invalid(format!(
            "a code's label of more than {MAX_LABEL} characters"
        )));
    }
    Ok(label)
}

/// Taken while held: once at a time.
struct Once<'a>(&'a AtomicBool);

impl<'a> Once<'a> {
    fn take(flag: &'a AtomicBool) -> Option<Self> {
        let free = flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire);
        free.ok().map(|_| Self(flag))
    }
}

impl Drop for Once<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// `dir`, made readable by its owner only, if missing. In a browser,
/// SQLite's files are named by their paths, in no directory to make.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub(crate) fn private_dir(_: &std::path::Path) -> Result<(), Error> {
    Ok(())
}

/// `dir`, made readable by its owner only, if missing.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
pub(crate) fn private_dir(dir: &std::path::Path) -> Result<(), Error> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(dir)
        .map_err(|e| Error::Setup(format!("{}: {e}", dir.display())))
}

fn component_version(c: &Connection) -> Result<Option<i64>, Error> {
    licash_store::component_version(c, COMPONENT).map_err(stored)
}

pub(crate) fn stored(e: licash_store::Error) -> Error {
    match e {
        licash_store::Error::Sqlite(e) => Error::Storage(e),
        e => Error::Setup(e.to_string()),
    }
}

/// Make the codes' table in `tx`, if none: whether this build writes it.
fn writable(tx: &Transaction) -> Result<bool, Error> {
    match component_version(tx)? {
        Some(VERSION) => Ok(true),
        Some(_) => Ok(false),
        None => {
            licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(stored)?;
            Ok(true)
        }
    }
}

/// A wallet's transport lent: as the wallet of an extra code reaches its
/// hubs, by its wallet's ([`Wallet::collect_codes`]). Private, rather than
/// `Transport for &T`, which would claim the impl for every borrowed
/// transport downstream.
pub(crate) struct Lent<'a, T>(pub(crate) &'a T);

impl<T: Transport> Transport for Lent<'_, T> {
    fn request(
        &self,
        url: &str,
        body: Option<Vec<u8>>,
    ) -> impl std::future::Future<Output = Result<crate::Response, String>> + Send {
        self.0.request(url, body)
    }

    fn download(
        &self,
        url: &str,
        max: usize,
    ) -> impl std::future::Future<Output = Result<crate::Response, String>> + Send {
        self.0.download(url, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payment_taken_is_paid_on_after_a_time_of_its_own_within_bounds() {
        let (least, most) = SWEEP_AFTER;
        let delays: Vec<i64> = (0..200)
            .map(|i| sweep_delay(&[7; 32], &format!("{i:064x}")))
            .collect();
        assert!(
            delays.iter().all(|d| (least..=most).contains(d)),
            "{delays:?}"
        );
        // Spread, not one time: the hub cannot tell it.
        assert!(delays.iter().max().unwrap() - delays.iter().min().unwrap() > (most - least) / 2);
        // The same payment's the same, run after run; another seed's not.
        assert_eq!(sweep_delay(&[7; 32], "ab"), sweep_delay(&[7; 32], "ab"));
        assert_ne!(sweep_delay(&[7; 32], "ab"), sweep_delay(&[8; 32], "ab"));
    }

    #[test]
    fn what_a_code_holds_is_due_once_its_first_payment_since_it_paid_on_waited() {
        let me = OwnerKeys::from_seed(&[1; 32]).unwrap().address();
        let other = OwnerKeys::from_seed(&[2; 32]).unwrap().address();
        let seed = [3; 32];
        let (hub, elsewhere) = ("http://hub", "http://other");
        let got = |id: &str, hub: &str, at| Received {
            id: id.into(),
            hub: hub.into(),
            amount: Msat::sats(10),
            received_at: at,
        };
        let sent = |payee: &Address, at, state| Sent {
            id: "s".into(),
            hub: hub.into(),
            payee: *payee,
            amount: Msat::sats(5),
            fee: Msat::sats(1),
            state,
            created_at: at,
            maintenance: false,
            paid_hub: false,
            dust_donation: false,
        };
        // Nothing taken: nothing to wait for.
        assert_eq!(sweep_due(&seed, hub, &[], &[], &me), None);
        let receipts = [
            got("a", hub, 1_000),
            got("b", hub, 2_000),
            got("c", elsewhere, 0),
        ];
        let due = |sends: &[Sent]| sweep_due(&seed, hub, &receipts, sends, &me);
        let (a, b) = (
            1_000 + sweep_delay(&seed, "a"),
            2_000 + sweep_delay(&seed, "b"),
        );
        assert_eq!(due(&[]), Some(a.min(b)));
        // Paid on after the first: the second's time; a payment elsewhere,
        // or given up, is not paying on.
        assert_eq!(due(&[sent(&me, 1_500, crate::State::Done)]), Some(b));
        assert_eq!(
            due(&[sent(&other, 1_500, crate::State::Done)]),
            Some(a.min(b))
        );
        let gone = crate::State::Abandoned("no".into());
        assert_eq!(due(&[sent(&me, 1_500, gone)]), Some(a.min(b)));
        // Paid on after both: what is left waited already.
        assert_eq!(due(&[sent(&me, 2_500, crate::State::Done)]), None);
    }

    #[test]
    fn a_label_is_its_words_one_space_apart_and_says_something() {
        assert_eq!(code_label("  Alice \n online ").unwrap(), "Alice online");
        assert!(code_label(" \t ").is_err());
        assert!(code_label(&"x".repeat(MAX_LABEL)).is_ok());
        assert!(code_label(&"é".repeat(MAX_LABEL + 1)).is_err());
    }
}
