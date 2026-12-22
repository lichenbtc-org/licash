# For agents

Main is the release (docs/releases.md): CI (.github/workflows/ci.yml) runs
on each push to it, and publishes only from a green run (the macOS jobs
hold back only the macOS app). The hooks and
checks below catch what CI refuses most, at a fraction of its cost.

## Git hooks

Install once per clone with `prek install`. Add `--force` where
`core.hooksPath` is set globally; a hook there must then run the
repository's.

- At commit: formatting (`scripts/check fmt`), each `Cargo.lock` checked
  against its manifests (`scripts/check lock`), the wallet view's types and
  tests, and gofmt.
- At push: clippy and rustdoc, warnings refused, for each workspace whose
  sources the pushed commits change, and fmt and the lockfiles again: a
  rebase runs no hook, and its merges are often what fmt refuses.

Never pass `--no-verify`. If a hook fails on code you did not touch, say
so; do not commit over it.

## Before calling a change done

Commit, then run what the push will run:

    prek run --stage pre-push --from-ref origin/main --to-ref HEAD

You can also run one step, for example `scripts/check clippy apps` or
`scripts/check doc root`; `scripts/check` alone lists them. Once a
workspace is built, a step takes seconds to a minute. The first run builds
its lints and docs, which takes longer.

What CI refuses most:

- A public item's docs linking a private item, such as ``[`private`]``.
  Name it in backticks without the link.
- A dependency changed in `crates/` or `apps/` with only its own lockfile
  updated. `apps/web/core`, `apps/desktop/app`, `sp1/` and `regtest/` build
  some of those crates by path, each workspace with its own lockfile.
  `scripts/check lock` names each stale one; update it with
  `cargo update --workspace --manifest-path <its Cargo.toml>`.
- Formatting and clippy.

## The suites left to CI

Unit tests take minutes per workspace. The end-to-end suites need Docker,
Bitcoin Core or an emulator (`apps/e2e/run.sh`, `apps/web/e2e/run.sh`,
`regtest/run.sh`). Run the tests of what you changed by name, with
`cargo test --locked -p CRATE NAME`.

A change to what an end-to-end test reads or taps (an API's answer, a
label, a button) needs that test changed too. Find it with grep, then run
it, or say that it was not run.
