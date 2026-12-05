//! The wallet's extra codes, its identities, as the Android core tells them
//! (`apps/mobile/core/src/wallet/codes.rs`) over what `licash_wallet` keeps:
//! the list of codes in the wallet's file, each code's own wallet file
//! beside it (`<wallet>.codes/<number>.sqlite`), which collects what is paid
//! to it and pays it on to the wallet in the rounds (`collect_inbox`).
//!
//! The code lines of the history are the Android core's rule, kept here as
//! its module is native only.

use std::collections::HashSet;

use licash_mobile::ExtraCode;
use licash_wallet::{CodeActivity, Msat, Transport, Wallet};

use crate::views::*;

/// The directory, in the browser's file system, of the files of the codes'
/// wallets: the wallet's own path, then `.codes/`.
pub fn files_of(wallet_path: &str) -> String {
    format!("{wallet_path}.codes/")
}

/// The URLs of the hubs the wallet trusts: the codes name them.
fn hubs<T: Transport>(wallet: &Wallet<T>) -> Result<Vec<String>, Failure> {
    Ok(wallet.hubs()?.into_iter().map(|(url, _)| url).collect())
}

/// The code `index` to show, asking `amount_msat` if given.
pub fn extra_code<T: Transport>(
    wallet: &Wallet<T>,
    index: u32,
    amount_msat: Option<u64>,
) -> Result<Code, Failure> {
    let mut code = wallet.extra_code(index, &hubs(wallet)?)?;
    code.amount = amount_msat.filter(|a| *a > 0).map(Msat::from_msat);
    Ok(Code::from(code))
}

fn extra<T: Transport>(
    wallet: &Wallet<T>,
    at: &CodeActivity,
    trusted: &[String],
) -> Result<ExtraCode, Failure> {
    let code = if trusted.is_empty() {
        None
    } else {
        let code = extra_code(wallet, at.code.index, None)?;
        Some(licash_mobile::Code {
            text: code.text,
            qr: code.qr,
            address: None,
            silent: None,
        })
    };
    Ok(ExtraCode {
        index: at.code.index,
        label: at.code.label.clone(),
        created_at: at.code.created_at,
        code,
        received_msat: at.received.iter().map(|r| r.amount.msat()).sum(),
        payments: u32::try_from(at.received.len()).unwrap_or(u32::MAX),
        fees_msat: at.swept.iter().map(|s| s.fee.msat()).sum(),
    })
}

/// The wallet's extra codes, by number.
pub fn codes<T: Transport>(wallet: &Wallet<T>) -> Result<Vec<ExtraCode>, Failure> {
    let trusted = hubs(wallet)?;
    let activity = wallet.code_activity()?;
    activity
        .iter()
        .map(|at| extra(wallet, at, &trusted))
        .collect()
}

/// A new extra code called `label`: the next number's, at the wallet's hubs.
pub async fn add_code<T: Transport>(wallet: &Wallet<T>, label: &str) -> Result<ExtraCode, Failure> {
    let made = wallet.add_code(label).await?;
    codes(wallet)?
        .into_iter()
        .find(|c| c.index == made.index)
        .ok_or_else(|| Failure::failed("an extra address made, then gone"))
}

/// The lines of the history of the payments taken at the wallet's extra
/// codes, and the ids of the payments they paid on to the wallet, not shown
/// themselves.
pub fn code_lines<T: Transport>(
    wallet: &Wallet<T>,
) -> Result<(Vec<Activity>, HashSet<String>), Failure> {
    lines_of(&wallet.code_activity()?)
}

fn lines_of(activity: &[CodeActivity]) -> Result<(Vec<Activity>, HashSet<String>), Failure> {
    let swept = activity.iter().flat_map(|at| at.swept.iter());
    let swept = swept.map(|s| s.id.clone()).collect();
    Ok((activity.iter().flat_map(lines).collect(), swept))
}

/// The lines of the payments taken at the code of `at`: each paid on to the
/// wallet with those taken before it and not yet paid on, the fee of paying
/// them on said with the last of them; pending until the payment on is done.
fn lines(at: &CodeActivity) -> Vec<Activity> {
    let mut received: Vec<_> = at.received.iter().collect();
    received.sort_by_key(|r| r.received_at);
    let mut swept: Vec<_> = at.swept.iter().collect();
    swept.sort_by_key(|s| s.created_at);
    let mut lines = Vec::new();
    let mut taken = received.into_iter().peekable();
    for sweep in swept {
        let mut group = Vec::new();
        while let Some(r) = taken.next_if(|r| r.received_at <= sweep.created_at) {
            group.push(r);
        }
        let done = sweep.state == licash_wallet::State::Done;
        let last = group.len().saturating_sub(1);
        for (i, r) in group.into_iter().enumerate() {
            let fee = if i == last { sweep.fee } else { Msat::ZERO };
            lines.push(line(at, r, fee, done));
        }
    }
    lines.extend(taken.map(|r| line(at, r, Msat::ZERO, false)));
    lines
}

fn line(at: &CodeActivity, received: &licash_wallet::Received, fee: Msat, done: bool) -> Activity {
    let note = at.notes.get(&received.id);
    let from = note.and_then(|n| n.from.clone()).map(|licash| {
        licash_wallet::PaymentCode {
            address: None,
            amount: None,
            silent: None,
            licash: Some(licash),
        }
        .to_string()
    });
    Activity {
        id: received.id.clone(),
        kind: Kind::Received,
        state: if done { State::Done } else { State::Pending },
        amount_msat: received.amount.msat(),
        fee_msat: fee.msat(),
        detail: received.hub.clone(),
        at: Some(received.received_at),
        memo: note.and_then(|n| n.text.clone()),
        from,
        code: Some(at.code.label.clone()),
    }
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};

    fn wallet(dir: &tempfile::TempDir) -> Wallet<Fake> {
        Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap()
    }

    #[test]
    fn an_existing_wallet_has_no_extra_codes_and_no_files_for_them() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        assert!(codes(&wallet).unwrap().is_empty());
        let (lines, swept) = code_lines(&wallet).unwrap();
        assert!(lines.is_empty() && swept.is_empty());
        assert!(!dir.path().join("wallet.sqlite.codes").exists());
        assert_eq!(
            files_of("/licash/wallet.sqlite"),
            "/licash/wallet.sqlite.codes/"
        );
    }

    #[tokio::test]
    async fn an_identity_is_made_listed_and_shows_its_payments_as_lines() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir);
        let made = add_code(&wallet, "  Shop   sales ").await.unwrap();
        assert_eq!((made.index, made.label.as_str()), (1, "Shop sales"));
        // No hub is trusted: no code to show yet.
        assert!(made.code.is_none());
        assert_eq!(codes(&wallet).unwrap(), vec![made.clone()]);
        assert!(extra_code(&wallet, 9, None).is_err());
        let again = add_code(&wallet, "Blog").await.unwrap();
        assert_eq!(again.index, 2);
        assert_eq!(
            serde_json::to_value(&again).unwrap(),
            serde_json::json!({
                "index": 2, "label": "Blog", "created_at": again.created_at,
                "code": null, "received_msat": 0, "payments": 0, "fees_msat": 0,
            })
        );

        // What is taken at a code, not yet paid on: a pending line of its own.
        let mut at = wallet.code_activity().unwrap().remove(0);
        at.received = vec![licash_wallet::Received {
            id: "p1".into(),
            hub: "https://hub.test".into(),
            amount: Msat::from_msat(7_000),
            received_at: 50,
        }];
        let (shown, _) = lines_of(&[at]).unwrap();
        assert_eq!(shown.len(), 1);
        assert_eq!(
            serde_json::to_value(&shown[0]).unwrap(),
            serde_json::json!({
                "id": "p1", "kind": "received", "state": "pending",
                "amount_msat": 7_000, "fee_msat": 0, "detail": "https://hub.test",
                "at": 50, "memo": null, "from": null, "code": "Shop sales",
            })
        );
    }
}
