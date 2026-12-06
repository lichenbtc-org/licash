//! The two calls that find, from the seed alone, what a vault's reserve
//! returns through when its hub is gone: `hub_keys` (what to keep with the
//! words, of each hub the wallet uses) and `recover_closes` (the payments of
//! contracts' defaults to the deposits those keys name, found on Bitcoin
//! and refunded where their wait passed). The desktop host's names, records
//! and fee rate (`apps/mobile/core/src/wallet/refunds.rs`).

use bitcoin::{secp256k1::XOnlyPublicKey, FeeRate};
use licash_contracts::holder::Chain;
use licash_wallet::{Blocks, Transport, Wallet};
use serde::Serialize;

use crate::views::Failure;

/// The fee rate of a refund, in sat/vB: no estimates known.
const REFUND_RATE: u64 = 2;

/// What a hub published that a wallet restored from its seed needs to find
/// its contracts' close deposits, to be kept with the seed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HubKeys {
    pub url: String,
    /// Its address bytes, in hex.
    pub address: String,
    /// Its deposit root, in hex: none for a hub that opens no contracts.
    pub close_root: Option<String>,
}

/// A payment found on Bitcoin to a deposit that returns a contract's
/// reserve, as [`recover_closes`] left it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecoveredClose {
    /// The coin that opened the contract, `txid:vout`.
    pub coin: String,
    /// Which of that coin's deposits at the hub it is.
    pub attempt: u8,
    pub outpoint: String,
    pub value: u64,
    pub height: u32,
    /// The block after which it can be taken back.
    pub refundable_after: u32,
    /// The transaction that spent it, if one did: the hub's claim or a refund.
    pub spent_by: Option<String>,
    /// The refund this call handed the network, if it did.
    pub refund: Option<String>,
}

/// The hubs the wallet records, with what [`recover_closes`] needs of each.
pub fn hub_keys<T: Transport>(wallet: &Wallet<T>) -> Result<Vec<HubKeys>, Failure> {
    Ok(wallet
        .hubs()?
        .iter()
        .map(|(url, info)| HubKeys {
            url: url.clone(),
            address: hex::encode(info.address.to_bytes()),
            close_root: info
                .deposits
                .as_ref()
                .and_then(|d| d.close_root)
                .map(|root| hex::encode(root.0)),
        })
        .collect())
}

/// Find on Bitcoin, through `chain` from block `from`, the payments of
/// contracts' defaults to the close deposits this wallet's seed asked at the
/// hub of `hub_address` and `close_root` (hex, [`hub_keys`]) for the
/// contracts its coins opened, and hand the network a refund of each whose
/// wait passed, to the wallet's fallback address: no hub needed, only the
/// seed, the wallet's coins found again, and those two.
pub async fn recover_closes<T: Transport, C: Chain>(
    wallet: &Wallet<T>,
    chain: &C,
    hub_address: &str,
    close_root: &str,
    from: u32,
) -> Result<Vec<RecoveredClose>, Failure> {
    let address = hex::decode(hub_address.trim())
        .map_err(|_| Failure::invalid("the hub's address is not hex"))?;
    let mut root = [0; 32];
    hex::decode_to_slice(close_root.trim(), &mut root)
        .map_err(|_| Failure::invalid("the deposit root is not 32 bytes of hex"))?;
    let root = XOnlyPublicKey::from_slice(&root)
        .map_err(|_| Failure::invalid("the deposit root is not a key"))?;
    let tip = Blocks::height(chain).await.map_err(Failure::unavailable)?;
    let found = wallet
        .find_close_payments(&address, &root, &[], chain, from)
        .await?;
    let to = wallet.fallback_address()?.script_pubkey();
    let rate = FeeRate::from_sat_per_vb(REFUND_RATE).expect("a rate");
    let mut out = Vec::new();
    for payment in &found {
        let mut refund = None;
        if payment.spent_by.is_none() && tip >= payment.refund_height() {
            let tx = wallet.refund_close_payment(&address, &root, payment, to.clone(), rate)?;
            // Not handed over, the refund is not said made: asking again makes it again.
            if chain.broadcast(&tx).await.is_ok() {
                refund = Some(tx.compute_txid().to_string());
            }
        }
        out.push(RecoveredClose {
            coin: payment.close.coin.to_string(),
            attempt: payment.close.attempt,
            outpoint: payment.outpoint.to_string(),
            value: payment.value,
            height: payment.height,
            refundable_after: payment.refund_height(),
            spent_by: payment.spent_by.map(|t| t.to_string()),
            refund,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use licash::spend::ChainProfile;
    use licash_wallet::Wallet;

    use super::*;
    use crate::esplora::tests::{Chain, Fake};
    use crate::vault::VaultChain;

    fn wallet(dir: &tempfile::TempDir, fake: &Fake) -> Wallet<Fake> {
        Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            fake.clone(),
        )
        .unwrap()
    }

    /// A wallet that records no hub has no keys to keep.
    #[test]
    fn a_wallet_without_hubs_has_no_keys() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&dir, &Fake::new(Chain::new(3)));
        assert!(hub_keys(&wallet).unwrap().is_empty());
    }

    /// What is no hub's address or root is refused before the chain is read,
    /// as the desktop's is; and a wallet that has found no coins finds no
    /// payments, nor refunds any.
    #[tokio::test]
    async fn the_keys_are_checked_and_a_wallet_with_no_coins_finds_none() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::new(Chain::new(3));
        let wallet = wallet(&dir, &fake);
        let chain = VaultChain::new(
            "https://esplora.test/api".into(),
            ChainProfile::Core30DefaultRegtest,
            fake,
        );
        let root = "02".repeat(32);
        let says = |error: Failure| (matches!(error, Failure::Invalid { .. }), error.to_string());
        let (invalid, why) = says(
            recover_closes(&wallet, &chain, "zz", &root, 0)
                .await
                .unwrap_err(),
        );
        assert!(invalid && why.contains("not hex"), "{why}");
        let (invalid, why) = says(
            recover_closes(&wallet, &chain, "00", "abcd", 0)
                .await
                .unwrap_err(),
        );
        assert!(invalid && why.contains("32 bytes"), "{why}");
        let (invalid, why) = says(
            recover_closes(&wallet, &chain, "00", &"00".repeat(32), 0)
                .await
                .unwrap_err(),
        );
        assert!(invalid && why.contains("not a key"), "{why}");
        let none = recover_closes(
            &wallet,
            &chain,
            "00",
            "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
            0,
        )
        .await;
        assert_eq!(
            none.map(|found| found.len()).map_err(|e| e.to_string()),
            Ok(0)
        );
    }
}
