//! The people the wallet pays, by name, as the Android core keeps them
//! (`licash_mobile::contacts`: its rules, and a JSON array of contacts in
//! `contacts.json`), here as the value of the key `contacts` of the
//! settings file's table: no key, none kept; a value that cannot be read
//! is refused and never written over, only erasing the wallet removes it.
//!
//! The functions are over the value kept (`kept`), as text, and tell the
//! value to keep: where it is kept is the worker's.

use std::collections::HashMap;

use licash::address::Address;
use licash_mobile::contacts::{self, Contact};
use licash_wallet::{Transport, Wallet};

use crate::views::*;

/// The key of the settings table holding the contacts.
pub const KEY: &str = "contacts";

/// The contacts in `kept`: refused if unreadable, never none instead.
pub fn load(kept: Option<&str>) -> Result<Vec<Contact>, Failure> {
    match kept {
        None => Ok(Vec::new()),
        Some(text) => serde_json::from_str(text)
            .map_err(|e| Failure::failed(format!("the contacts kept are unreadable: {e}"))),
    }
}

fn written(all: &[Contact]) -> Result<String, Failure> {
    serde_json::to_string(all).map_err(Failure::failed)
}

/// The contacts, by name.
pub fn list(kept: Option<&str>) -> Result<Vec<Contact>, Failure> {
    let mut all = load(kept)?;
    all.sort_by_key(|c| c.name.to_lowercase());
    Ok(all)
}

/// `code` kept as `name`'s on `network`, in place of the contact paying the
/// same wallet: the contact, and the value to keep.
pub fn save<T: Transport>(
    wallet: &Wallet<T>,
    kept: Option<&str>,
    name: &str,
    code: &str,
) -> Result<(Contact, String), Failure> {
    let name = contacts::named(name)?;
    let code = contacts::kept_code(code, wallet.network())?;
    let (all, contact) = contacts::keep(load(kept)?, name, &code)?;
    Ok((contact, written(&all)?))
}

/// The value to keep once the contact `name` is forgotten: none if there
/// was no such contact.
pub fn remove(kept: Option<&str>, name: &str) -> Result<Option<String>, Failure> {
    let mut all = load(kept)?;
    let before = all.len();
    all.retain(|c| c.name != name);
    (all.len() < before).then(|| written(&all)).transpose()
}

/// The contact each of `lines` of the history was paid to or by, in their
/// order: none where neither is known. An unreadable value names none.
pub fn of_lines<T: Transport>(
    wallet: &Wallet<T>,
    kept: Option<&str>,
    lines: &[Activity],
) -> Result<Vec<Option<String>>, Failure> {
    let names = contacts::names(load(kept).unwrap_or_default(), wallet.network());
    if names.is_empty() {
        return Ok(vec![None; lines.len()]);
    }
    let payees: HashMap<String, Address> = wallet
        .sends()?
        .into_iter()
        .map(|s| (s.id, s.payee))
        .collect();
    Ok(contacts::of_lines(&names, lines, &payees))
}

/// The contact the payment code `code` pays, if one does.
pub fn of_code(kept: Option<&str>, code: &str) -> Result<Option<Contact>, Failure> {
    let Ok(code) = code.trim().parse::<licash_wallet::PaymentCode>() else {
        return Ok(None);
    };
    Ok(load(kept)?
        .into_iter()
        .find(|c| contacts::pays_same(&c.code, &code)))
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;

    use super::*;
    use crate::{
        esplora::tests::{Chain, Fake},
        metadata::{self, Sealed},
    };

    fn wallet(seed: u8, dir: &tempfile::TempDir) -> Wallet<Fake> {
        Wallet::create(
            &dir.path().join(format!("wallet{seed}.sqlite")),
            &[seed; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap()
    }

    fn code_of(wallet: &Wallet<Fake>) -> String {
        licash_wallet::LicashCode {
            network: wallet.network(),
            address: wallet.address(),
            mailbox: None,
            hubs: vec![licash_wallet::HubId([1; 16])],
            locations: vec![],
        }
        .to_string()
    }

    /// The settings file of a wallet: its `contacts` key is the contacts.
    fn settings(dir: &tempfile::TempDir) -> String {
        let path = dir.path().join("web.sqlite").display().to_string();
        let blob = Sealed::seal(
            &licash_wallet::Phrase::generate().into(),
            Network::Regtest,
            "a password",
            1,
        )
        .unwrap();
        metadata::save(&path, &blob, true).unwrap();
        path
    }

    #[test]
    fn contacts_are_kept_as_a_json_array_in_the_settings_and_none_is_none_yet() {
        let dir = tempfile::tempdir().unwrap();
        let (me, bob, carol) = (wallet(1, &dir), wallet(2, &dir), wallet(3, &dir));
        let path = settings(&dir);
        // An existing wallet: no key, no contacts, nothing written by asking.
        let kept = metadata::setting(&path, KEY).unwrap();
        assert_eq!(kept, None);
        assert!(list(kept.as_deref()).unwrap().is_empty());
        assert_eq!(metadata::setting(&path, KEY).unwrap(), None);

        let (zed, value) = save(&me, None, "  Zed  ", &code_of(&bob)).unwrap();
        metadata::set_setting(&path, KEY, Some(&value)).unwrap();
        let kept = metadata::setting(&path, KEY).unwrap();
        // The shape of Android's contacts.json.
        let shape: serde_json::Value = serde_json::from_str(kept.as_deref().unwrap()).unwrap();
        assert_eq!(
            shape,
            serde_json::json!([{"name": "Zed", "code": zed.code}])
        );

        let (_, value) = save(&me, kept.as_deref(), "amy", &code_of(&carol)).unwrap();
        metadata::set_setting(&path, KEY, Some(&value)).unwrap();
        let kept = metadata::setting(&path, KEY).unwrap();
        let names: Vec<_> = list(kept.as_deref())
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, ["amy", "Zed"]);
        // Another's name is refused; the same wallet renamed replaces its contact.
        assert!(save(&me, kept.as_deref(), "AMY", &code_of(&bob)).is_err());
        let (renamed, value) = save(&me, kept.as_deref(), "Zedd", &code_of(&bob)).unwrap();
        assert_eq!(list(Some(&value)).unwrap().len(), 2);
        assert_eq!(
            of_code(Some(&value), &code_of(&bob)).unwrap(),
            Some(renamed)
        );
        assert_eq!(of_code(Some(&value), &code_of(&me)).unwrap(), None);
        assert_eq!(of_code(Some(&value), "not a code").unwrap(), None);
        // A contact is forgotten by its name; no such name changes nothing.
        assert_eq!(remove(kept.as_deref(), "nobody").unwrap(), None);
        let left = remove(kept.as_deref(), "amy").unwrap().unwrap();
        assert_eq!(list(Some(&left)).unwrap().len(), 1);
        // A code paying on Bitcoin only is no contact.
        assert!(save(&me, None, "Dan", "bcrt1qnotalicashcode").is_err());
    }

    #[test]
    fn a_value_unreadable_is_refused_and_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let (me, bob) = (wallet(1, &dir), wallet(2, &dir));
        let path = settings(&dir);
        metadata::set_setting(&path, KEY, Some("[{\"name\": ")).unwrap();
        let kept = metadata::setting(&path, KEY).unwrap();
        for refused in [
            list(kept.as_deref()).map(|_| ()),
            save(&me, kept.as_deref(), "Bob", &code_of(&bob)).map(|_| ()),
            remove(kept.as_deref(), "Bob").map(|_| ()),
            of_code(kept.as_deref(), &code_of(&bob)).map(|_| ()),
        ] {
            assert!(refused.unwrap_err().to_string().contains("unreadable"));
        }
        // A line goes without a name rather than failing.
        assert_eq!(of_lines(&me, kept.as_deref(), &[]).unwrap(), Vec::new());
        assert_eq!(
            metadata::setting(&path, KEY).unwrap().as_deref(),
            Some("[{\"name\": ")
        );
    }
}
