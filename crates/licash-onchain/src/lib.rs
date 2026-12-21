//! Licash on Bitcoin, outside the audited protocol library: silent payment
//! addresses (BIP352) that wallets receive coins at, and the hash-locked
//! coins of deposits, which turn coins into a hub's notes, and of payouts,
//! which a swap provider pays a wallet's notes out with.

pub mod cosign;
pub mod deadline;
pub mod deposit;
pub mod key_agg;
pub mod ptlc;
pub mod silent;
pub mod silent_claim;

use bitcoin::Network;
use licash::spend::ChainProfile;

/// The network whose addresses the chain of a checkpoint `profile` uses.
pub fn network(profile: ChainProfile) -> Network {
    match profile {
        ChainProfile::Core30Mainnet => Network::Bitcoin,
        ChainProfile::Core30DefaultRegtest => Network::Regtest,
        ChainProfile::Core30Signet | ChainProfile::Mutinynet => Network::Signet,
    }
}

/// What a node's refusal of a transaction says when it has it already, in
/// its mempool or its chain, as versions word it.
const ALREADY: [&str; 6] = [
    "txn-already-known",
    "txn-already-in-mempool",
    "already in the mempool",
    "already in block chain",
    "already in utxo set",
    "already known",
];

/// Whether a refusal to broadcast a transaction, as a node or an Esplora
/// relaying it answers, says the transaction is had already: by its message,
/// or by the code of one in the chain already, -27, which mempool's backend
/// relays alone (`{"code":-27}`) and nodes word differently from version to
/// version. A broadcast so refused is no failure.
pub fn already_had(refusal: &str) -> bool {
    let refusal = refusal.replace('\\', "");
    let compact: String = refusal.split_whitespace().collect();
    ALREADY.iter().any(|said| refusal.contains(said))
        || compact.contains("\"code\":-27,")
        || compact.contains("\"code\":-27}")
        || refusal.ends_with("(-27)")
}

#[cfg(test)]
mod tests {
    use super::already_had;

    #[test]
    fn a_transaction_a_node_has_already_is_told_from_one_it_refuses() {
        for had in [
            // Mutinynet's Esplora, the transaction confirmed already.
            r#"sendrawtransaction RPC error: {"code":-27,"message":"Transaction outputs already in utxo set"}"#,
            r#"sendrawtransaction RPC error: {\"code\":-27}"#,
            "sendrawtransaction RPC error: Transaction already in block chain",
            "Transaction outputs already in utxo set (-27)",
            "txn-already-known (-26)",
            "txn-already-in-mempool",
            "Transaction already in the mempool",
        ] {
            assert!(already_had(had), "{had}");
        }
        for refused in [
            r#"sendrawtransaction RPC error: {"code":-26,"message":"min relay fee not met"}"#,
            r#"sendrawtransaction RPC error: {"code":-25,"message":"bad-txns-inputs-missingorspent"}"#,
            "non-mandatory-script-verify-flag (-26)",
            r#"{"code":-270}"#,
            "",
        ] {
            assert!(!already_had(refused), "{refused}");
        }
    }
}
