//! Dust donations: what the wallet holds at a hub or a bridge that is too
//! little to pay out, which its owner may give whole to whoever holds it,
//! no fee, so as to empty the wallet. Only what the hub or bridge offers
//! exactly is listed, and a donation is made only when asked for, once per
//! call: never by the wallet of its own accord.
//!
//! What each call does over the SDK's wallet on any transport is for the
//! browser's wallet to share; the wallet's calls are native.

use licash_wallet::Transport;

#[cfg(feature = "native")]
use super::Wallet;
use crate::LicashError;

/// Who holds a balance to donate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum DustPlace {
    /// Notes at a hub: given to the hub.
    Hub,
    /// An account at a bridge: given to its operator.
    Bridge,
}

/// A balance the wallet may donate ([`Wallet::donate_dust`]): all it holds
/// there, `amount_msat`, offered as exactly that amount.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct Dust {
    pub place: DustPlace,
    /// The hub's or the bridge's URL: what [`Wallet::donate_dust`] takes.
    pub url: String,
    /// What to call it: the bridge's name, else its URL; a hub's URL.
    pub name: String,
    pub amount_msat: u64,
}

/// What the wallet may donate, the hubs' first: each hub's from the notes it
/// holds there, each bridge's as its account says. A bridge that does not
/// answer is left out.
pub async fn list<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
) -> Result<Vec<Dust>, LicashError> {
    let mut found: Vec<Dust> = (wallet.hub_dust()?.into_iter())
        .map(|d| Dust {
            place: DustPlace::Hub,
            name: d.hub.clone(),
            url: d.hub,
            amount_msat: d.amount.msat(),
        })
        .collect();
    for bridge in wallet.bridges()? {
        let account = match wallet.bridge_account(&bridge.url).await {
            Ok(account) => account,
            Err(e) => {
                tracing::info!(url = %bridge.url, "dust at a bridge not asked: {e}");
                continue;
            }
        };
        if let Some(amount_msat) = account.dust.filter(|&d| d > 0) {
            found.push(Dust {
                place: DustPlace::Bridge,
                name: bridge.info.name.unwrap_or_else(|| bridge.url.clone()),
                url: bridge.url,
                amount_msat,
            });
        }
    }
    Ok(found)
}

/// Give what the wallet holds at the hub or bridge at `url`, exactly
/// `amount_msat`, to it: refused unless that is what it offers now
/// ([`list`]). A donation to a bridge whose answer did not come is kept,
/// and asked again by each round.
pub async fn donate<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    place: DustPlace,
    url: &str,
    amount_msat: u64,
) -> Result<(), LicashError> {
    let amount = crate::msat(amount_msat);
    match place {
        DustPlace::Hub => wallet.donate_dust(url, amount).await.map(drop)?,
        DustPlace::Bridge => wallet.donate_bridge_dust(url, amount).await.map(drop)?,
    }
    Ok(())
}

#[cfg(feature = "native")]
#[uniffi::export]
impl Wallet {
    /// The balances at hubs and bridges that may be donated: those too
    /// little to pay out, each exactly as the hub or bridge offers it.
    pub fn dust(&self) -> Result<Vec<Dust>, LicashError> {
        let _timed = crate::log::timed("dust");
        self.operation(list(&self.wallet))
    }

    /// Give the hub or bridge at `url` what the wallet holds there,
    /// exactly `amount_msat` as [`Wallet::dust`] listed it, no fee: refused
    /// if it is not that now. For the owner to ask, once shown who gets how
    /// much; never done by the wallet itself.
    pub fn donate_dust(
        &self,
        place: DustPlace,
        url: String,
        amount_msat: u64,
    ) -> Result<(), LicashError> {
        let _timed = crate::log::timed("donate_dust");
        self.operation(donate(&self.wallet, place, &url, amount_msat))
    }
}
