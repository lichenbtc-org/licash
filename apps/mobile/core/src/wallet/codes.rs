//! The wallet's extra codes ([`licash_wallet::codes`]): codes of keys of
//! their own, naming no mailbox, that no one can tell are the wallet's or
//! each other's. What one is paid is collected with the wallet's own
//! payments and paid on to it, its hub's fee taken: the history shows each
//! payment taken at a code, its fee that of paying it on, rather than the
//! payment on.

use std::collections::HashSet;

use licash_wallet::CodeActivity;

use super::Wallet;
use crate::{history::code_lines, Activity, Code, ExtraCode, LicashError};

#[uniffi::export]
impl Wallet {
    /// The wallet's extra codes, by number.
    pub fn codes(&self) -> Result<Vec<ExtraCode>, LicashError> {
        let hubs = self.code_hubs()?;
        let activity = self.wallet.code_activity()?;
        activity.iter().map(|at| self.extra(at, &hubs)).collect()
    }

    /// A new extra code, called `label`: the next number's, at the
    /// wallet's hubs.
    pub fn add_code(&self, label: String) -> Result<ExtraCode, LicashError> {
        let _timed = crate::log::timed("add_code");
        let made = self.operation(self.wallet.add_code(&label))?;
        let codes = self.codes()?;
        let code = codes.into_iter().find(|c| c.index == made.index);
        code.ok_or_else(|| LicashError::failed("an extra address made, then gone"))
    }

    /// Extra code `index`, asking `amount_msat` if given, at the wallet's
    /// hubs.
    pub fn extra_code(&self, index: u32, amount_msat: Option<u64>) -> Result<Code, LicashError> {
        let mut code = self.wallet.extra_code(index, &self.code_hubs()?)?;
        code.amount = amount_msat.filter(|a| *a > 0).map(crate::msat);
        Ok(Code {
            text: code.to_string(),
            qr: code.qr(),
            address: None,
            silent: None,
        })
    }
}

impl Wallet {
    fn extra(&self, at: &CodeActivity, hubs: &[String]) -> Result<ExtraCode, LicashError> {
        let code = match hubs.is_empty() {
            true => None,
            false => Some(self.extra_code(at.code.index, None)?),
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

    /// The lines of the history of the payments taken at the wallet's
    /// extra codes, and the ids of the payments they paid on to the wallet,
    /// not shown themselves.
    pub(crate) fn code_lines(&self) -> Result<(Vec<Activity>, HashSet<String>), LicashError> {
        Ok(code_lines(&self.wallet.code_activity()?))
    }
}
