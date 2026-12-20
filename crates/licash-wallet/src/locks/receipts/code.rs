//! The compact text of a signed receipt's offer and proof: `licash:` and a
//! bech32m of the offer's bytes, under `licashreceipt` (`licashproof` for a
//! proof) on mainnet and `tlicashreceipt` (`tlicashproof`) on the other
//! networks, with the long checksum of bearer notes
//! ([`crate::bearer::MAX_CHARS`]).
//!
//! The bytes are: a version and variant byte (`0x10`, plus `1` if the data
//! is an order rather than an invoice, plus `2` if an id follows); the data
//! (an invoice's 336 bytes or an order's 223); the payment id (32 bytes) if
//! flagged; the length (u16) and bytes of the hub's URL; the length (u8) and
//! bytes of the description; and, in a proof, the payee's signature (64
//! bytes). The text of one reads back as the same offer as the legacy JSON
//! text of it, which stays what is stored and mailed.

use super::{
    app::{bad, Offer, LEGACY_PROOF, LEGACY_RECEIPT, MAX_TEXT},
    *,
};
use crate::{bearer::Long, code::network_kind};
use bitcoin::bech32::{
    primitives::{
        decode::CheckedHrpstring,
        iter::{ByteIterExt, Fe32IterExt},
    },
    Hrp,
};

const VERSION: u8 = 0x10;
const ORDER: u8 = 1;
const ID: u8 = 2;
const MAX_URL: usize = 512;
const MAX_DESCRIPTION: usize = 160;
const MAX_BYTES: usize = 1 + INVOICE_BYTES + 32 + 2 + MAX_URL + 1 + MAX_DESCRIPTION + 64;
const MAX_CHARS: usize = (MAX_BYTES * 8).div_ceil(5) + 32;

fn prefix(proof: bool, test: bool) -> String {
    format!(
        "{}licash{}",
        if test { "t" } else { "" },
        if proof { "proof" } else { "receipt" }
    )
}

fn without_scheme(text: &str) -> &str {
    match text.get(..7) {
        Some(scheme) if scheme.eq_ignore_ascii_case("licash:") => &text[7..],
        _ => text,
    }
}

/// Whether `text` is the compact text of a proof, read or not.
pub(super) fn is_proof(text: &str) -> bool {
    let body = without_scheme(text.trim());
    [false, true].into_iter().any(|test| {
        let name = format!("{}1", prefix(true, test));
        body.get(..name.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(&name))
    })
}

/// The compact text of the legacy text of an offer or a proof, if it is
/// one and fits.
pub(super) fn compact(text: &str) -> Option<String> {
    let text = text.trim();
    if text.starts_with(LEGACY_PROOF) {
        let (offer, signature) = Offer::parse_proof(text).ok()?;
        write(&offer, Some(&signature)).ok()
    } else if text.starts_with(LEGACY_RECEIPT) {
        write(&Offer::parse_legacy(text).ok()?, None).ok()
    } else {
        None
    }
}

/// The compact text of `offer`, of a proof if `proof` is the signature.
pub(super) fn write(offer: &Offer, proof: Option<&Signature>) -> Result<String, Error> {
    offer.check()?;
    let (order, _) = offer.details()?;
    if offer.url.is_empty()
        || offer.url.len() > MAX_URL
        || offer.url.chars().any(char::is_control)
        || offer.description.len() > MAX_DESCRIPTION
    {
        return Err(bad());
    }
    let data = hex::decode(&offer.data).map_err(invalid)?;
    let id = offer.id.as_deref().map(payment_id).transpose()?;
    let mut bytes = vec![
        VERSION
            | if data.len() == ORDER_BYTES { ORDER } else { 0 }
            | if id.is_some() { ID } else { 0 },
    ];
    bytes.extend(&data);
    if let Some(id) = &id {
        bytes.extend(id.as_bytes());
    }
    bytes.extend((offer.url.len() as u16).to_be_bytes());
    bytes.extend(offer.url.as_bytes());
    bytes.push(offer.description.len() as u8);
    bytes.extend(offer.description.as_bytes());
    if let Some(signature) = proof {
        bytes.extend(signature.0);
    }
    let test = network_kind(order.profile) == bitcoin::NetworkKind::Test;
    let hrp = Hrp::parse(&prefix(proof.is_some(), test)).expect("a valid hrp");
    let body: String = bytes
        .into_iter()
        .bytes_to_fes()
        .with_checksum::<Long>(&hrp)
        .chars()
        .collect();
    Ok(format!("licash:{body}"))
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Result<&'a [u8], Error> {
    if rest.len() < n {
        return Err(bad());
    }
    let (head, tail) = rest.split_at(n);
    *rest = tail;
    Ok(head)
}

fn text_of(rest: &mut &[u8], n: usize) -> Result<String, Error> {
    Ok(std::str::from_utf8(take(rest, n)?)
        .map_err(|_| bad())?
        .to_owned())
}

/// The offer a compact text of a proof (`proof`) or an offer writes, with
/// the signature of a proof. Refused unless the text is in one case, of its
/// network's prefix, of the writer's padding and within what a legacy text
/// holds: nothing else reads as the offer.
pub(super) fn read(text: &str, proof: bool) -> Result<(Offer, Option<Signature>), Error> {
    let text = text.trim();
    if text.len() > MAX_CHARS {
        return Err(bad());
    }
    let body = without_scheme(text);
    let checked = CheckedHrpstring::new::<Long>(body).map_err(|_| bad())?;
    let name = checked.hrp().to_lowercase();
    let test = [false, true]
        .into_iter()
        .find(|test| name == prefix(proof, *test))
        .ok_or_else(bad)?;
    let bytes: Vec<u8> = checked.byte_iter().collect();
    if bytes.len() > MAX_BYTES {
        return Err(bad());
    }
    let rest = &mut bytes.as_slice();
    let flags = take(rest, 1)?[0];
    if flags & 0xf0 != VERSION || flags & !(VERSION | ORDER | ID) != 0 {
        return Err(bad());
    }
    let data = take(
        rest,
        if flags & ORDER != 0 {
            ORDER_BYTES
        } else {
            INVOICE_BYTES
        },
    )?;
    let id = match flags & ID {
        0 => None,
        _ => Some(hex::encode(take(rest, 32)?)),
    };
    let url_len = usize::from(u16::from_be_bytes(
        take(rest, 2)?.try_into().expect("2 bytes"),
    ));
    if url_len > MAX_URL {
        return Err(bad());
    }
    let url = text_of(rest, url_len)?;
    let description_len = usize::from(take(rest, 1)?[0]);
    let description = text_of(rest, description_len)?;
    let signature = match proof {
        true => Some(Signature(take(rest, 64)?.try_into().expect("64 bytes"))),
        false => None,
    };
    if !rest.is_empty() {
        return Err(bad());
    }
    let offer = Offer {
        url,
        id,
        data: hex::encode(data),
        description,
    };
    let canonical = write(&offer, signature.as_ref())?;
    let fits = offer.text()?.len() <= MAX_TEXT;
    let (order, _) = offer.details()?;
    let own = (network_kind(order.profile) == bitcoin::NetworkKind::Test) == test;
    if !fits || !own || canonical != format!("licash:{}", body.to_ascii_lowercase()) {
        return Err(bad());
    }
    Ok((offer, signature))
}
