//! Lightning Addresses of donations (LUD-16): `name@domain`, its domain the
//! provider's public URL's ([`Provider::names_domain`]), its name made of a
//! wallet's code ([`licash_wallet::donation_name`]) and registered by the
//! wallet ([`Provider::register_name`]), paid as the code's LNURL is.
//!
//! A name is bound to its code: the provider makes it of the code itself,
//! so no one registers a name paying another wallet. Registering only makes
//! the code known under its name; any code's LNURL takes donations without.
//! New names are bounded by source and in all ([`MAX_NAMES`]): past those,
//! a wallet shows its LNURL instead. A new name costs the provider's
//! [`crate::DonationTerms::name_fee`], paid in notes to its address with
//! the request: anyone may make codes, so names for free would let one
//! client with many sources take them all.
//!
//! The payment is the payer's alone to spend on a name: a hub that released
//! it knows its spend and could ask the same name request first, for a code
//! of its own, so its note must prove the code asked
//! ([`licash_wallet::Wallet::payer_code`]), which neither the hub nor
//! anyone seeing the payment can make.
//!
//! A payment is released by its hub before the provider sees it, so no
//! refusal after it is taken may strand it: each payment is bound to one
//! name before it is taken (`provider_name_fees`), and the same request
//! again resumes where the last stopped.

use licash::{amount::Msat, spend::ChainProfile};
use licash_api::{Payment, Problem};
use licash_wallet::{donation_name, Transport};
use rusqlite::{params, OptionalExtension};

use crate::{store, unavailable, Provider};

/// The component of the names registered, and its version.
const COMPONENT: &str = "provider_names";
const VERSION: i64 = 1;

const SCHEMA: &str = "
-- The names of the Lightning Addresses of donations (`crate::names`): each
-- the name of `code`, its text as the provider writes it, registered from
-- `source`, if known, at `created_at`.
CREATE TABLE provider_names (
    name TEXT PRIMARY KEY,
    code TEXT NOT NULL,
    source BLOB,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX provider_names_source ON provider_names (source, created_at);
";

/// The component of the payments for names, and its version: apart from
/// [`COMPONENT`], which files of older providers keep at its version.
const FEES_COMPONENT: &str = "provider_name_fees";
const FEES_VERSION: i64 = 1;

const FEES_SCHEMA: &str = "
-- The payments taken for names: each, by its id, for the name `name` alone,
-- recorded before it is taken.
CREATE TABLE provider_name_fees (
    payment BLOB PRIMARY KEY,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
";

/// The most names registered in all: past it, none new.
pub const MAX_NAMES: i64 = 100_000;

/// Seconds over which one source registers at most [`crate::PER_SOURCE`]
/// new names.
const SOURCE_WINDOW: i64 = 3600;

/// What a donation to a Lightning Address says of itself, as LNURL-pay
/// metadata (LUD-16): what [`crate::METADATA`] says, and the address.
pub fn named_metadata(address: &str) -> String {
    serde_json::json!([
        ["text/plain", "A donation to a Licash wallet"],
        ["text/identifier", address],
    ])
    .to_string()
}

/// The domain of the Lightning Addresses served at the public URL `url`,
/// `host` or `host:port`, on `network`: none unless `url` is an origin, no
/// path, as `.well-known` is at its root, and over HTTPS, or HTTP to an
/// onion service or on regtest, as payers ask.
pub fn names_domain(url: &str, network: ChainProfile) -> Option<String> {
    let url = url.trim_end_matches('/').to_ascii_lowercase();
    let (secure, origin) = match url.split_once("://")? {
        ("https", origin) => (true, origin),
        ("http", origin) => (false, origin),
        _ => return None,
    };
    if origin.is_empty() || origin.contains(['/', '?', '#', '@']) {
        return None;
    }
    let host = origin.split(':').next().unwrap_or(origin);
    let plain_ok = host.ends_with(".onion") || network == ChainProfile::Core30DefaultRegtest;
    (secure || plain_ok).then(|| origin.to_owned())
}

/// Lightning Addresses of donations.
impl<T: Transport> Provider<T> {
    /// The names' table, made if missing: with donations taken.
    pub(crate) fn keep_names(&self) -> Result<(), crate::Error> {
        self.store.write(|tx| {
            licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(store::setup)?;
            licash_store::component_in(tx, FEES_COMPONENT, FEES_VERSION, FEES_SCHEMA)
                .map_err(store::setup)
        })
    }

    /// The domain of the Lightning Addresses of donations it serves, if it
    /// takes donations at a public URL that serves them ([`names_domain`]).
    pub fn names_domain(&self) -> Option<String> {
        let url = &self.donations.as_ref()?.url;
        names_domain(url, self.wallet.network())
    }

    /// Register the name of the Lightning Address of donations to the
    /// wallet of `code`, asked from `source`, if known, paid by `payment`
    /// if a new name costs anything: its name. Again and again, as kept,
    /// paid nothing more. Unavailable past [`crate::PER_SOURCE`] new from
    /// `source` within an hour, or [`MAX_NAMES`] in all, nothing taken;
    /// declined, nothing taken, unpaid or paid too little, paid by a
    /// payment whose note does not prove `code` its payer's, or by a
    /// payment for another name; refused if the provider serves no names,
    /// or another code has the name.
    pub fn register_name(
        &self,
        code: &str,
        payment: Option<&Payment>,
        source: Option<&[u8]>,
    ) -> Result<String, Problem> {
        if self.names_domain().is_none() {
            return Err(crate::declined(
                "the provider serves no Lightning Addresses",
            ));
        }
        let code = self.payee(code)?;
        let name = donation_name(&code);
        let text = code.to_string();
        let fee = self.donation_terms().map_or(Msat::ZERO, |t| t.name_fee);
        let at = store::now();
        if self.kept_name(&name, &text)? {
            return Ok(name);
        }
        // Checked as it would be taken, nothing taken: refused, its payer
        // may hand it over again.
        let paid = match (fee.is_zero(), payment) {
            (true, _) => None,
            (false, None) => {
                return Err(crate::declined(format!(
                    "a Lightning Address costs {fee} here"
                )))
            }
            (false, Some(payment)) => {
                let (id, amount) = self.wallet.preview_payment(payment).map_err(|e| {
                    crate::declined(format!("a payment the provider cannot take: {e}"))
                })?;
                if amount < fee {
                    return Err(crate::declined(format!(
                        "a Lightning Address costs {fee} here, paid {amount}"
                    )));
                }
                let payer = self.wallet.payer_code(payment).map_err(|e| {
                    crate::declined(format!("a payment the provider cannot take: {e}"))
                })?;
                if payer.is_none_or(|payer| donation_name(&payer) != name) {
                    return Err(crate::declined(
                        "a payment not shown, by its note, paid by the code asked",
                    ));
                }
                Some((hex::decode(id).map_err(unavailable)?, payment))
            }
        };
        let pid = paid.as_ref().map(|(id, _)| id.as_slice());
        let claimed = self
            .store
            .write(|tx| {
                // A payment bound to this name already: resumed, past the
                // bounds it was checked against then.
                let bound: Option<String> = match pid {
                    Some(pid) => tx
                        .query_row(
                            "SELECT name FROM provider_name_fees WHERE payment = ?1",
                            [pid],
                            |r| r.get(0),
                        )
                        .optional()?,
                    None => None,
                };
                match bound {
                    Some(bound) if bound == name => return Ok(Ok(())),
                    Some(_) => {
                        return Ok(Err(crate::declined(
                            "a payment taken for another Lightning Address",
                        )))
                    }
                    None => {}
                }
                let all: i64 =
                    tx.query_row("SELECT count(*) FROM provider_names", [], |r| r.get(0))?;
                if all >= MAX_NAMES {
                    return Ok(Err(unavailable("no more Lightning Addresses now")));
                }
                if let Some(source) = source {
                    let lately: u32 = tx.query_row(
                        "SELECT count(*) FROM provider_names WHERE source = ?1 AND created_at > ?2",
                        params![source, at - SOURCE_WINDOW],
                        |r| r.get(0),
                    )?;
                    if lately >= crate::PER_SOURCE {
                        return Ok(Err(unavailable(
                            "too many Lightning Addresses asked from this source: try again later",
                        )));
                    }
                }
                if let Some(pid) = pid {
                    tx.execute(
                        "INSERT INTO provider_name_fees (payment, name, created_at)
                         VALUES (?1, ?2, ?3)",
                        params![pid, name, at],
                    )?;
                }
                Ok(Ok(()))
            })
            .map_err(unavailable)?;
        claimed?;
        if let Some((_, payment)) = paid {
            // Bound to this name, it pays for no other whatever happens
            // now; failing, the same request takes it again.
            self.wallet
                .receive_once(payment)
                .map_err(|e| unavailable(format!("the payment not taken yet: {e}")))?;
        }
        let registered = self
            .store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO provider_names (name, code, source, created_at)
                     VALUES (?1, ?2, ?3, ?4) ON CONFLICT (name) DO NOTHING",
                    params![name, text, source, at],
                )?;
                let kept: String = tx.query_row(
                    "SELECT code FROM provider_names WHERE name = ?1",
                    [&name],
                    |r| r.get(0),
                )?;
                Ok(kept == text)
            })
            .map_err(unavailable)?;
        match registered {
            true => Ok(name),
            false => Err(Problem::invalid("another code has the name of this one")),
        }
    }

    /// Whether `name` is registered to the code `text`: an error if to
    /// another.
    fn kept_name(&self, name: &str, text: &str) -> Result<bool, Problem> {
        let kept: Option<String> = self
            .store
            .read(|c| {
                Ok(c.query_row(
                    "SELECT code FROM provider_names WHERE name = ?1",
                    [name],
                    |r| r.get(0),
                )
                .optional()?)
            })
            .map_err(unavailable)?;
        match kept {
            Some(kept) if kept == text => Ok(true),
            Some(_) => Err(Problem::invalid("another code has the name of this one")),
            None => Ok(false),
        }
    }

    /// The code registered under `name`, as written in an address, and the
    /// metadata its donations commit to: refused if none is.
    pub fn named(&self, name: &str) -> Result<(String, String), Problem> {
        let Some(domain) = self.names_domain() else {
            return Err(crate::declined(
                "the provider serves no Lightning Addresses",
            ));
        };
        let name = name.to_ascii_lowercase();
        let code: Option<String> = self
            .store
            .write(|tx| {
                let code = tx
                    .query_row(
                        "SELECT code FROM provider_names WHERE name = ?1",
                        [&name],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(code)
            })
            .map_err(unavailable)?;
        let code = code.ok_or_else(|| Problem::invalid("no such Lightning Address"))?;
        Ok((code, named_metadata(&format!("{name}@{domain}"))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_served_at_an_origin_payers_ask_as_they_may() {
        let main = ChainProfile::Core30Mainnet;
        let regtest = ChainProfile::Core30DefaultRegtest;
        let domain = |url: &str, network| names_domain(url, network);
        assert_eq!(
            domain("https://Donate.Example/", main),
            Some("donate.example".into())
        );
        assert_eq!(
            domain("https://donate.example:8443", main),
            Some("donate.example:8443".into())
        );
        assert_eq!(domain("http://abc.onion", main), Some("abc.onion".into()));
        assert_eq!(
            domain("http://127.0.0.1:8080", regtest),
            Some("127.0.0.1:8080".into())
        );
        // A path: `.well-known` is not under it.
        assert_eq!(domain("https://example.com/donate", main), None);
        // Plain HTTP, but to an onion service or on regtest.
        assert_eq!(domain("http://donate.example", main), None);
        assert_eq!(domain("ftp://donate.example", main), None);
        assert_eq!(domain("https://", main), None);
    }

    #[test]
    fn a_named_donation_says_its_address() {
        let metadata = named_metadata("0123456789abcdef@donate.example");
        let entries: Vec<(String, String)> = serde_json::from_str(&metadata).unwrap();
        assert_eq!(
            entries,
            [
                ("text/plain".into(), "A donation to a Licash wallet".into()),
                (
                    "text/identifier".into(),
                    "0123456789abcdef@donate.example".into()
                ),
            ]
        );
    }
}
