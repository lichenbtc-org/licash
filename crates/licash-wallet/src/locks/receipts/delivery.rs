use super::{app::Offer, *};
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use licash::crypto::{schnorr_sign, tagged_hash};
use licash_api::{
    notices::{self, Notice, Page, Posted, SEALED},
    Code, Hex,
};

fn cipher(shared: [u8; 32], id: &ProposalId, ephemeral: &Point) -> ChaCha20Poly1305 {
    let key = tagged_hash(
        "licash/receipt-notice/v1",
        &[&shared, id.as_bytes(), &ephemeral.0],
    );
    ChaCha20Poly1305::new(&key.into())
}

fn open(notice: &Notice, scan: &licash::address::ScanKey) -> Option<String> {
    let id = notice.lock().ok()?;
    let shared = scan.shared(&notice.ephemeral).ok()?;
    let clear = cipher(shared, &id, &notice.ephemeral)
        .decrypt(&Nonce::default(), notice.sealed().ok()?.as_slice())
        .ok()?;
    let size = u16::from_be_bytes([clear[0], clear[1]]) as usize;
    let text = std::str::from_utf8(clear.get(2..2 + size)?).ok()?;
    let offer = Offer::parse_legacy(text).ok()?;
    (payment_id(offer.id.as_deref()?).ok()? == id).then(|| offer.text().ok())?
}

impl<T: Transport> Wallet<T> {
    pub(super) fn seal_receipt(
        &self,
        prepared: &PreparedLock,
        url: &str,
        recipient: &Address,
        text: &str,
    ) -> Result<String, Error> {
        let id = &prepared.id;
        let mut clear = [0u8; SEALED - 16];
        if text.len() > clear.len() - 2 {
            return Err(Error::Invalid("receipt offer too large".into()));
        }
        clear[..2].copy_from_slice(&(text.len() as u16).to_be_bytes());
        clear[2..2 + text.len()].copy_from_slice(text.as_bytes());
        let ephemeral = Ephemeral::random();
        let sealed = cipher(ephemeral.shared(recipient)?, id, &ephemeral.public())
            .encrypt(&Nonce::default(), clear.as_slice())
            .map_err(|_| Error::Invalid("cannot seal receipt".into()))?;
        let mut notice = Notice {
            id: Hex(id.as_bytes().to_vec()),
            ephemeral: ephemeral.public(),
            sealed: Hex(sealed),
            signature: Signature([0; 64]),
        };
        let (hub, _) = self.hub(url)?;
        let sets = self.keysets(hub)?;
        let request: licash_api::Lock = serde_json::from_str(&prepared.request).map_err(invalid)?;
        let (signed, _) = request
            .decode(|id| sets.iter().find(|k| k.id() == id))
            .map_err(|p| unavailable(url, p))?;
        let proposal = signed.proposal();
        let keyset = sets
            .iter()
            .find(|k| k.id() == proposal.keyset_id())
            .ok_or_else(|| Error::Invalid("missing keyset".into()))?;
        if proposal.id() != *id {
            return Err(Error::Invalid("wrong notice source".into()));
        }
        let held = self
            .store
            .read(|c| crate::held(c, keyset, &proposal.inputs()[0].to_bytes()))?;
        let key = self
            .derivation(&held)?
            .ownership()
            .owner_secret(self.owner_keys(held.owner)?.spend_secret())?;
        notice.signature = schnorr_sign(&key, &notice.digest())?;
        serde_json::to_string(&notice).map_err(invalid)
    }

    pub(super) async fn mail_receipt(&self, url: &str, id: &ProposalId) -> Result<(), Error> {
        let pending: Option<String> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT pending FROM receipt_offers WHERE id=?1 AND incoming=0",
                [id.as_bytes()],
                |r| r.get(0),
            )?)
        })?;
        let Some(pending) = pending else {
            return Ok(());
        };
        self.hub(url)?;
        let notice: Notice = serde_json::from_str(&pending).map_err(invalid)?;
        match self.post::<Posted>(url, notices::PATH, &notice).await {
            Ok(_) => {}
            Err(Error::Refused { problem, .. })
                if matches!(problem.code, Code::Settled | Code::LockExpired) => {}
            Err(e) => return Err(e),
        }
        self.store.write(|tx| {
            tx.execute(
                "UPDATE receipt_offers SET pending=NULL WHERE id=?1",
                [id.as_bytes()],
            )?;
            Ok(())
        })
    }

    pub(super) async fn collect_receipts(&self, url: &str) -> Result<(), Error> {
        let mut after = self.store.read(|c| {
            Ok(
                c.query_row("SELECT seq FROM receipt_cursors WHERE url=?1", [url], |r| {
                    r.get::<_, i64>(0)
                })
                .optional()?
                .unwrap_or(0),
            )
        })?;
        for _ in 0..4 {
            let page: Page = self.get(url, &notices::feed(after as u64)).await?;
            if page.entries.is_empty() {
                break;
            }
            if page.entries.len() > notices::MAX_ENTRIES {
                return Err(unavailable(url, "oversized receipt page"));
            }
            let keys = self.notice_keys(url)?;
            let mut relearned = false;
            let mut items = Vec::new();
            for entry in &page.entries {
                if entry.seq <= after as u64 || entry.seq > i64::MAX as u64 {
                    return Err(unavailable(url, "out of order notices"));
                }
                after = entry.seq as i64;
                let Some((text, owner)) = keys
                    .iter()
                    .find_map(|k| open(&entry.notice, k.scan_key()).map(|text| (text, k)))
                else {
                    continue;
                };
                let offer = Offer::parse_legacy(&text)?;
                if !offer
                    .details()
                    .is_ok_and(|(o, _)| o.recipient == owner.address())
                {
                    continue;
                }
                let mut hub = self.offer_hub(&offer)?;
                // Perhaps under a keyset the wallet has not learned yet.
                if hub.is_none() && !relearned {
                    self.refresh_info(url).await?;
                    relearned = true;
                    hub = self.offer_hub(&offer)?;
                }
                if hub.as_deref() == Some(url) {
                    items.push((entry.notice.lock().map_err(|p| unavailable(url, p))?, text));
                }
            }
            self.store.write(|tx|{
                for (id,text) in items {
                    tx.execute("INSERT INTO receipt_offers(id,text,incoming) VALUES(?1,?2,1) ON CONFLICT DO NOTHING",params![id.as_bytes(),text])?;
                }
                tx.execute("INSERT INTO receipt_cursors(url,seq) VALUES(?1,?2) ON CONFLICT(url) DO UPDATE SET seq=max(seq,excluded.seq)",params![url,after])?;
                Ok(())
            })?;
            if page.entries.len() < notices::MAX_ENTRIES {
                break;
            }
        }
        Ok(())
    }
}
