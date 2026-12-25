//! Contracts on BLS12-381 under a holder's own setup, on a regtest node:
//! with stand-ins for SP1's provers and the setup's checker, this same
//! binary, their proofs forged with a known trapdoor and verifying, or with
//! the real commands. A harness of its own, so that a hub can run it as
//! those commands. `cargo test -p licash-hub-service --release --test
//! experimental_bls12_381 -- --ignored` runs the flow (`flow.rs` says what
//! it takes of the environment), `-- selfcheck` checks the stand-ins.

use std::process::ExitCode;

#[path = "experimental_bls12_381/flow.rs"]
mod flow;
#[path = "experimental_bls12_381/forge.rs"]
mod forge;
#[path = "experimental_bls12_381/hub.rs"]
mod hub;
#[path = "experimental_bls12_381/measure.rs"]
mod measure;
/// Notes minted as the hub's issuer, as the hub service's tests do.
#[path = "mint/mod.rs"]
mod mint;
#[path = "experimental_bls12_381/selfcheck.rs"]
mod selfcheck;
#[path = "experimental_bls12_381/standin.rs"]
mod standin;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let is = |wanted: &str| args.iter().any(|a| a == wanted);
    // A command takes an argument at least: alone, its name is a filter of
    // `cargo test`'s.
    if args.len() > 1 && standin::COMMANDS.contains(&args[0].as_str()) {
        return standin::run(args);
    }
    let ran = if is("selfcheck") {
        selfcheck::run_all()
    } else if is("--list") {
        Ok(())
    } else if is("--ignored") || is("--include-ignored") {
        flow::run()
    } else {
        println!("experimental_bls12_381: ignored (needs bitcoind and a release build)");
        Ok(())
    };
    match ran {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
