//! Whether a hub shows every party the same keysets.
//!
//! A hub that issued one wallet notes under a keyset of its own would know
//! that wallet's notes wherever they are spent. A wallet therefore keeps
//! the keysets a hub first proved its own as the hub's for good
//! ([`Wallet::keep_info`](crate::Wallet)), and compares them with those
//! the swap providers it asks keep of the same hub ([`Wallet::witness`]).
//!
//! Each list is the hub's own word, signed by it ([`Pinned`]). Two lists
//! of one hub that differ are a dispute, kept as both: the hub's proof
//! that it told two parties two things, which anyone can check. A hub
//! disputed is no longer taken as a hub to add, to be paid at or to open a
//! contract with; its notes held stay spendable, and its contracts
//! recoverable. A provider's word without the hub's proof is a dispute of
//! nothing: it refuses that provider only, so that no provider can bar a
//! wallet from a hub by lying.
//!
//! The disputes are a component of their own in the wallet's file, made
//! the first time one is kept: a file without it holds none.

use std::collections::BTreeSet;

use licash::address::Address;
use licash_api::{swaps, Info, Pinned};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::{store::now, Error, Transport, Wallet};

const COMPONENT: &str = "disputes";
const VERSION: i64 = 1;
const SCHEMA: &str = "
-- Two lists of keysets the hub at `address` proved its own, which differ:
-- `kept`, the one the wallet kept, and `other`, the one `by` relayed
-- ('hub' if the hub said it to the wallet itself, else the provider's
-- URL). Each a Pinned, in JSON.
CREATE TABLE disputes (
    id INTEGER PRIMARY KEY,
    address BLOB NOT NULL,
    kept TEXT NOT NULL,
    other TEXT NOT NULL,
    by TEXT NOT NULL,
    at INTEGER NOT NULL,
    UNIQUE (address, kept, other)
) STRICT;
";

/// What a swap provider says of a hub's keysets, against those the wallet
/// keeps of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Witness {
    /// The provider keeps the keysets the wallet keeps.
    Confirmed,
    /// It names none there: a provider older than its telling, or one not
    /// at that hub.
    NotStated,
    /// It keeps others, which the hub proved its own: the hub showed two
    /// parties two lists. Kept as a dispute, the hub disputed from then on.
    Proven,
    /// It names others without the hub's proof: its own word, which proves
    /// nothing of the hub.
    Unproven,
}

/// What the swap providers asked say of the keysets of one hub, against
/// those the wallet keeps of it ([`Wallet::witnesses`]), each provider by
/// the URL it answered at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Witnessed {
    /// Those keeping the keysets the wallet keeps.
    pub confirmed: Vec<String>,
    /// Those naming none there: older, or not at that hub.
    pub not_stated: Vec<String>,
    /// Those naming others without the hub's proof, each with whether it
    /// served this wallet before ([`Wallet::proven_providers`]).
    pub unproven: Vec<(String, bool)>,
    /// Those relaying another list the hub proved: the hub is disputed.
    pub proven: Vec<String>,
}

impl Witnessed {
    /// Whether any provider answered of the hub at all.
    pub fn is_empty(&self) -> bool {
        self.confirmed.is_empty()
            && self.not_stated.is_empty()
            && self.unproven.is_empty()
            && self.proven.is_empty()
    }

    /// Why the hub at `url` is not to be added: a provider relayed another
    /// list the hub proved, or one that served the wallet before names
    /// others, on its own word. A stranger's word alone refuses nothing:
    /// anyone may announce a provider.
    pub fn refusal(&self, url: &str) -> Option<Error> {
        if !self.proven.is_empty() {
            return Some(refused(url));
        }
        let (known, _) = self.unproven.iter().find(|(_, served)| *served)?;
        Some(Error::Invalid(format!(
            "provider {known}, which served this wallet before, keeps other keysets of hub \
             {url} than the hub shows this wallet: not added"
        )))
    }
}

/// One dispute kept: the hub's two lists of keysets, each with its proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dispute {
    pub address: Address,
    /// The list the wallet kept.
    pub kept: Pinned,
    /// The other, and who relayed it: `hub` if the hub said it itself,
    /// else the provider's URL.
    pub other: Pinned,
    pub by: String,
    /// Seconds since 1970.
    pub at: i64,
}

/// The ids of `pinned` as a set: a hub's list compared without its order.
fn ids(pinned: &Pinned) -> Result<BTreeSet<[u8; 32]>, Error> {
    Ok(pinned
        .ids()
        .map_err(|p| Error::Invalid(p.message))?
        .into_iter()
        .collect())
}

/// Keep `kept` and `other`, two lists the hub at `address` proved, as a
/// dispute relayed `by`, in `tx`.
pub(crate) fn keep(
    tx: &Transaction,
    address: &Address,
    kept: &Pinned,
    other: &Pinned,
    by: &str,
) -> Result<(), Error> {
    licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA)
        .map_err(|e| Error::Setup(e.to_string()))?;
    let json = |p: &Pinned| serde_json::to_string(p).map_err(crate::invalid);
    tx.execute(
        "INSERT INTO disputes (address, kept, other, by, at) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT DO NOTHING",
        params![address.to_bytes(), json(kept)?, json(other)?, by, now()],
    )?;
    let hub = hex::encode(crate::HubId::of(address).0);
    tracing::warn!(%hub, %by, "the hub proved two lists of keysets: disputed");
    Ok(())
}

/// Whether a dispute of the hub at `address` is kept in `c`.
pub(crate) fn disputed_in(c: &Connection, address: &Address) -> Result<bool, Error> {
    if licash_store::component_version(c, COMPONENT)
        .map_err(|e| Error::Setup(e.to_string()))?
        .is_none()
    {
        return Ok(false);
    }
    Ok(c.query_row(
        "SELECT 1 FROM disputes WHERE address = ?1 LIMIT 1",
        [address.to_bytes()],
        |_| Ok(()),
    )
    .optional()?
    .is_some())
}

/// [`Error::Disputed`] of the hub at `url`.
pub(crate) fn refused(url: &str) -> Error {
    Error::Disputed {
        hub: url.to_owned(),
    }
}

impl<T: Transport> Wallet<T> {
    /// What the provider saying `provider` of itself says of the keysets
    /// of the hub saying `hub` of itself, against those the wallet keeps:
    /// the hub's kept ones if the wallet knows it, else those `hub` says,
    /// as before adding it. A list the hub proved and that differs is kept
    /// as a dispute ([`Witness::Proven`]), relayed by `by`, the provider's
    /// URL.
    pub fn witness(&self, hub: &Info, provider: &swaps::Info, by: &str) -> Result<Witness, Error> {
        let pinned = provider.hub(&hub.address).and_then(|h| h.pinned.as_ref());
        self.witness_pinned(hub, pinned, by)
    }

    /// [`Wallet::witness`] of a list of the hub's keysets `pinned` that
    /// `by` relays, such as the hub's announcement on Nostr (`nostr`):
    /// none relayed states nothing.
    pub fn witness_pinned(
        &self,
        hub: &Info,
        pinned: Option<&Pinned>,
        by: &str,
    ) -> Result<Witness, Error> {
        let Some(theirs) = pinned else {
            return Ok(Witness::NotStated);
        };
        let kept = match self.kept_pin(&hub.address)? {
            Some(kept) => kept,
            None => {
                if !hub.proved(self.network).unwrap_or(false) {
                    return Err(Error::Invalid("the hub proves no identity".into()));
                }
                Pinned::of(hub)
                    .map_err(|p| Error::Invalid(p.message))?
                    .ok_or_else(|| Error::Invalid("a hub without a proof".into()))?
            }
        };
        let Ok(other) = ids(theirs) else {
            return Ok(Witness::Unproven);
        };
        if other == ids(&kept)? {
            return Ok(Witness::Confirmed);
        }
        if theirs.verify(&hub.address, self.network).is_err() {
            return Ok(Witness::Unproven);
        }
        self.store
            .write(|tx| keep(tx, &hub.address, &kept, theirs, by))?;
        Ok(Witness::Proven)
    }

    /// What the providers `said`, each by the URL it answered at with what
    /// it says of itself, say of the keysets of the hub saying `hub` of
    /// itself ([`Wallet::witness`]): asked before adding a hub, as the
    /// providers are found.
    pub fn witnesses(
        &self,
        hub: &Info,
        said: impl IntoIterator<Item = (String, swaps::Info)>,
    ) -> Result<Witnessed, Error> {
        let served = self.proven_providers()?;
        let mut witnessed = Witnessed::default();
        for (url, info) in said {
            match self.witness(hub, &info, &url)? {
                Witness::Confirmed => witnessed.confirmed.push(url),
                Witness::NotStated => witnessed.not_stated.push(url),
                Witness::Proven => witnessed.proven.push(url),
                Witness::Unproven => {
                    let served = served.contains(&url);
                    witnessed.unproven.push((url, served));
                }
            }
        }
        Ok(witnessed)
    }

    /// Whether the hub at `address` is disputed: it proved two lists of
    /// keysets ([`Witness::Proven`]).
    pub fn disputed(&self, address: &Address) -> Result<bool, Error> {
        self.store.read(|c| disputed_in(c, address))
    }

    /// The disputes kept, the latest first.
    pub fn disputes(&self) -> Result<Vec<Dispute>, Error> {
        self.store.read(|c| {
            if licash_store::component_version(c, COMPONENT)
                .map_err(|e| Error::Setup(e.to_string()))?
                .is_none()
            {
                return Ok(Vec::new());
            }
            let mut stmt =
                c.prepare("SELECT address, kept, other, by, at FROM disputes ORDER BY id DESC")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            rows.map(|row| {
                let (address, kept, other, by, at) = row?;
                let pinned = |s: &str| serde_json::from_str(s).map_err(crate::invalid);
                Ok(Dispute {
                    address: Address::from_bytes(&address)?,
                    kept: pinned(&kept)?,
                    other: pinned(&other)?,
                    by,
                    at,
                })
            })
            .collect()
        })
    }

    /// Refused unless the provider at `by`, saying `provider` of itself,
    /// keeps the keysets this wallet keeps of the hub at `url`, saying
    /// `hub` of itself, or names none there ([`Wallet::witness`]).
    pub(crate) fn witnessed(
        &self,
        url: &str,
        hub: &Info,
        provider: &swaps::Info,
        by: &str,
    ) -> Result<(), Error> {
        match self.witness(hub, provider, by)? {
            Witness::Confirmed | Witness::NotStated => Ok(()),
            Witness::Proven => Err(refused(url)),
            Witness::Unproven => Err(Error::Invalid(format!(
                "provider {by} names other keysets of hub {url} than this wallet keeps, \
                 without the hub's proof: not used"
            ))),
        }
    }

    /// Refused if the hub at `url`, saying `info` of itself, is disputed.
    pub(crate) fn not_disputed(&self, url: &str, info: &Info) -> Result<(), Error> {
        match self.disputed(&info.address)? {
            true => Err(refused(url)),
            false => Ok(()),
        }
    }

    /// The keysets the wallet keeps of the hub at `address`, with the
    /// proof it kept them with: none if it knows no such hub.
    fn kept_pin(&self, address: &Address) -> Result<Option<Pinned>, Error> {
        let infos: Vec<String> = self.store.read(|c| {
            let mut stmt = c.prepare("SELECT info FROM hubs")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        for text in infos {
            let info: Info = serde_json::from_str(&text).map_err(crate::invalid)?;
            if info.address == *address {
                return Pinned::of(&info).map_err(|p| Error::Invalid(p.message));
            }
        }
        Ok(None)
    }
}
