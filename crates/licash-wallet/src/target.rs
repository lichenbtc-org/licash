//! What a text a payer scanned or pasted asks to pay: one reading shared by
//! the app and the command line, so that both pay the same text alike.

use crate::{BearerDrop, BearerNote, Error, HubId, Msat, Payable, PaymentCode, Transport, Wallet};

/// What a text scanned or pasted is ([`Wallet::target`]).
#[derive(Clone, Debug)]
pub enum Target {
    /// A payment code, paid in notes: at a hub it names that the wallet
    /// trusts if `notes`, else wherever a payment to it can be made.
    Code { code: PaymentCode, notes: bool },
    /// A payment code naming no hub the wallet trusts that says where to
    /// reach its hubs: to pay in notes at one, visited, proving it is the
    /// one named.
    Visit { code: PaymentCode },
    /// An address on Bitcoin, a silent payment address, or a `bitcoin:`
    /// code naming either (the silent payment address first, as
    /// `address`): paid out to from notes, `amount` sat if it says.
    Bitcoin {
        address: String,
        amount: Option<u64>,
    },
    /// A payment handed over, to receive.
    Payment,
    /// A Lightning invoice this wallet can pay.
    Invoice(Payable),
    /// An LNURL-pay code or a Lightning Address, naming `payee`: paid by
    /// the invoice its service makes for an amount chosen.
    Lnurl { payee: String },
    /// A bearer note: money as text, to sweep into this wallet.
    Bearer(BearerNote),
    /// A bearer note left on Nostr relays: to fetch, then take.
    Drop(BearerDrop),
}

impl<T: Transport> Wallet<T> {
    /// What `text`, scanned or pasted, is: a bearer note if it is one, else
    /// a bearer drop code (each of this wallet's network, else refused),
    /// else a code to pay in notes
    /// if it can be, else a Lightning invoice if it is or names one, else
    /// an address on Bitcoin to pay out to if it is or names one, else a
    /// payment, else an LNURL-pay code or a Lightning Address.
    pub fn target(&self, text: &str) -> Result<Target, Error> {
        let text = text.trim();
        if let Ok(note) = text.parse::<BearerNote>() {
            note.check(self.network())?;
            return Ok(Target::Bearer(note));
        }
        if let Ok(drop) = text.parse::<BearerDrop>() {
            drop.check(self.network())?;
            return Ok(Target::Drop(drop));
        }
        let code = text.parse::<PaymentCode>();
        if let Ok(code) = &code {
            code.check(self.network())?;
            let hubs = self.hubs()?;
            let mut trusted = hubs.iter().map(|(_, i)| HubId::of(&i.address));
            let notes = code
                .licash
                .as_ref()
                .is_some_and(|licash| trusted.any(|id| licash.hubs.contains(&id)));
            if notes {
                let code = code.clone();
                return Ok(Target::Code { code, notes });
            }
        }
        match self.read_invoice(text) {
            Ok(invoice) => return Ok(Target::Invoice(invoice)),
            // An invoice this wallet cannot pay: say why.
            Err(e) if code.is_err() && Payable::read(text).is_ok() => return Err(e),
            Err(_) => {}
        }
        if let Ok(code) = code {
            // Its hubs not trusted, reached where it says, proving who
            // they are.
            if code
                .licash
                .as_ref()
                .is_some_and(|l| !l.locations.is_empty())
            {
                return Ok(Target::Visit { code });
            }
            // Its silent payment address first: paid out to as any, of
            // an output no one else learns is its.
            let silent = code.silent.as_ref().map(|s| s.to_string());
            let address = code
                .address
                .as_ref()
                .map(|a| a.assume_checked_ref().to_string());
            if let Some(address) = silent.or(address) {
                // On Bitcoin, in whole sat: a fraction asked is paid whole.
                return Ok(Target::Bitcoin {
                    address,
                    amount: code.amount.map(Msat::sat_ceil),
                });
            }
            return Ok(Target::Code { code, notes: false });
        }
        if serde_json::from_str::<licash_api::Payment>(text).is_ok() {
            return Ok(Target::Payment);
        }
        if let Some((_, payee)) = crate::lnurl_pay_target(text, self.network()) {
            return Ok(Target::Lnurl { payee });
        }
        Err(Error::Invalid(
            "neither a Licash address, a Lightning invoice, a Lightning Address nor a payment"
                .into(),
        ))
    }
}
