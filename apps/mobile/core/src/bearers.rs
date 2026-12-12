//! Bearer notes in the apps' records ([`BearerItem`], [`ScanRead`],
//! [`Scanned::Bearer`]) and the calls over the SDK's wallet on any
//! transport, shared by the native wallet and the browser's: the same names
//! and JSON on Android, the desktop host and the web worker.
//!
//! A bearer note is money in text: whoever holds it may take it, it has no
//! cap and never expires, and nothing is reclaimed unless its owner
//! recovers it ([`recover`]). Looking ([`check`]) never sweeps.

use std::sync::Mutex;

use licash_wallet::{
    Bearer, BearerDrop, BearerNote, BearerRead, BearerReader, BearerState, Msat, Transport,
};

use crate::{
    history::{received_activity, swept_activity},
    Activity, LicashError, Scanned,
};

/// How long, in ms, an animated QR code shows each of its frames.
#[cfg_attr(feature = "native", uniffi::export)]
pub fn bearer_frame_ms() -> u32 {
    licash_wallet::frames::FRAME_MS
}

/// Where a bearer note stands, as the apps say it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum BearerStatus {
    /// Being made: finished, or found unpaid, by [`resume`].
    Making,
    /// Made here, in limbo until someone takes it or its owner recovers it.
    Waiting,
    /// Being swept into this wallet.
    Taking,
    /// Made here, and recovered.
    TakenBack,
    /// Taken here from someone.
    Received,
    /// Somebody else took it.
    Claimed,
    /// Making it paid nothing.
    Failed,
}

/// A bearer note this wallet made or took.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct BearerItem {
    /// A hash of its seed, in hex: what [`recover`] takes.
    pub id: String,
    /// Made here, or taken from someone.
    pub made: bool,
    /// Its hub's URL.
    pub hub: String,
    pub amount_msat: u64,
    pub state: BearerStatus,
    /// Its text, to hand over or show again: only while it waits, as it is
    /// money.
    pub text: Option<String>,
    /// When, in seconds since 1970.
    pub created_at: i64,
    /// When a hub was last asked whether somebody took it.
    pub checked_at: Option<i64>,
    /// When it was taken, or found taken, or failed.
    pub settled_at: Option<i64>,
    pub reason: Option<String>,
}

/// What a scanner's text made of the frames of an animated bearer QR code
/// ([`BearerScan::read`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScanRead {
    /// Not a frame of a bearer note: any other scan, read as such.
    NotAFrame,
    /// Frames are being read, `percent` of the note (0 to 99).
    Progress { percent: u8 },
    /// All of it: the note's `text`, to scan as any text
    /// ([`Scanned::Bearer`]).
    Complete { text: String },
    /// The frames were whole but are no bearer note: reading starts afresh.
    Invalid { reason: String },
}

/// Reads the frames of an animated bearer QR code, in any order, as a
/// camera sees them.
#[cfg_attr(feature = "native", derive(uniffi::Object))]
pub struct BearerScan(Mutex<BearerReader>);

#[cfg_attr(feature = "native", uniffi::export)]
impl BearerScan {
    #[cfg_attr(feature = "native", uniffi::constructor)]
    pub fn new() -> Self {
        Self(Mutex::new(BearerReader::new()))
    }

    /// Takes the text the camera read.
    pub fn read(&self, text: String) -> ScanRead {
        let read = self.0.lock().unwrap_or_else(|e| e.into_inner()).read(&text);
        match read {
            BearerRead::NotAFrame => ScanRead::NotAFrame,
            BearerRead::Progress { percent } => ScanRead::Progress { percent },
            BearerRead::Complete(note) => ScanRead::Complete {
                text: note.to_string(),
            },
            BearerRead::Invalid(e) => ScanRead::Invalid {
                reason: e.to_string(),
            },
        }
    }

    /// Forget the frames read: for a new scan.
    pub fn reset(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = BearerReader::new();
    }
}

impl Default for BearerScan {
    fn default() -> Self {
        Self::new()
    }
}

/// The frames of the QR code of the bearer note `text`, to show in a loop,
/// [`bearer_frame_ms`] each: one if it fits a static code.
#[cfg_attr(feature = "native", uniffi::export)]
pub fn bearer_frames(text: String) -> Result<Vec<String>, LicashError> {
    let note: BearerNote = text.trim().parse()?;
    Ok(note.qr_frames()?)
}

fn status(state: BearerState, made: bool) -> BearerStatus {
    match (state, made) {
        (BearerState::Making, _) => BearerStatus::Making,
        (BearerState::Pending, _) => BearerStatus::Waiting,
        (BearerState::Taking, _) => BearerStatus::Taking,
        (BearerState::Taken, true) => BearerStatus::TakenBack,
        (BearerState::Taken, false) => BearerStatus::Received,
        (BearerState::Claimed, _) => BearerStatus::Claimed,
        _ => BearerStatus::Failed,
    }
}

fn item(bearer: Bearer) -> BearerItem {
    BearerItem {
        state: status(bearer.state, bearer.made),
        id: bearer.id,
        made: bearer.made,
        hub: bearer.url,
        amount_msat: bearer.amount.msat(),
        text: bearer.text,
        created_at: bearer.created_at,
        checked_at: bearer.checked_at,
        settled_at: bearer.settled_at,
        reason: bearer.reason,
    }
}

/// What the bearer note `note` is to this wallet, asking no hub.
pub fn scanned<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    note: &BearerNote,
) -> Result<Scanned, LicashError> {
    let preview = wallet.preview_bearer(note)?;
    Ok(Scanned::Bearer {
        id: preview.id,
        amount_msat: preview.amount.msat(),
        hub: preview.url,
        trusted: preview.trusted,
        fee_msat: preview.sweep_fee.map(Msat::msat),
        made_here: preview.made_here,
        state: preview.state.map(|state| status(state, preview.made_here)),
        text: note.to_string(),
    })
}

/// A bearer note left on Nostr relays: the code that finds it again, as
/// text and as its static QR code (upper case), the relays it names, and
/// the time, in seconds since the epoch, until which they keep it at
/// least. The note itself stays waiting, and its own text and code work as
/// before.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct BearerDropCode {
    pub text: String,
    pub qr: String,
    pub relays: Vec<String>,
    pub expires_at: u64,
}

/// What the bearer drop code `drop` is, asking no relay yet.
pub fn drop_scanned(drop: &BearerDrop) -> Scanned {
    Scanned::BearerDrop {
        relays: drop.relays().to_vec(),
        text: drop.to_string(),
    }
}

/// The code of `note` left on `took`, the relays that took it, kept until
/// `expires_at`.
pub fn drop_code(
    note: &BearerNote,
    took: &[String],
    expires_at: u64,
) -> Result<BearerDropCode, LicashError> {
    let drop = BearerDrop::new(note, took)?;
    let text = drop.to_string();
    Ok(BearerDropCode {
        qr: text.to_ascii_uppercase(),
        relays: drop.relays().to_vec(),
        text,
        expires_at,
    })
}

/// The note of `drop` among `contents`, what its relays returned, as a
/// bearer note scanned ([`scanned`]).
pub fn drop_opened<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    drop: &BearerDrop,
    contents: &[String],
) -> Result<Scanned, LicashError> {
    let note = drop.open(contents).map_err(|_| {
        LicashError::invalid(
            "the relays hold no bearer note for this code: it may have expired, two weeks after \
             it was left",
        )
    })?;
    note.check(wallet.network())?;
    scanned(wallet, &note)
}

/// What making a bearer note costs ([`quote`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct BearerQuote {
    /// The hub's URL the note would be made at.
    pub hub: String,
    /// What making it charges, on top of its amount.
    pub fee_msat: u64,
    /// What taking it costs whoever takes it, at this hub's terms now: its
    /// whole amount if that is no more than the fee (taking it is then
    /// refused, nothing can be paid out of it).
    pub take_fee_msat: u64,
}

/// The hub to make a bearer note at: `hub` if named, else where the wallet
/// holds most notes.
fn hub_of<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    hub: Option<&str>,
) -> Result<String, LicashError> {
    match hub.map(str::trim).filter(|h| !h.is_empty()) {
        Some(hub) => Ok(hub.to_owned()),
        None => richest_hub(wallet),
    }
}

/// What making a bearer note of `amount_msat` at `hub` costs, as [`make`]
/// charges it, asking no hub. Exact unless the wallet's notes change
/// before it is made (another payment) or the hub's agreed fees do. No
/// amount is too small to make.
pub fn quote<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    hub: Option<&str>,
    amount_msat: u64,
) -> Result<BearerQuote, LicashError> {
    let quote = wallet.quote_bearer(&hub_of(wallet, hub)?, Msat::from_msat(amount_msat))?;
    Ok(BearerQuote {
        hub: quote.url,
        fee_msat: quote.fee.msat(),
        take_fee_msat: quote.take_fee.msat(),
    })
}

/// Make a bearer note of `amount_msat` at `hub`: where the wallet holds
/// most notes if none is named.
pub async fn make<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    hub: Option<&str>,
    amount_msat: u64,
) -> Result<BearerItem, LicashError> {
    let hub = hub_of(wallet, hub)?;
    Ok(item(
        wallet
            .make_bearer(&hub, Msat::from_msat(amount_msat))
            .await?,
    ))
}

fn richest_hub<T: Transport>(wallet: &licash_wallet::Wallet<T>) -> Result<String, LicashError> {
    let held = wallet.balance()?;
    let best = held.into_iter().max_by_key(|b| b.available);
    match best {
        Some(b) => Ok(b.hub),
        None => match wallet.hubs()?.into_iter().next() {
            Some((url, _)) => Ok(url),
            None => Err(LicashError::invalid("no hub trusted to make it at")),
        },
    }
}

/// Take the bearer note `text`: under a hub trusted, or any if `trust`,
/// which it then is. The line of the notes it brought: the note's amount,
/// and what taking it cost as the fee (as [`Scanned::Bearer`] said it
/// would, if the hub's terms did not change), the balance up by the amount
/// less the fee.
pub async fn take<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    text: &str,
    trust: bool,
) -> Result<Activity, LicashError> {
    let note: BearerNote = text.trim().parse()?;
    let taken = match wallet.take_bearer(&note).await {
        Err(licash_wallet::Error::UnknownHub(url)) if trust => {
            wallet.add_hub(&url).await?;
            wallet.take_bearer(&note).await?
        }
        taken => taken?,
    };
    Ok(swept_activity(
        received_activity(&taken.received, None),
        &taken.bearer,
    ))
}

/// Recover the bearer note `id` this wallet made: never done by itself. The
/// line is as [`take`]'s.
pub async fn recover<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    id: &str,
) -> Result<Activity, LicashError> {
    let taken = wallet.recover_bearer(id.trim()).await?;
    Ok(swept_activity(
        received_activity(&taken.received, None),
        &taken.bearer,
    ))
}

/// The bearer notes this wallet made or took, newest first.
pub fn list<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
) -> Result<Vec<BearerItem>, LicashError> {
    Ok(wallet.bearers()?.into_iter().map(item).collect())
}

/// Ask the hubs whether the bearer notes in limbo were taken: never sweeps.
pub async fn check<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
) -> Result<Vec<BearerItem>, LicashError> {
    Ok(wallet
        .check_bearers()
        .await?
        .into_iter()
        .map(item)
        .collect())
}

/// Finish the bearer notes left being made or taken; never starts a
/// recovery. What cannot go on yet is logged, and tried again next time.
pub async fn resume<T: Transport>(wallet: &licash_wallet::Wallet<T>) {
    match wallet.resume_bearers().await {
        Ok(resumed) => {
            for (id, reason) in &resumed.failed {
                tracing::info!(%id, %reason, "a bearer note not finished yet");
            }
        }
        Err(e) => tracing::warn!(%e, "bearer notes not resumed"),
    }
}
