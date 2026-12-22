//! Whether a program reads what this build's library makes. The hub asks
//! before it opens a contract, of the contract's own Base (`licash-sp1
//! hp-reads <base.bin> [program]`), and at startup, of the benchmark's
//! input (`licash-sp1 probe <program>`). A program built before a change of
//! the format of notes, spends or Bases reads neither, and a contract
//! opened under it is one the hub can't prove anything of: each claim of
//! it would be paid all it asks.

use std::fs::read;

use anyhow::{anyhow, bail, Context, Result};
use licash::base::Base;
use licash::recovery::chained;
use licash_hp::{headers::ChainProof, HubInput, RequestKeys};
use licash_statement::{checksum_digits, Exit, Request, Respond, SlotSpend};

use crate::probe;
use crate::zkvm::{self, Run};

/// An input of `base` that the statement reads and refuses: an exit of
/// nothing, no evidence, her request's keys all zeros, and of a chained
/// contract a proof of no chain.
pub fn input_of(base: Base) -> HubInput {
    let digits = |bytes| vec![[0; 20]; 2 * bytes + checksum_digits(bytes)];
    let chain = chained(base.parts().graph.id).then(|| ChainProof {
        journal: Vec::new(),
        tip: Vec::new(),
        openings: Vec::new(),
    });
    // A leaf carrier's slot spend carries a reserved hash, which the input
    // writes and reads only then (`SlotSpend::write`, `SlotSpend::read`).
    let leaf = licash_hp::carrier(&base) == licash_statement::Carrier::Leaf;
    HubInput {
        base,
        exit: Exit {
            headers: Vec::new(),
            request: Request {
                funding: Vec::new(),
                tx: Vec::new(),
                header: [0; 80],
                index: 0,
                path: Vec::new(),
                coinbase: Vec::new(),
                coinbase_path: Vec::new(),
                reserved: [0; 32],
            },
            publish: SlotSpend {
                tx: Vec::new(),
                header: [0; 80],
                index: 0,
                path: Vec::new(),
                coinbase: Vec::new(),
                coinbase_path: Vec::new(),
                reserved: leaf.then_some([0; 32]),
            },
            respond: Respond {
                tx: Vec::new(),
                header: [0; 80],
                index: 0,
                path: Vec::new(),
                coinbase: Vec::new(),
                coinbase_path: Vec::new(),
                reserved: [0; 32],
            },
            disclosure: None,
        },
        evidence: Vec::new(),
        keys: RequestKeys::new(digits(4), digits(32)).expect("keys of their lengths"),
        invalid: 0,
        chain,
        other_e: None,
    }
}

/// That `elf` reads `bytes`, an input this library reads: it does if it
/// proves something of it, or refuses it once read. One that can't decode
/// it, or fails otherwise, does not.
pub async fn reads_input(elf: Vec<u8>, bytes: &[u8]) -> Result<()> {
    HubInput::from_bytes(bytes).map_err(|e| anyhow!("this library reads no such input: {e:?}"))?;
    let client = zkvm::light().await;
    match zkvm::run(&client, elf, bytes, &[]).await {
        Ok(Run::Holds(..) | Run::Refused) => Ok(()),
        Ok(Run::Unread) => bail!("it does not read the input this build's library makes"),
        Err(e) => bail!("it fails on it: {e:#}"),
    }
}

/// `hp-reads`: that `program` reads a statement's input of the Base whose
/// bytes are at `path`.
pub async fn reads(path: &str, program: Option<&str>) -> Result<()> {
    let bytes = read(path).with_context(|| format!("the Base at {path}"))?;
    let base = Base::from_bytes(&bytes).map_err(|e| anyhow!("not a Base: {e}"))?;
    let elf = probe::program(program)?;
    reads_input(elf, &input_of(base).to_bytes())
        .await
        .context("the program reads no statement's input of this Base")?;
    println!("hp: the program reads a statement's input of this Base");
    Ok(())
}

/// The probe's: that `program` proves the benchmark's input, which this
/// build's library made and proves, as the library does.
pub async fn proves_bench(program: &str) -> Result<()> {
    let elf = probe::program(Some(program))?;
    let bytes = crate::bench::input()?;
    let expected = crate::hp::expected(&bytes);
    expected
        .as_ref()
        .map_err(|e| anyhow!("this build's library proves no benchmark: {e:#}"))?;
    let client = zkvm::light().await;
    zkvm::agrees(zkvm::run(&client, elf, &bytes, &[]).await?, &expected)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn kept(name: &str) -> Vec<u8> {
        read(Path::new(env!("CARGO_MANIFEST_DIR")).join(name)).unwrap()
    }

    /// The program signet's and Mutinynet's contracts open under, as
    /// `apps/contracts` pins it (`SIGNET`): read from its source, so that
    /// this follows the pin.
    fn signet() -> String {
        let source = String::from_utf8(kept("../../apps/contracts/src/lib.rs")).unwrap();
        let at = source
            .find("pub const SIGNET: [u8; 32] =")
            .expect("the pin");
        let rest = &source[at..];
        let start = rest.find("hex!(\"").expect("its id") + 6;
        let id = rest[start..start + 64].to_owned();
        assert!(id.bytes().all(|c| c.is_ascii_hexdigit()), "{id}");
        id
    }

    /// The inputs the statement's tests export (`export_inputs`,
    /// `export_worst_inputs`, docs/sp1.md), made by this checkout's code.
    fn exported() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = std::process::Command::new(env!("CARGO"))
            .current_dir(&root)
            .env("LICASH_HP_INPUTS", dir.path())
            .env_remove("LICASH_HP_GRAPH")
            .args(["test", "--locked", "--release", "--manifest-path"])
            .arg(root.join("regtest/Cargo.toml"))
            .args(["-p", "licash-hp", "--test", "statement", "--", "export_"])
            .args(["--skip", "export_chained_inputs"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "the export: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        dir
    }

    /// The pinned program proves the benchmark's input, which this library
    /// made and reads (`bench::tests`), as the library does: a change of
    /// format with no new program fails here, and at a hub's startup.
    #[tokio::test]
    async fn the_pinned_program_proves_what_the_library_makes() {
        proves_bench(&signet()).await.unwrap();
    }

    /// The pinned program decides each input the statement's tests export
    /// as the library does: none it can't read, nor one it decides
    /// otherwise. (`answered-chained` verifies a proof of the chain, which a
    /// GPU makes: docs/sp1.md. The disclosed ones and graph 20's are chained
    /// too, run with no proof of their chain: the run defers its
    /// verification, and the decision is the statement's own.)
    #[tokio::test]
    async fn the_pinned_program_decides_what_the_current_code_exports() {
        let dir = exported();
        let pinned = probe::program(Some(&signet())).unwrap();
        let client = zkvm::light().await;
        let refused = ["unanswered", "disclosed-late", "signature-truncated"];
        for name in [
            "answered",
            "unanswered",
            "answered-funded",
            "answered-rest",
            "worst",
            "worst-alone",
            "answered-64",
            "worst-64",
            "worst-alone-64",
            "worst-128",
            // Graph 20's worst cases, chained: the most a spend may be
            // cited 64 times, and a claim of a transaction lock's outputs
            // (8 a branch, and 64 with 64 items), as its window shows.
            "worst-tx-64",
            "tx-early",
            "tx-default",
            "tx-refund",
            "tx-evidence",
            "tx-early-64",
            "tx-default-64",
            "tx-refund-64",
            "tx-evidence-64",
            // The rule `SIGNET_DISCLOSE_BY` turns on: the Hub's disclosure
            // counts in the publication window's last block, not after it.
            "disclosed-in-time",
            "disclosed-late",
            // A point lock paid by its scalar, activated, and the refund of
            // one of her own notes: what `SIGNET_POINT_LOCKS` says it reads.
            "point-locks",
            "signature-lock",
            "signature-truncated",
            // The rule `PARTIAL_OWN_FROM` turns on: a lock of her own notes
            // that one other spend shares inputs with keeps what its other
            // inputs held, and the most of it a statement reads.
            "partial-own",
            "partial-own-worst",
            // The rule `SIGNED_INPUTS_FROM` turns on: such a lock counts
            // only if each of its inputs signed the claim.
            "unsigned-own-worst",
            "unsigned-own-cited",
        ] {
            let bytes = read(dir.path().join(format!("{name}.bin"))).unwrap();
            let expected = crate::hp::expected(&bytes);
            let run = zkvm::run(&client, pinned.clone(), &bytes, &[])
                .await
                .unwrap();
            zkvm::agrees(run, &expected).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            // What it proves and refuses, both.
            assert_eq!(expected.is_err(), refused.contains(&name), "{name}");
        }
    }

    /// An input of any Base, chained or not, is one the library reads and
    /// refuses; the pinned program reads it, and another program, the
    /// chain's, does not.
    #[tokio::test]
    async fn the_pinned_program_reads_an_input_of_a_base_and_another_does_not() {
        let pinned = probe::program(Some(&signet())).unwrap();
        let chain_id = String::from_utf8(kept("../hp-guest/chain.id")).unwrap();
        let chain = probe::program(Some(chain_id.trim())).unwrap();
        let base = HubInput::from_bytes(&kept("bench.bin")).unwrap().base;
        let mut parts = base.parts().clone();
        assert!(!chained(parts.graph.id));
        // The graphs a hub opens contracts on: chained ones (14), of a leaf
        // carrier (15), of two claims owed nothing (16), and of the
        // disclosure counted within the publication window (17).
        let mut bases = vec![base];
        for id in [
            licash::recovery::SIGNED_FROM,
            licash::recovery::LEAF_FROM,
            licash::recovery::PI1_ALONE_FROM,
            licash::recovery::DISCLOSE_BY_FROM,
        ] {
            parts.graph.id = id;
            bases.push(Base::new(parts.clone()).unwrap());
        }
        for base in bases {
            let bytes = input_of(base).to_bytes();
            let read = HubInput::from_bytes(&bytes).unwrap();
            assert!(licash_hp::check(&read).is_err());
            reads_input(pinned.clone(), &bytes).await.unwrap();
            let e = reads_input(chain.clone(), &bytes).await.unwrap_err();
            assert!(e.to_string().contains("does not read"), "{e:#}");
        }
        // Nor does any program read what the library doesn't.
        let e = reads_input(pinned, b"not an input").await.unwrap_err();
        assert!(e.to_string().contains("this library"), "{e:#}");
    }

    /// The slim graph's Base (no reserve of hers, no default close,
    /// `licash::recovery::reserve_free`) is read by the pinned program, which
    /// `SIGNET_SLIM` says. (The program before it, which refused that Base,
    /// was retired by value notes.)
    #[tokio::test]
    async fn the_pinned_program_reads_the_slim_graphs_base() {
        let mut parts = HubInput::from_bytes(&kept("bench.bin"))
            .unwrap()
            .base
            .parts()
            .clone();
        parts.graph.id = licash::recovery::SLIM_FROM;
        parts.graph.reserve_alice = 0;
        parts.close.script.clear();
        parts.close.fee = 0;
        let bytes = input_of(Base::new(parts).unwrap()).to_bytes();
        reads_input(probe::program(Some(&signet())).unwrap(), &bytes)
            .await
            .unwrap();
    }
}
