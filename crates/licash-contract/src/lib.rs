//! licash's recovery contract on Lichen's BABE graph (`lichen_babe::graph`)
//! behind Licash's front, where the hub proves: the holder requests what she claims and publishes
//! her claim, the hub responds with what she is owed and proves it, and
//! she challenges a false proof with the instances she garbled at opening.
//!
//! `graph` builds the graph from Base and both parties' keys (`keys`);
//! `opening` opens it between a holder and a hub over `wire`'s messages;
//! `dispute` is each side's moves on the chain, `exit` what its statement
//! (`licash_statement`) reads of the exit's blocks. The regtest suite
//! (`regtest/`) plays it on Bitcoin Core.

pub mod dispute;
pub mod exit;
pub mod garbling;
pub mod graph;
pub mod keys;
pub mod opening;
pub mod reserve;
pub mod wire;

use anyhow::{bail, Result};
use lichen_babe::Suite;

/// The most instances a holder garbles for an opening: what the hub may
/// ask of her, as each costs her a garbling (and the kept ones an upload).
pub const MAX_INSTANCES: u16 = 128;

/// The one graph whose contracts run their BABE on BLS12-381, its rules
/// otherwise those of the graph of
/// [`licash::recovery::SIGNED_INPUTS_FROM`]. Graph 25 is no graph.
pub const BLS12_381_GRAPH: u32 = 26;

/// The curve a contract of a graph of id `graph` runs its BABE on: its
/// statement's, its π1 key's and its instances'. The graph's id is what a
/// contract commits to that tells (its Base's
/// [`graph_version`](licash::base::Recipe::graph_version) is one for all of
/// them). Not a threshold: a graph this build does not know is of no curve,
/// and a later one is added here by name.
pub fn suite(graph: u32) -> Result<Suite> {
    match graph {
        ..=licash::recovery::SIGNED_INPUTS_FROM => Ok(Suite::Bn254),
        BLS12_381_GRAPH => Ok(Suite::Bls12_381),
        _ => bail!("a graph of id {graph}, of a later release: update"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use licash::base::GraphTerms;
    use licash::recovery::{self, Format, SIGNED_INPUTS_FROM};

    #[test]
    fn every_graph_before_is_on_bn254_and_only_graph_26_on_bls12_381() {
        for graph in 0..=SIGNED_INPUTS_FROM {
            assert_eq!(suite(graph).unwrap(), Suite::Bn254, "{graph}");
        }
        assert_eq!(SIGNED_INPUTS_FROM, 24);
        assert_eq!(BLS12_381_GRAPH, 26);
        assert_eq!(suite(BLS12_381_GRAPH).unwrap(), Suite::Bls12_381);
        for graph in [25, 27, 1 << 20, u32::MAX] {
            let e = suite(graph).unwrap_err().to_string();
            assert_eq!(
                e,
                format!("a graph of id {graph}, of a later release: update")
            );
        }
    }

    #[test]
    fn the_bls12_381_graph_keeps_graph_24s_rules() {
        let terms = |id| {
            let mut graph: GraphTerms = opening::testing::base_at(&[3; 32], SIGNED_INPUTS_FROM)
                .parts()
                .graph
                .clone();
            graph.id = id;
            graph
        };
        let rules = |id: u32| {
            let format = Format::at(id);
            (
                [
                    recovery::signature_locks(id),
                    recovery::partial_own(id),
                    recovery::minimal_sizes(id),
                    recovery::signed_inputs(id),
                    recovery::point_locks(id),
                    recovery::tx_locks(id),
                    recovery::own_claims_void(id),
                    recovery::chained(id),
                    recovery::leaf_carried(id),
                    recovery::supported(id),
                    recovery::two_claims_void(id),
                    recovery::pi1_wots(id),
                    recovery::no_equiv(id),
                    recovery::reserve_free(id),
                    recovery::wide(id),
                    recovery::disclose_by(id),
                    format.compact(),
                    format.lean(),
                    format.tx(),
                ],
                format,
                recovery::max_outputs(id),
                recovery::max_body_bytes(id),
                (0..64)
                    .map(|block| recovery::disclosed_in_time(&terms(id), 10, 10 + block))
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(rules(BLS12_381_GRAPH), rules(SIGNED_INPUTS_FROM));
    }
}
