//! One real mock opening shared by lifecycle fixtures. Its snapshots are
//! built through the public protocol, never hand-edited into funded state.
use std::collections::VecDeque;
use std::sync::Arc;
#[cfg(test)]
use std::sync::OnceLock;

use bitcoin::{
    absolute,
    hashes::Hash,
    key::TapTweak,
    secp256k1::{Keypair, Message, SecretKey, SECP256K1},
    sighash::{Prevouts, SighashCache, TapSighashType},
    transaction, Amount, OutPoint, ScriptBuf, Transaction, TxIn, TxOut, Txid, Witness,
};
#[cfg(test)]
use licash::spend::ChainProfile;
use licash_contract::{
    opening::{self, Context, Holder, Hub, Input, Out, Quote, Start, Trust},
    wire::{Envelope, Instance, Kind, Wanted},
};
#[cfg(test)]
use licash_wallet::Wallet;
use licash_wallet::{Response, Transport};

/// A hub's data directory `dir`: its database made, holding no component
/// yet, for the hub's tables to be made in: made once.
#[cfg(all(test, feature = "node"))]
pub(crate) fn hub_data(dir: &std::path::Path) -> std::path::PathBuf {
    let file = crate::hub_db(dir);
    if !file.exists() {
        drop(licash_store::create(&file, licash_store::Kind::Hub).unwrap());
    }
    dir.to_path_buf()
}

/// A file of a wallet's kind in `dir`, holding no wallet and no contracts
/// yet, for the holder's tables to be made in: made once.
#[cfg(test)]
pub(crate) fn wallet_file(dir: &std::path::Path) -> std::path::PathBuf {
    let file = dir.join("wallet.sqlite");
    if !file.exists() {
        drop(licash_store::create(&file, licash_store::Kind::Wallet).unwrap());
    }
    file
}

pub(crate) struct Offline;
impl Transport for Offline {
    async fn request(&self, _: &str, _: Option<Vec<u8>>) -> Result<Response, String> {
        Err("no network in a protocol fixture".into())
    }
}
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct Opened {
    pub seed: [u8; 32],
    pub holder: Vec<u8>,
    /// Her holder as it started, short of Funded, in compact form.
    pub started: Vec<u8>,
    pub hub: Vec<u8>,
    /// The hub as it first awaited her instances.
    #[cfg(feature = "node")]
    pub awaiting_instances: Vec<u8>,
}
/// An opening of the first graph Licash builds, whose `assert` carries π1
/// alone ([`licash::recovery::PI1_ALONE_FROM`]).
#[cfg(test)]
pub(crate) fn opened() -> &'static Opened {
    static OPENED: OnceLock<Opened> = OnceLock::new();
    OPENED.get_or_init(|| build(licash::recovery::PI1_ALONE_FROM))
}
/// As [`opened`], of a graph whose statement counts the hub's
/// disclosure only within the publication window after its response
/// ([`licash::recovery::DISCLOSE_BY_FROM`]).
#[cfg(all(test, feature = "node"))]
pub(crate) fn opened_disclose_by() -> &'static Opened {
    static OPENED: OnceLock<Opened> = OnceLock::new();
    OPENED.get_or_init(|| build(licash::recovery::DISCLOSE_BY_FROM))
}
fn sign(tx: &mut Transaction, prevouts: &[TxOut], inputs: &[usize], key: &Keypair) {
    for &i in inputs {
        let hash = SighashCache::new(&*tx)
            .taproot_key_spend_signature_hash(i, &Prevouts::All(prevouts), TapSighashType::Default)
            .unwrap();
        let key = key.tap_tweak(SECP256K1, None);
        let signature = SECP256K1.sign_schnorr_no_aux_rand(
            &Message::from_digest(hash.to_byte_array()),
            key.as_keypair(),
        );
        tx.input[i].witness = Witness::from_slice(&[signature.as_ref()]);
    }
}
/// As [`opened_disclose_by`], of the slim graph, whose holder has no
/// reserve ([`licash::recovery::SLIM_FROM`]).
#[cfg(test)]
pub(crate) fn opened_slim() -> &'static Opened {
    static OPENED: OnceLock<Opened> = OnceLock::new();
    OPENED.get_or_init(|| build(licash::recovery::SLIM_FROM))
}
/// As [`opened_slim`], of the first graph wide enough for spends of 64
/// outputs a branch ([`licash::recovery::WIDE_FROM`]).
#[cfg(test)]
pub(crate) fn opened_wide() -> &'static Opened {
    static OPENED: OnceLock<Opened> = OnceLock::new();
    OPENED.get_or_init(|| build(licash::recovery::WIDE_FROM))
}
/// As [`opened_wide`], of the first graph that reads point locks
/// ([`licash::recovery::POINT_LOCKS_FROM`]).
#[cfg(test)]
pub(crate) fn opened_points() -> &'static Opened {
    static OPENED: OnceLock<Opened> = OnceLock::new();
    OPENED.get_or_init(|| build(licash::recovery::POINT_LOCKS_FROM))
}
/// An opening on BLS12-381 ([`licash_contract::BLS12_381_GRAPH`]) under
/// the experiment's genuine trust on regtest, of her own development key.
#[cfg(test)]
pub(crate) fn opened_experimental() -> &'static Opened {
    static OPENED: OnceLock<Opened> = OnceLock::new();
    OPENED.get_or_init(|| {
        const DEV_KEY: &[u8] = include_bytes!(
            "../../../crates/licash-contract/tests/data/sp1-bls12-381-dev/sp1_bls12_381_dev_groth16_vk.bin"
        );
        let key =
            lichen_babe::sp1::Key::from_verified_setup(lichen_babe::Suite::Bls12_381, DEV_KEY)
                .unwrap();
        build_under(
            licash_contract::BLS12_381_GRAPH,
            wallet_seed(),
            crate::trust_in(ChainProfile::Core30DefaultRegtest, true).unwrap(),
            Some(Arc::new(key)),
        )
    })
}
/// An opening of graph id `id`, of a wallet of seed `[7; 32]`.
#[cfg(test)]
fn build(id: u32) -> Opened {
    build_for(id, wallet_seed())
}
/// The contract seed of the wallet of seed `[7; 32]`.
#[cfg(test)]
fn wallet_seed() -> [u8; 32] {
    let dir = tempfile::tempdir().unwrap();
    let wallet = Wallet::create(
        &dir.path().join("wallet.sqlite"),
        &[7; 32],
        ChainProfile::Core30DefaultRegtest,
        Offline,
    )
    .unwrap();
    wallet.contract_secrets().seed
}
/// An opening of graph id `id` of the contract seed `seed`.
pub(crate) fn build_for(id: u32, seed: [u8; 32]) -> Opened {
    build_under(id, seed, Trust::mock(), None)
}
/// As [`build_for`], under `trust`, of her own key `own` if any.
fn build_under(
    id: u32,
    seed: [u8; 32],
    trust: Trust,
    own: Option<Arc<lichen_babe::sp1::Key>>,
) -> Opened {
    let mut quote = Quote::from_base(&opening::testing::base(&[3; 32]));
    quote.cap = 131_071;
    quote.graph.id = id;
    quote.graph.bits = 17;
    // None from the slim graph on: her coin pays the fee and her part only.
    let reserve = match licash::recovery::reserve_free(id) {
        true => 0,
        false => 20000,
    };
    quote.graph.reserve_alice = reserve;
    quote.graph.reserve_hub = 100000;
    quote.graph.deposit_units = 12;
    quote.graph.request_height = 360;
    quote.graph.close_height = 504;
    quote.fees.opening_fee_quote = 3000;
    quote.chain.max_headers = 1000;
    let wanted = Wanted {
        request_height: quote.graph.request_height,
        close_height: quote.graph.close_height,
        response_window: quote.graph.response_window,
    };
    let key = Keypair::from_secret_key(SECP256K1, &SecretKey::from_slice(&[12; 32]).unwrap());
    let coin = TxOut {
        // Her reserve, the fee and her part of the contract: no change.
        value: Amount::from_sat(reserve + 3000 + 12),
        script_pubkey: ScriptBuf::new_p2tr(SECP256K1, key.x_only_public_key().0, None),
    };
    let ctx = Context { tip: 0, trust };
    let (mut holder, first) = Holder::start(
        Start {
            setup: own,
            seed,
            checkpoint: quote.chain.checkpoint.clone(),
            quote: quote.clone(),
            deposit: OutPoint {
                txid: Txid::from_byte_array([4; 32]),
                vout: 0,
            },
            coin: coin.clone(),
            payout: coin.script_pubkey.clone(),
            wanted,
            funded: opening::testing::funded(),
            close: opening::testing::close_at(id),
        },
        &ctx,
    )
    .unwrap();
    let started = holder.to_compact_bytes();
    let mut hub = Hub::new(
        quote,
        opening::Bounds {
            lock: 2000,
            response_window: 8,
        },
        ScriptBuf::new_p2tr(
            SECP256K1,
            Keypair::from_secret_key(SECP256K1, &SecretKey::from_slice(&[13; 32]).unwrap())
                .x_only_public_key()
                .0,
            None,
        ),
    )
    .unwrap();
    let mut awaiting_instances = None;
    // true is the holder's effect; false is the hub's.
    let mut queue: VecDeque<_> = first.into_iter().map(|o| (true, o)).collect();
    // Until she holds F whole, as the hub answers her signed consent.
    while let Some((alice, out)) = queue.pop_front() {
        if holder.wholly_funded() {
            break;
        }
        let (side, more) = match out {
            Out::Send(bytes) if alice => (false, hub.step(Input::Message(bytes), &ctx).unwrap()),
            Out::Send(bytes) => (true, holder.step(Input::Message(bytes), &ctx).unwrap()),
            Out::Serve { i } if alice => {
                let bytes = holder.instance(i).unwrap();
                let message = Envelope {
                    id: holder.id(),
                    kind: Kind::Instance,
                    body: Instance { i, bytes }.encode(),
                }
                .to_bytes_for(id);
                (false, hub.step(Input::Message(message), &ctx).unwrap())
            }
            Out::Keep { .. } if !alice => continue,
            Out::Fund {
                deposit,
                coin,
                mut outputs,
            } if !alice => {
                let hub_coin = TxOut {
                    value: Amount::from_sat(5000000),
                    script_pubkey: coin.script_pubkey.clone(),
                };
                let total: u64 = outputs.iter().map(|o| o.value.to_sat()).sum();
                outputs.push(TxOut {
                    value: Amount::from_sat(5_000_000 + coin.value.to_sat() - total - 100),
                    script_pubkey: hub.keys().party.public().payout_spk,
                });
                let funding = Transaction {
                    version: transaction::Version::TWO,
                    lock_time: absolute::LockTime::ZERO,
                    input: vec![
                        TxIn {
                            previous_output: deposit,
                            ..Default::default()
                        },
                        TxIn {
                            previous_output: OutPoint {
                                txid: Txid::from_byte_array([8; 32]),
                                vout: 0,
                            },
                            ..Default::default()
                        },
                    ],
                    output: outputs,
                };
                (
                    false,
                    hub.step(
                        Input::Funded {
                            funding,
                            prevouts: vec![coin, hub_coin],
                        },
                        &ctx,
                    )
                    .unwrap(),
                )
            }
            Out::Sign {
                mut funding,
                prevouts,
                inputs,
            } => {
                sign(&mut funding, &prevouts, &inputs, &key);
                if alice {
                    (true, holder.step(Input::Signed(funding), &ctx).unwrap())
                } else {
                    (false, hub.step(Input::Signed(funding), &ctx).unwrap())
                }
            }
            Out::Broadcast(_) if !alice => continue,
            other => panic!("unexpected fixture effect {other:?}"),
        };
        queue.extend(more.into_iter().map(|out| (side, out)));
        if awaiting_instances.is_none()
            && matches!(
                hub.phase(),
                opening::HubPhase::Chosen | opening::HubPhase::Offered
            )
        {
            awaiting_instances = Some(hub.to_bytes());
        }
    }
    assert!(holder.wholly_funded());
    assert_eq!(hub.phase(), opening::HubPhase::Funded);
    Opened {
        seed,
        holder: holder.to_bytes(),
        started,
        hub: hub.to_bytes(),
        #[cfg(feature = "node")]
        awaiting_instances: awaiting_instances.expect("the hub awaited her instances"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use licash_contract::opening::Phase;

    #[test]
    fn the_experimental_opening_loads_under_genuine_trust_alone() {
        let opened = opened_experimental();
        let context = |experiment| Context {
            tip: 0,
            trust: crate::trust_in(ChainProfile::Core30DefaultRegtest, experiment).unwrap(),
        };
        let holder = Holder::load(&opened.holder, &opened.seed, &context(true)).unwrap();
        assert!(holder.phase() >= Phase::Funded);
        assert_eq!(
            holder.base().unwrap().parts().graph.id,
            licash_contract::BLS12_381_GRAPH
        );
        let error = Holder::load(&opened.holder, &opened.seed, &context(false))
            .err()
            .unwrap();
        assert!(error.to_string().contains("trust differ"), "{error}");
        let compact = holder.to_compact_bytes();
        let loaded = Holder::load_compact(&compact, &opened.seed, &context(true)).unwrap();
        assert_eq!(loaded.to_bytes(), opened.holder);
    }
}
