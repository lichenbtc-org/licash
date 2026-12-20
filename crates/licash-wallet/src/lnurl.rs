//! Paying an LNURL-pay code (LUD-06) or a Lightning Address (LUD-16): the
//! payee's service is asked what it takes ([`Wallet::lnurl_pay_request`]),
//! then for an invoice of the amount chosen ([`Wallet::lnurl_invoice`]),
//! which is paid as any ([`Wallet::read_invoice`]). The invoice is checked
//! before it is handed back: of the wallet's network, asking exactly the
//! amount asked, and committing to the metadata the service showed, so the
//! service can't swap what is paid for.
//!
//! Only over HTTPS, or HTTP to an onion service, which Tor authenticates
//! (or on regtest), as the wallet reaches anyone else.

use bitcoin::hashes::{sha256, Hash};
use lightning_invoice::Bolt11InvoiceDescriptionRef;
use serde::Deserialize;

use crate::{Error, Msat, Transport, Wallet};
use licash::spend::ChainProfile;

/// What an LNURL-pay service takes, as it answered: in millisatoshis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayRequest {
    /// Where its invoices are asked for.
    pub callback: String,
    pub min_msat: u64,
    pub max_msat: u64,
    /// Its metadata, as it sent it: an invoice commits to its hash.
    pub metadata: String,
    /// What it says is paid for, in words, if it says.
    pub description: Option<String>,
    /// Whom it pays: the Lightning Address, or the service's host.
    pub payee: String,
}

impl PayRequest {
    /// The least whole satoshis it takes.
    pub fn min_sat(&self) -> u64 {
        self.min_msat.div_ceil(1000)
    }

    /// The most whole satoshis it takes.
    pub fn max_sat(&self) -> u64 {
        self.max_msat / 1000
    }
}

/// Where the LNURL-pay code or Lightning Address `text` says to ask what
/// it takes, and whom it names: none if it is neither. Read as a payer
/// pastes or scans it: a bech32 `lnurl1…`, as is or after `lightning:`,
/// an `lnurlp://` URL (LUD-17), or `name@domain`. On regtest, a service
/// of `network` is asked over HTTP, at any host.
pub fn pay_target(text: &str, network: ChainProfile) -> Option<(String, String)> {
    let local = network == ChainProfile::Core30DefaultRegtest;
    let scheme = |host: &str| {
        if onion(host) || local {
            "http"
        } else {
            "https"
        }
    };
    let text = text.trim();
    let text = strip_prefix_ci(text, "lightning:").unwrap_or(text);
    if strip_prefix_ci(text, "lnurl1").is_some() {
        let (hrp, data) = bitcoin::bech32::decode(text).ok()?;
        if !hrp.as_str().eq_ignore_ascii_case("lnurl") {
            return None;
        }
        let url = String::from_utf8(data).ok()?;
        let host = asked(&url)?.host_str()?.to_owned();
        return Some((url, host));
    }
    if let Some(rest) = strip_prefix_ci(text, "lnurlp://") {
        let parsed = asked(&format!("https://{rest}"))?;
        let host = parsed.host_str()?;
        let payee = match parsed.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        return Some((format!("{}://{rest}", scheme(host)), payee));
    }
    let (name, domain) = text.split_once('@')?;
    let name = name.to_ascii_lowercase();
    let domain = domain.to_ascii_lowercase();
    let named = !name.is_empty()
        && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b));
    let host = domain.split(':').next().unwrap_or(&domain);
    let reachable = (host.contains('.') || local)
        && !host.is_empty()
        && !host.starts_with('.')
        && !host.ends_with('.')
        && (domain.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-.:".contains(&b));
    if !named || !reachable {
        return None;
    }
    let url = format!("{}://{domain}/.well-known/lnurlp/{name}", scheme(host));
    Some((url, format!("{name}@{domain}")))
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// `url` as the request reads it, if it names a host and no credentials:
/// the host a payer is shown is the one asked, never one found in the text.
/// A text whose authority is empty, left for the parser to skip to the
/// next word, names none.
fn asked(url: &str) -> Option<url::Url> {
    if url.split_once("://")?.1.starts_with(['/', '\\']) {
        return None;
    }
    let parsed = url::Url::parse(url).ok()?;
    let plain = parsed.username().is_empty() && parsed.password().is_none();
    (plain && !parsed.host_str()?.is_empty()).then_some(parsed)
}

fn onion(host: &str) -> bool {
    host.to_ascii_lowercase().ends_with(".onion")
}

/// `url`, if the wallet asks it: over HTTPS, or HTTP to an onion service
/// or on regtest; never naming credentials, nor (off regtest) an IP
/// address of this machine or a private network, which the payer did not
/// name. Names are left to the transport, which refuses those resolving to
/// such addresses.
fn reachable(url: &str, network: ChainProfile) -> Result<(), Error> {
    let parsed = url::Url::parse(url).map_err(|_| Error::Invalid(format!("not a URL: {url}")))?;
    let host = parsed.host_str().unwrap_or_default();
    if !parsed.username().is_empty() || parsed.password().is_some() || host.is_empty() {
        return Err(Error::Invalid(format!("not an LNURL: {url}")));
    }
    let literal = match parsed.host() {
        Some(url::Host::Ipv4(ip)) => Some(std::net::IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => Some(std::net::IpAddr::V6(ip)),
        _ => None,
    };
    if network != ChainProfile::Core30DefaultRegtest
        && literal.is_some_and(|ip| !licash_api::host::public_ip(ip))
    {
        return Err(Error::Invalid(format!(
            "an LNURL must name a public host, not the address {host}"
        )));
    }
    let plain = parsed.scheme() == "http";
    if parsed.scheme() == "https"
        || (plain && (onion(host) || network == ChainProfile::Core30DefaultRegtest))
    {
        return Ok(());
    }
    Err(Error::Invalid(format!(
        "an LNURL must be asked over HTTPS, or HTTP to an onion service: not {url}"
    )))
}

/// Whether the service asked at `asked` may have the wallet ask its
/// `callback` for an invoice: at its own host, or (as a service may answer
/// elsewhere) a public one ([`licash_api::host::public_host`]); never this
/// machine or its network, which the payer did not name. Any on regtest.
fn callback_allowed(callback: &str, asked: &str, network: ChainProfile) -> bool {
    let host = |url: &str| {
        let parsed = url::Url::parse(url).ok()?;
        Some(
            parsed
                .host_str()?
                .trim_end_matches('.')
                .to_ascii_lowercase(),
        )
    };
    let Some(callback) = host(callback) else {
        return false;
    };
    network == ChainProfile::Core30DefaultRegtest
        || host(asked).as_ref() == Some(&callback)
        || licash_api::host::public_host(&callback)
}

/// An LNURL answer: what was asked, or why not.
#[derive(Deserialize)]
#[serde(untagged)]
enum Answer<A> {
    Refused { status: String, reason: String },
    Answered(A),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PayRequestJson {
    tag: String,
    callback: String,
    min_sendable: u64,
    max_sendable: u64,
    metadata: String,
}

#[derive(Deserialize)]
struct InvoiceJson {
    pr: String,
}

/// LNURL-pay.
impl<T: Transport> Wallet<T> {
    /// What the payee of the LNURL-pay code or Lightning Address `text`
    /// takes, its service asked: refused if `text` is neither, or its
    /// service isn't one paid with.
    pub async fn lnurl_pay_request(&self, text: &str) -> Result<PayRequest, Error> {
        crate::progress::stage("Checking the payment address");
        let (url, payee) = pay_target(text, self.network())
            .ok_or_else(|| Error::Invalid("neither an LNURL nor a Lightning Address".into()))?;
        let asked: PayRequestJson = self.lnurl_get(&url).await?;
        if asked.tag != "payRequest" {
            return Err(Error::Invalid(format!(
                "an LNURL of another kind than a payment: {}",
                asked.tag
            )));
        }
        if asked.min_sendable > asked.max_sendable || asked.max_sendable < 1000 {
            return Err(Error::Invalid(format!(
                "{payee} takes no amount: {} to {} msat",
                asked.min_sendable, asked.max_sendable
            )));
        }
        reachable(&asked.callback, self.network())?;
        if !callback_allowed(&asked.callback, &url, self.network()) {
            return Err(Error::Invalid(format!(
                "{payee} would be paid at {}, neither its own host nor a public one",
                asked.callback
            )));
        }
        Ok(PayRequest {
            description: described(&asked.metadata),
            callback: asked.callback,
            min_msat: asked.min_sendable,
            max_msat: asked.max_sendable,
            metadata: asked.metadata,
            payee,
        })
    }

    /// An invoice of `amount` from the service of `pay`, checked: of the
    /// wallet's network, unexpired, asking exactly `amount`, and committing
    /// to the metadata it showed. The invoice, as text.
    pub async fn lnurl_invoice(&self, pay: &PayRequest, amount: Msat) -> Result<String, Error> {
        crate::progress::stage("Requesting a Lightning invoice");
        let msat = amount.msat();
        if !(pay.min_msat..=pay.max_msat).contains(&msat) {
            return Err(Error::Invalid(format!(
                "{} takes {} to {}",
                pay.payee,
                Msat::from_msat(pay.min_msat),
                Msat::from_msat(pay.max_msat)
            )));
        }
        let joint = if pay.callback.contains('?') { '&' } else { '?' };
        let url = format!("{}{joint}amount={msat}", pay.callback);
        let answered: InvoiceJson = self.lnurl_get(&url).await?;
        let invoice = crate::lightning::decode(&answered.pr)?;
        let asked = self.payable(&invoice)?;
        if asked != msat {
            return Err(Error::Invalid(format!(
                "{} answered an invoice of {asked} msat, not the {msat} asked",
                pay.payee
            )));
        }
        let hash = sha256::Hash::hash(pay.metadata.as_bytes());
        let committed = match invoice.description() {
            Bolt11InvoiceDescriptionRef::Hash(h) => h.0 == hash,
            Bolt11InvoiceDescriptionRef::Direct(_) => false,
        };
        if !committed {
            return Err(Error::Invalid(format!(
                "{} answered an invoice not for what it showed",
                pay.payee
            )));
        }
        Ok(invoice.to_string())
    }

    /// The LNURL answer at `url`: refused if the service refuses.
    async fn lnurl_get<A: serde::de::DeserializeOwned>(&self, url: &str) -> Result<A, Error> {
        reachable(url, self.network())?;
        let host = (asked(url).and_then(|u| u.host_str().map(str::to_owned)))
            .unwrap_or_else(|| url.to_owned());
        let response = (self.transport.request(url, None).await)
            .map_err(|reason| crate::unavailable(&host, reason))?;
        let answer = serde_json::from_slice::<Answer<A>>(&response.body);
        match answer {
            Ok(Answer::Refused { status, reason }) if status.eq_ignore_ascii_case("ERROR") => {
                Err(Error::Invalid(format!("{host} refused: {reason}")))
            }
            Ok(Answer::Answered(a)) if (200..300).contains(&response.status) => Ok(a),
            _ => Err(Error::Invalid(format!(
                "{host} answered no LNURL payment (HTTP {})",
                response.status
            ))),
        }
    }
}

/// What LNURL metadata says is paid for, in words: its `text/plain`.
fn described(metadata: &str) -> Option<String> {
    let entries: Vec<(String, serde_json::Value)> = serde_json::from_str(metadata).ok()?;
    entries
        .into_iter()
        .find(|(kind, _)| kind == "text/plain")
        .and_then(|(_, v)| v.as_str().map(str::to_owned))
        .filter(|s| !s.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lnurl(url: &str) -> String {
        let hrp = bitcoin::bech32::Hrp::parse("lnurl").unwrap();
        bitcoin::bech32::encode_upper::<bitcoin::bech32::Bech32>(hrp, url.as_bytes()).unwrap()
    }

    #[test]
    fn an_lnurl_or_a_lightning_address_says_where_to_ask() {
        let url = "https://pay.example/lnurlp/alice";
        let code = lnurl(url);
        let main = ChainProfile::Core30Mainnet;
        let at = |t: &str| pay_target(t, main);
        let expected = Some((url.to_owned(), "pay.example".to_owned()));
        assert_eq!(at(&code), expected);
        assert_eq!(at(&code.to_lowercase()), expected);
        assert_eq!(at(&format!("lightning:{code}")), expected);
        assert_eq!(at(&format!("LIGHTNING:{code}")), expected);
        assert_eq!(at(&format!("  {code}\n")), expected);
        assert_eq!(
            at("Alice@Pay.Example"),
            Some((
                "https://pay.example/.well-known/lnurlp/alice".into(),
                "alice@pay.example".into()
            ))
        );
        assert_eq!(
            at("lightning:bob.smith+tips@pay.example:8443"),
            Some((
                "https://pay.example:8443/.well-known/lnurlp/bob.smith+tips".into(),
                "bob.smith+tips@pay.example:8443".into()
            ))
        );
        // An onion service, over HTTP: Tor authenticates it.
        assert_eq!(
            at("alice@abc.onion").map(|(u, _)| u),
            Some("http://abc.onion/.well-known/lnurlp/alice".into())
        );
        assert_eq!(
            at("lnurlp://pay.example/lnurlp/alice?x=1").map(|(u, _)| u),
            Some("https://pay.example/lnurlp/alice?x=1".into())
        );
        // Neither.
        for text in [
            "",
            "alice",
            "@pay.example",
            "alice@",
            "alice@localhost",
            "alice@pay.example/x",
            "al ice@pay.example",
            "lnurl1notbech32",
            "lnbc1qqqq",
            "https://pay.example",
            "lnürl1",
            "é@pay.example",
        ] {
            assert_eq!(pay_target(text, main), None, "{text}");
        }
        // On regtest, over HTTP, at any host.
        assert_eq!(
            pay_target("alice@swaps:8080", ChainProfile::Core30DefaultRegtest).map(|(u, _)| u),
            Some("http://swaps:8080/.well-known/lnurlp/alice".into())
        );
    }

    #[test]
    fn the_payee_is_the_host_asked_never_one_found_in_the_text() {
        let main = ChainProfile::Core30Mainnet;
        let named = |t: &str| pay_target(t, main).map(|(_, payee)| payee);
        assert_eq!(
            named("lnurlp://evil.example\\@trusted.example/x"),
            Some("evil.example".into())
        );
        assert_eq!(
            named("lnurlp://Pay.Example:8443/x"),
            Some("pay.example:8443".into())
        );
        assert_eq!(
            named(&lnurl("https://evil.example\\@trusted.example/x")),
            Some("evil.example".into())
        );
        assert_eq!(
            named(&lnurl(
                "https://pay.example\\@trusted.example@evil.example/x"
            )),
            Some("pay.example".into())
        );
        assert_eq!(
            named(&lnurl("https://Pay.Example:8443/x")),
            Some("pay.example".into())
        );
        for text in [
            "lnurlp://".to_owned(),
            "lnurlp:////pay.example/c=1".to_owned(),
            lnurl("https:////pay.example/c=1"),
            "lnurlp:///x".to_owned(),
            "lnurlp://trusted.example@evil.example/x".to_owned(),
            "lnurlp://user:pw@pay.example/x".to_owned(),
            "lnurlp://:pw@pay.example/x".to_owned(),
            lnurl("https:///x"),
            lnurl("https://trusted.example@evil.example/x"),
            lnurl("https://user:pw@pay.example/x"),
            lnurl("https://:pw@pay.example/x"),
        ] {
            assert_eq!(pay_target(&text, main), None, "{text}");
        }
    }

    #[test]
    fn an_lnurl_is_asked_over_https_or_to_an_onion_service() {
        let main = ChainProfile::Core30Mainnet;
        assert!(reachable("https://pay.example/x", main).is_ok());
        assert!(reachable("http://abc.onion/x", main).is_ok());
        assert!(reachable("http://pay.example/x", main).is_err());
        assert!(reachable("ftp://pay.example/x", main).is_err());
        assert!(reachable("http://bridge:8080/x", ChainProfile::Core30DefaultRegtest).is_ok());
        assert!(reachable("https://me:pw@pay.example/x", main).is_err());
    }

    /// A service named by a private IP literal is not asked off regtest,
    /// whether by Lightning Address or LNURL; a public host and an onion
    /// one are.
    #[test]
    fn an_lnurl_names_no_private_ip_address_off_regtest() {
        let main = ChainProfile::Core30Mainnet;
        let regtest = ChainProfile::Core30DefaultRegtest;
        let asked = |text: &str, network| {
            let (url, _) = pay_target(text, network).expect(text);
            reachable(&url, network)
        };
        for text in [
            "alice@10.0.0.1".to_owned(),
            "alice@127.0.0.1".to_owned(),
            "alice@10.0.0.1:8080".to_owned(),
            lnurl("https://192.168.1.1/x"),
            lnurl("https://[::1]/x"),
            lnurl("https://[fd00::1]/x"),
        ] {
            let refused = asked(&text, main).expect_err(&text);
            assert!(refused.to_string().contains("public host"), "{refused}");
            assert!(asked(&text, regtest).is_ok(), "{text}");
        }
        for text in [
            "alice@pay.example".to_owned(),
            "alice@1.1.1.1".to_owned(),
            "alice@abcdefghij234567.onion".to_owned(),
            lnurl("https://[2606:4700::1111]/x"),
        ] {
            assert!(asked(&text, main).is_ok(), "{text}");
        }
        assert!(reachable("https://[::1]/.well-known/lnurlp/alice", main).is_err());
        assert!(reachable("https://[::1]/.well-known/lnurlp/alice", regtest).is_ok());
    }

    /// A service's callback is asked at its own host or a public one,
    /// never at this machine or its network, which the payer did not name.
    #[test]
    fn a_callback_leads_to_the_services_host_or_a_public_one() {
        let main = ChainProfile::Core30Mainnet;
        let asked = "https://pay.example/.well-known/lnurlp/alice";
        for callback in [
            "https://pay.example/cb",
            "https://PAY.example./cb?x=1",
            "https://other.example/cb",
            "https://1.1.1.1/cb",
        ] {
            assert!(callback_allowed(callback, asked, main), "{callback}");
        }
        for callback in [
            "https://127.0.0.1/cb",
            "https://localhost/cb",
            "https://[::1]/cb",
            "https://10.0.0.1/cb",
            "https://192.168.1.1/cb",
            "https://router/cb",
            "https://nas.local/cb",
            "not a url",
        ] {
            assert!(!callback_allowed(callback, asked, main), "{callback}");
        }
        // A service on the payer's own network, as the payer named it.
        let lan = "https://lnbits.lan/lnurlp/1";
        assert!(callback_allowed("https://lnbits.lan/cb", lan, main));
        assert!(!callback_allowed("https://10.0.0.1/cb", lan, main));
        let regtest = ChainProfile::Core30DefaultRegtest;
        assert!(callback_allowed("http://swaps:8080/cb", asked, regtest));
    }

    #[test]
    fn what_is_paid_for_is_the_metadatas_plain_text() {
        let metadata =
            r#"[["text/plain","Tips for Alice"],["text/identifier","alice@pay.example"]]"#;
        assert_eq!(described(metadata), Some("Tips for Alice".into()));
        assert_eq!(described(r#"[["text/identifier","a@b.c"]]"#), None);
        assert_eq!(described("not json"), None);
    }
}
