//! Frozen fixtures of each contract generation a build must keep playing.
//!
//! A generation is a Base form, a graph id and a program. Contracts opened
//! under it stay live (a contract's length, plus its dispute windows, after
//! the last one opened), so every later build must read what it stored,
//! rebuild the transactions it signed and decide its statements as before.
//! The directories under `tests/generations/` are what one generation was
//! when it was added. They are FROZEN: a failure here is a change that
//! breaks live contracts, to be undone or handled as the runbook says
//! ("Contract generations" in docs/releases.md), never answered by writing
//! the fixtures again. Only a new generation adds a directory.
//!
//! Each directory holds:
//! - `base.bin`: the Base, as a hub and a holder commit to it.
//! - `graph.txt`: the seeds and hashlocks the graph is built from
//!   (`graph::build` with keys derived as an opening derives them), the
//!   funding outpoint, and the name, txid and leaf digest of every
//!   transaction of the graph. The garbled instances do not enter: only
//!   their hashlocks do, and those are recorded.
//! - `statement-input.bin`, `statement-journal.hex` and `statement-chain.hex`: the Hub's
//!   statement input (`licash_hp::HubInput::to_bytes`), the journal
//!   `licash_hp::check_on` decides it with and the chain program id it is chained on. Written by
//!   crates/licash-hp/tests/statement.rs, which also has the guest's side.
//! - `hub-state.bin` and `holder-state.bin` (graphs 17 and 18): what
//!   `opening::Hub::to_bytes` and `Holder::to_bytes` give of a funded
//!   opening, as the hub's store (`openings.state`) and the holder's
//!   (`contracts.state`) keep it, written by `write_generation_rows` in
//!   `src/opening.rs`.
//!
//! Graph 18 (the Winternitz π1, no `equiv_b` leaf, no reserve of hers) names
//! the program that reads its Base, `PROGRAM_SLIM` (`SIGNET`): its directory
//! is named by it. Its statement is checked natively here; sp1/host's tests
//! run the program on a Base of it.
//!
//! Not frozen here:
//! - The program binding of the stored states. A real state holds tens of
//!   megabytes of garbled instances, so these are of an opening under mock
//!   proofs: its Base names the mock program (`[11; 32]`) and setup, not
//!   a program's id. The stored layout (opening state format 8, graph 17's
//!   rules) is frozen, not the program binding.
//! - Graph 16's states: the same layout as graph 17's, and the size.
//! - The SQLite rows around the states (`openings`' format column, phase,
//!   fees): apps/contracts' own tests read those.

use std::path::{Path, PathBuf};

use licash::base::Base;
use licash_contract::graph::{self, HolderPub, HubPub};
use licash_contract::keys::{HolderKeys, HubKeys};
use lichen_btc::bitcoin::hashes::{sha256, Hash as _};
use lichen_btc::bitcoin::{OutPoint, Txid};

/// The program the generations up to graph 17 name: `SIGNET_BEFORE` of
/// apps/contracts.
const PROGRAM: &str = "006df8db48316d6dbd3b19730ce424e762ae0257c26dec387d49420f0cc1fdd2";

/// The program the slim graph (id 18, [`licash::recovery::SLIM_FROM`]) names,
/// which reads its Base: `SIGNET` of apps/contracts.
const PROGRAM_SLIM: &str = "00ef28e972ac2d8430476c809c0e4df39e821a5af8ab617c91fba0577d11150e";

/// The program a contract of graph `graph` opens under.
fn program(graph: u32) -> &'static str {
    if graph >= licash::recovery::SLIM_FROM {
        PROGRAM_SLIM
    } else {
        PROGRAM
    }
}

/// Every generation frozen, by graph id (its directory is
/// [`directory`]'s). Adding one is adding a line and a directory.
const GENERATIONS: [u32; 3] = [16, 17, 18];

fn name(graph: u32) -> String {
    format!("base7-graph{graph}-{}", &program(graph)[..8])
}

fn directory(graph: u32) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/generations")
        .join(name(graph))
}

/// What every failure says, so that nobody answers it by regenerating.
fn live(graph: u32, what: &str) -> String {
    format!(
        "generation {}: {what}. Contracts of this generation may still be live: this build \
         must play them as before. Do not regenerate the fixtures; see \"Contract generations\" \
         in docs/releases.md",
        name(graph)
    )
}

fn read(graph: u32, file: &str) -> Vec<u8> {
    let path = directory(graph).join(file);
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{}", live(graph, &format!("{} unreadable: {e}", file))))
}

fn text(graph: u32, file: &str) -> String {
    String::from_utf8(read(graph, file)).expect("fixture text")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("hex"))
        .collect()
}

fn array(s: &str) -> [u8; 32] {
    unhex(s).try_into().expect("32 bytes")
}

/// The lines of `graph.txt` and `rows.txt`: a key, then its words.
fn lines(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|l| !l.is_empty())
        .map(|l| l.split(' ').collect())
        .collect()
}

fn values<'a>(lines: &'a [Vec<&'a str>], key: &str) -> Vec<&'a [&'a str]> {
    lines
        .iter()
        .filter(|l| l[0] == key)
        .map(|l| &l[1..])
        .collect()
}

fn one<'a>(lines: &'a [Vec<&'a str>], key: &str) -> &'a str {
    let all = values(lines, key);
    assert_eq!(all.len(), 1, "{key} in the fixture");
    all[0][0]
}

/// The transactions of a graph, one line each, as `graph.txt` records them:
/// `tx <name> <txid> <sha256 of the leaf script> <sha256 of the prevout's script>`.
fn describe(set: &[lichen_contract::Presign]) -> Vec<String> {
    set.iter()
        .map(|p| {
            format!(
                "tx {} {} {} {}",
                p.name,
                p.tx.compute_txid(),
                sha256::Hash::hash(p.leaf.as_bytes()),
                sha256::Hash::hash(p.prevout.script_pubkey.as_bytes()),
            )
        })
        .collect()
}

struct Built {
    contract: String,
    set: Vec<lichen_contract::Presign>,
}

/// The graph of the generation's fixture, as an opening builds it.
fn rebuild(graph: u32) -> (Base, Built, Vec<Vec<&'static str>>) {
    let base = Base::from_bytes(&read(graph, "base.bin")).unwrap_or_else(|e| {
        panic!(
            "{}",
            live(graph, &format!("its Base is no longer read: {e}"))
        )
    });
    let spec = Box::leak(text(graph, "graph.txt").into_boxed_str());
    let recorded = lines(spec);
    let holder = HolderKeys::derive(
        &array(one(&recorded, "holder_seed")),
        &array(one(&recorded, "opening_id")),
    );
    let hub = HubKeys::for_graph(&array(one(&recorded, "hub_secret")), graph);
    let hmsg = values(&recorded, "hmsg")
        .iter()
        .map(|v| array(v[0]))
        .collect();
    let (holder, hub): (HolderPub, HubPub) = (holder.public(), hub.public());
    let babe = graph::build(&base, &holder, &hub, hmsg).unwrap_or_else(|e| {
        panic!(
            "{}",
            live(graph, &format!("its graph no longer builds: {e}"))
        )
    });
    let funding = OutPoint {
        txid: Txid::from_byte_array(array(one(&recorded, "funding_txid"))),
        vout: 0,
    };
    let set = babe.presign(funding).unwrap_or_else(|e| {
        panic!(
            "{}",
            live(graph, &format!("its transactions no longer build: {e}"))
        )
    });
    let contract = hex(graph::contract_output(&babe)
        .unwrap()
        .script_pubkey
        .as_bytes());
    (base, Built { contract, set }, recorded)
}

#[test]
fn every_generations_base_is_read_and_commits_to_what_it_did() {
    for graph in GENERATIONS {
        let bytes = read(graph, "base.bin");
        let base = Base::from_bytes(&bytes).unwrap_or_else(|e| {
            panic!(
                "{}",
                live(graph, &format!("its Base is no longer read: {e}"))
            )
        });
        let recorded = lines(Box::leak(text(graph, "graph.txt").into_boxed_str()));
        assert_eq!(
            hex(&base.digest()),
            one(&recorded, "base_digest"),
            "{}",
            live(graph, "its Base's digest changed")
        );
        assert_eq!(
            base.to_bytes(),
            bytes,
            "{}",
            live(graph, "its Base is written otherwise")
        );
        let parts = base.parts();
        assert_eq!(parts.graph.id, graph, "{}", live(graph, "its graph id"));
        assert_eq!(
            hex(&parts.recipe.program),
            program(graph),
            "{}",
            live(graph, "its program")
        );
    }
}

#[test]
fn every_generations_graph_rebuilds_the_transactions_it_signed() {
    for graph in GENERATIONS {
        let (_, built, recorded) = rebuild(graph);
        assert_eq!(
            built.contract,
            one(&recorded, "contract_script"),
            "{}",
            live(graph, "its contract output's script changed")
        );
        let expected: Vec<String> = recorded
            .iter()
            .filter(|l| l[0] == "tx")
            .map(|l| l.join(" "))
            .collect();
        assert!(expected.len() > 10, "{}", live(graph, "its txids are lost"));
        assert_eq!(
            describe(&built.set),
            expected,
            "{}",
            live(graph, "the graph builds other transactions than it signed")
        );
    }
}

/// The hub's statement on the stored input: the library decides it as it
/// did. (The program kept decides it as the library does in sp1/host's
/// tests, which `docs/sp1.md` describes.)
#[test]
fn every_generations_statement_input_is_decided_as_recorded() {
    for graph in GENERATIONS {
        let bytes = read(graph, "statement-input.bin");
        let input = licash_hp::HubInput::from_bytes(&bytes).unwrap_or_else(|e| {
            panic!(
                "{}",
                live(
                    graph,
                    &format!("its statement input is no longer read: {e:?}")
                )
            )
        });
        assert_eq!(
            input.base.parts().graph.id,
            graph,
            "{}",
            live(graph, "its input's graph id")
        );
        assert_eq!(
            input.to_bytes(),
            bytes,
            "{}",
            live(graph, "its statement input is written otherwise")
        );
        // The chain program its chain proof names; its receipt is no more
        // verified here than where the input was made.
        let chain = array(text(graph, "statement-chain.hex").trim());
        let program = licash_hp::Program {
            id: chain,
            verify: &|_, _| {},
        };
        let journal = licash_hp::check_on(&input, &program).unwrap_or_else(|e| {
            panic!(
                "{}",
                live(graph, &format!("its statement is refused now: {e:?}"))
            )
        });
        assert_eq!(
            hex(&journal),
            text(graph, "statement-journal.hex").trim(),
            "{}",
            live(graph, "its statement's journal changed")
        );
    }
}

/// The Base of the stored states: of graph 17, its digest as the states
/// were written.
const STATE_BASE_DIGEST: &str = "c21534d573736f6e8f293b52e647e0acfc21c5854d97774b6591fbaac2b81e05";

/// The Base of the stored states of graph 18.
const STATE_BASE_DIGEST_18: &str =
    "13e24b4d29fb4d06126b76381db5f7adbdef29b400c8ed130fe09f2cf135812c";

/// The states of a funded opening, as the stores keep them: this build reads
/// each, and writes it as it was stored, byte for byte.
#[test]
fn the_stored_states_of_a_funded_graph_17_opening_are_read_and_written_as_stored() {
    stored_states_are_read_and_written_as_stored(17, STATE_BASE_DIGEST);
}

/// Of graph 18 (the Winternitz π1, no reserve of hers): its Terms carry the
/// hub's key for π1 of its kind, and its messages are of version 4.
#[test]
fn the_stored_states_of_a_funded_graph_18_opening_are_read_and_written_as_stored() {
    stored_states_are_read_and_written_as_stored(18, STATE_BASE_DIGEST_18);
}

fn stored_states_are_read_and_written_as_stored(graph: u32, digest: &str) {
    use licash_contract::opening::{Context, Holder, Hub, HubPhase, Trust};
    let hub_bytes = read(graph, "hub-state.bin");
    let holder_bytes = read(graph, "holder-state.bin");
    let ctx = Context {
        tip: 1,
        trust: Trust::mock(),
    };
    let peeked = Hub::peek(&hub_bytes).unwrap_or_else(|e| {
        panic!(
            "{}",
            live(
                graph,
                &format!("the hub's stored state is no longer peeked: {e:#}")
            )
        )
    });
    assert_eq!(
        peeked.phase,
        HubPhase::Funded,
        "{}",
        live(graph, "its phase")
    );
    assert_eq!(
        peeked.base.parts().graph.id,
        graph,
        "{}",
        live(graph, "its stored graph id")
    );
    assert_eq!(
        hex(&peeked.base.digest()),
        digest,
        "{}",
        live(graph, "its stored Base's digest")
    );
    let hub = Hub::load(&hub_bytes, &ctx).unwrap_or_else(|e| {
        panic!(
            "{}",
            live(
                graph,
                &format!("the hub's stored state is no longer loaded: {e:#}")
            )
        )
    });
    let holder = Holder::load(&holder_bytes, &[1; 32], &ctx).unwrap_or_else(|e| {
        panic!(
            "{}",
            live(
                graph,
                &format!("the holder's stored state is no longer loaded: {e:#}")
            )
        )
    });
    assert_eq!(
        holder.signed().expect("signed").base.digest(),
        peeked.base.digest(),
        "{}",
        live(graph, "the two sides' stored Bases differ")
    );
    assert_eq!(
        Holder::reserve(&holder_bytes).unwrap(),
        peeked.base.parts().graph.reserve_alice,
        "{}",
        live(graph, "her reserve as stored")
    );
    assert!(
        hub.to_bytes() == hub_bytes,
        "{}",
        live(graph, "the hub's state is written otherwise than stored")
    );
    assert!(
        holder.to_bytes() == holder_bytes,
        "{}",
        live(graph, "the holder's state is written otherwise than stored")
    );
}

/// Writes the fixtures of generation `graph` that this crate can: its Base,
/// the graph's inputs and every txid. Run once, when the generation is
/// added, with `LICASH_FIXTURES_WRITE=1 cargo test --manifest-path
/// regtest/Cargo.toml -p licash-contract --test generations -- --ignored
/// write_generation`. It never overwrites: a frozen file is never written
/// again.
#[test]
#[ignore = "writes the fixtures of a new generation, once"]
fn write_generation() {
    if std::env::var("LICASH_FIXTURES_WRITE").is_err() {
        return;
    }
    let graph: u32 = std::env::var("LICASH_FIXTURE_GRAPH")
        .expect("LICASH_FIXTURE_GRAPH")
        .parse()
        .unwrap();
    let id = [graph as u8; 32];
    let mut parts = licash_contract::opening::testing::base_at(&id, graph)
        .parts()
        .clone();
    parts.recipe.program = array(program(graph));
    parts.recipe.setup = lichen_babe::sp1::setup_digest();
    let base = Base::new(parts).expect("a Base of the generation");
    let hmsg = graph::draft_hmsg(base.parts().recipe.kept);
    let funding = Txid::from_byte_array([5; 32]);
    let mut out = vec![
        format!("generation {}", name(graph)),
        "holder_seed ".to_string() + &hex(&[1; 32]),
        "opening_id ".to_string() + &hex(&id),
        "hub_secret ".to_string() + &hex(&[2; 32]),
        format!("funding_txid {}", hex(&funding.to_byte_array())),
        format!("base_digest {}", hex(&base.digest())),
    ];
    out.extend(hmsg.iter().map(|h| format!("hmsg {}", hex(h))));
    let holder = HolderKeys::derive(&[1; 32], &id).public();
    let hub = HubKeys::for_graph(&[2; 32], graph).public();
    let babe = graph::build(&base, &holder, &hub, hmsg).unwrap();
    let set = babe
        .presign(OutPoint {
            txid: funding,
            vout: 0,
        })
        .unwrap();
    out.push(format!(
        "contract_script {}",
        hex(graph::contract_output(&babe)
            .unwrap()
            .script_pubkey
            .as_bytes())
    ));
    out.extend(describe(&set));
    let dir = directory(graph);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, bytes) in [
        ("base.bin", base.to_bytes()),
        ("graph.txt", (out.join("\n") + "\n").into_bytes()),
    ] {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(file))
            .unwrap_or_else(|e| panic!("{file} is frozen: {e}"));
        std::io::Write::write_all(&mut f, &bytes).unwrap();
    }
}
