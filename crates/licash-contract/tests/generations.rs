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
//!   Of a graph that reads point locks, also `statement-input-points.bin`
//!   and `statement-journal-points.hex`: the claim of a lock paid by its
//!   scalar and the refund of one of her own notes, on the same chain.
//! - `hub-state.bin`, `holder-state.bin` and `state-base-digest.hex`: what
//!   `opening::Hub::to_bytes` and `Holder::to_bytes` give of a funded
//!   opening, as the hub's store (`openings.state`) and the holder's
//!   (`contracts.state`) keep it, written by `write_generation_rows` in
//!   `src/opening.rs`.
//!
//! Value notes reset the contracts (docs/value-notes.md): the generations
//! before were retired, and graph 19 is the first with value notes, frozen
//! under statement program `00bfbfef…`; graph 20 (64 outputs a branch and
//! transaction locks) under `00856902…`; graph 21 (point locks) under
//! `00a4c02f…`; graph 22 (signed receipts) under `00959fd8…`; graph 23 (the partial recovery of a lock of
//! her own notes) under `00a51b69…`; graph 24 (such a lock counted only if
//! its inputs signed the claim) under `00f6c4be…`. To add a generation, build its
//! program, then run the three writers with `LICASH_FIXTURES_WRITE=1
//! LICASH_FIXTURE_GRAPH=<id> LICASH_FIXTURE_PROGRAM=<program id, 64 hex>`:
//! `write_generation` here, `write_generation_rows` in `src/opening.rs` (lib
//! tests) and `chained::write_generation_inputs` in
//! crates/licash-hp/tests/statement.rs, then add `(<id>, "<program id>")` to
//! [`GENERATIONS`].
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

/// Every generation frozen: its graph id and the id of the statement
/// program that reads its Base (`SIGNET` of apps/contracts when it was
/// added, 64 hex digits). Its directory is [`name`]'s. Adding one is adding
/// a line and a directory.
const GENERATIONS: [(u32, &str); 6] = [
    (
        19,
        "00bfbfeff03201b7ef6a3af651b73b58de7f138b6e9c3bbf4234e4bf1968bb5a",
    ),
    (
        20,
        "008569027fa35b1ef3e1153371b470b35df11ab9d0ec2073b48086c1e6234854",
    ),
    (
        21,
        "00a4c02f89eb761676603b3767ac50b7c65cd503b7c9c2077ad2a23f44828324",
    ),
    (
        22,
        "00959fd81f8585437868783b726f684b2751d1703cf773a2facff59a938adad8",
    ),
    (
        23,
        "00a51b6997b1c83ef38f4183053d494663a65e68ac12bf287ea1c25887ab1a30",
    ),
    (
        24,
        "00f6c4be28cf82dc4d7ef7c9cd3005d331277046b4a693b142a05f633a5d0554",
    ),
];

fn program(graph: u32) -> &'static str {
    GENERATIONS
        .iter()
        .find(|(g, _)| *g == graph)
        .unwrap_or_else(|| panic!("generation {graph} is not frozen"))
        .1
}

/// The directory name of a generation of `graph` and `program`.
fn name_of(graph: u32, program: &str) -> String {
    format!("base8-graph{graph}-{}", &program[..8])
}

fn name(graph: u32) -> String {
    name_of(graph, program(graph))
}

fn directory_of(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/generations")
        .join(name)
}

fn directory(graph: u32) -> PathBuf {
    directory_of(&name(graph))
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
    for (graph, _) in GENERATIONS {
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
    for (graph, _) in GENERATIONS {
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
/// tests, which `docs/sp1.md` describes.) Of a generation that reads point
/// locks (graph 21 on) also on the stored claim of one: a lock paid by its
/// scalar, and the refund of a lock of her own notes the hub never
/// certified.
#[test]
fn every_generations_statement_input_is_decided_as_recorded() {
    for (graph, _) in GENERATIONS {
        statement_input_is_decided_as_recorded(graph, "statement-input.bin", "statement-journal");
        if licash::recovery::point_locks(graph) {
            statement_input_is_decided_as_recorded(
                graph,
                "statement-input-points.bin",
                "statement-journal-points",
            );
        }
    }
}

fn statement_input_is_decided_as_recorded(graph: u32, input: &str, journal: &str) {
    let bytes = read(graph, input);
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
    let decided = licash_hp::check_on(&input, &program).unwrap_or_else(|e| {
        panic!(
            "{}",
            live(graph, &format!("its statement is refused now: {e:?}"))
        )
    });
    assert_eq!(
        hex(&decided),
        text(graph, &format!("{journal}.hex")).trim(),
        "{}",
        live(graph, "its statement's journal changed")
    );
}

/// The states of a funded opening, as the stores keep them: this build reads
/// each, and writes it as it was stored, byte for byte. (Of the graph 17
/// and 18 generations, retired by value notes, the stored layout was the
/// same; the Base of these states is of a mock program.)
#[test]
fn the_stored_states_of_every_generation_are_read_and_written_as_stored() {
    for (graph, _) in GENERATIONS {
        let digest = text(graph, "state-base-digest.hex");
        stored_states_are_read_and_written_as_stored(graph, digest.trim());
    }
}

/// Graph 19, the first generation of value notes, is frozen.
#[test]
fn generation_19_is_frozen() {
    assert!(
        GENERATIONS.iter().any(|(graph, _)| *graph == 19),
        "add (19, <program id>) to GENERATIONS once its fixtures are written"
    );
}

/// Graph 20, of spends of 64 outputs and transaction locks, is frozen with
/// the program that reads them, beside graph 19's, which its contracts
/// keep.
#[test]
fn generation_20_is_frozen() {
    assert!(
        GENERATIONS.iter().any(|(graph, _)| *graph == 20),
        "add (20, <program id>) to GENERATIONS once its fixtures are written"
    );
}

/// Graph 21, of point locks, is frozen with the program that reads them,
/// beside graph 19's and 20's, which its contracts keep.
#[test]
fn generation_21_is_frozen() {
    assert!(
        GENERATIONS.iter().any(|(graph, _)| *graph == 21),
        "add (21, <program id>) to GENERATIONS once its fixtures are written"
    );
}

/// Graph 22, of signed receipts, is frozen with the program that reads
/// them, beside graph 19's, 20's and 21's, which its contracts keep.
#[test]
fn generation_22_is_frozen() {
    assert!(
        GENERATIONS.iter().any(|(graph, _)| *graph == 22),
        "add (22, <program id>) to GENERATIONS once its fixtures are written"
    );
}

/// Graph 23, of the partial recovery of a lock of her own notes, is frozen
/// with the program that decides it, beside the earlier ones, which its
/// contracts keep.
#[test]
fn generation_23_is_frozen() {
    assert!(
        GENERATIONS.iter().any(|(graph, _)| *graph == 23),
        "add (23, <program id>) to GENERATIONS once its fixtures are written"
    );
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
    let deadlines = Holder::deadlines(&holder_bytes).unwrap();
    let signed = holder.signed().expect("signed");
    let terms = &signed.base.parts().graph;
    assert_eq!(
        (deadlines.request_height, deadlines.publication_window),
        (terms.request_height, terms.publication_window),
        "{}",
        live(graph, "her deadlines as stored")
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
    let named = std::env::var("LICASH_FIXTURE_PROGRAM").expect("LICASH_FIXTURE_PROGRAM");
    let id = [graph as u8; 32];
    let mut parts = licash_contract::opening::testing::base_at(&id, graph)
        .parts()
        .clone();
    parts.recipe.program = array(&named);
    parts.recipe.setup = lichen_babe::sp1::setup_digest();
    let base = Base::new(parts).expect("a Base of the generation");
    let hmsg = graph::draft_hmsg(base.parts().recipe.kept);
    let funding = Txid::from_byte_array([5; 32]);
    let mut out = vec![
        format!("generation {}", name_of(graph, &named)),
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
    let dir = directory_of(&name_of(graph, &named));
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
