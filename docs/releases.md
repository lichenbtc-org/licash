# Releases

Licash is in public beta on Mutinynet and signet, released from `main`:
each push to `main` whose CI passes publishes. `main` changes every day,
so every change keeps working with the builds already out
([Compatibility](#compatibility)), and with the contracts they opened
([Contract generations](#contract-generations)).

`beta-1` (December 2026) was the one tagged beta: its release, its app and
its images (`:beta-1`) stay. Value notes are a reset: a hub or wallet
(an app's, or a service's) of beta-1 is refused by the builds since, left as it is, and played by beta-1
until it ends ([Upgrading from beta-1](#upgrading-from-beta-1)).

## What a build is

Once every job passes on `main`, CI publishes:

- the services' images, tagged `main` and `sha-<commit>`:
  `ghcr.io/lichenbtc-org/licash-<image>` (hub, its standby, its prover,
  wallet, swaps, observatory, bridge). A deployment follows `main`, or names
  a `sha-<commit>` to choose when it moves. No image is tagged `latest`.
  They build on base images pinned by digest, moved by
  `scripts/update-dependencies.sh`.
- the Android app, `licash-main.apk`, and the desktop installers, with their
  `SHA256SUMS` and the app's `version.json`, on the `main-build` prerelease,
  replaced each time.

The app's version code is its commit's time in minutes since 1970, and its
version the commit's day in UTC (Settings, About shows it with the commit):
each build installs over the one before it, and over `beta-1` (code 2).
Before replacing the app, CI checks it is signed by the key of the app
published ([docs/android.md](android.md#releases)) and that its code is
above the one `version.json` says was published: a run of an older commit
finishing after a newer one publishes nothing, and a commit dated before
the one published (a clock behind) fails, fixed by a later commit.

## Upgrading from beta-1

Value notes ([value-notes.md](value-notes.md)) changed the stores of hubs
and wallets: a build since refuses one of beta-1, leaves it as it is, and
names the build that reads it.

- **Android, command line:** spend or pay out the notes of a beta-1 wallet
  with beta-1, and let its contracts close there; then make a new wallet
  with `licash-main.apk` or the `:main` image.
- **Hubs, standbys:** run beta-1 until its contracts close, then make a hub
  anew with `init` in a new data directory on `main` (or a `sha-<commit>`),
  hub before standby ([deploy.md](deploy.md#upgrading)). Install the new
  program before starting the hub: it quotes the slim generation
  ([below](#contract-generations)).
- **Swap providers, observatories, bridges:** each keeps a wallet: pay out
  its notes with beta-1, then start it on `main` (or a `sha-<commit>`) in
  a new data directory.
- **Bridges:** its wallets' requests now name the bridge they are for
  (`licash/bridge/request/v2`), which a bridge of beta-1 does not read and
  which a bridge since requires: apps of beta-1 cannot use an upgraded
  bridge, nor upgraded apps a bridge of beta-1. Upgrade a public bridge as
  its apps move to `main`.

`apps/e2e/upgrade.sh` plays this: the regtest ecosystem on beta-1's images
and a wallet of beta-1, then this checkout's hubs refusing the same volumes
and its library the same wallet, which beta-1 still reads.

## Compatibility

Wallets, hubs, swap providers, bridges and observatories of any build still
in use work together, and a contract keeps the terms it opened under
until it ends. The rules a change follows for that:

- **Between components** (HTTP APIs, Nostr events, files handed over): a
  field is added optional, and read as absent by builds before it, which
  ignore what they do not know. A field is removed only once no build in use
  sends or needs it. A change that cannot be read both ways (another signed
  domain, another meaning of a field) is served in both forms, the old and
  the new, for 90 days at least: the server first, then the clients. The
  hub's `protocol` (`/v1/info`) moves only for a change no server can serve
  both ways, and such a hub keeps the protocol before for the same time.
- **Stores** (every SQLite file, its components' `schema_versions`; the
  app's backups): a component's version moves only with a step forward from
  each version a build since beta-1 wrote, made in one transaction at its
  first open, and tested on a file written by the build before. A version
  above the build's is refused and left as it is: no downgrade. An Android
  app cannot be put back to the build before, as no lower version code
  installs, so a build of the app never refuses a wallet the build before
  it wrote.
- **Contracts:** below.

A failing test of a contract above (a fixture, a stored layout, a quoted
field) is a break of a build in use: change the code, not the test, unless
the break is intended, said in the commit, and served both ways as above.

## Contract generations

A contract is played under the rules it opened under, as long as it lives:
its Base's form (`LICASH-BASE\x08`) and graph version (3), its graph id
(the rules `licash::recovery` gates by `*_FROM`), its statement program and
the chain program that one verifies, the setup its proofs verify under, and
the transactions Lichen's graph builds for it at the pinned revision. Those
together are its generation, named as
`base8-graph19-00bfbfef` (its Base's form, graph and program). Graph 19, which hubs
quote, is program `00bfbfef` with chain program `51c88711`: the slim graph
(no reserve of the holder's, no default close deposit, π1 signed with
Winternitz, so a forced close is paid from her own coins on Bitcoin and
weighs less, [sp1.md](sp1.md#measured)) over value notes
([value-notes.md](value-notes.md)), whose claims name 64 items at most
(`licash::claim::MAX_ITEMS`; the statement's masks of the items it voids or
flags are 64 bits, and a response's disclosure has 128 slots).

Value notes are a reset: graphs 16 to 18 (programs `006df8db` and
`002cc80c`) are played by the build before, and their fixtures are retired
here. Graph 19, the first generation of value notes, is frozen in
`crates/licash-contract/tests/generations/base8-graph19-00bfbfef`;
`crates/licash-contract/tests/generations.rs` says how to write the next.

Every build plays (pays, closes, recovers from, disputes and proves) every
generation a build since beta-1 opened contracts of while any such contract
may live. A generation retires only once the last build opening it is
replaced on every network and the longest contract a hub lets open
(`--contracts-max-blocks`, 52,560 blocks unless set) and its dispute
windows have passed since. A contract of a retired generation still alive
is played by a build from before it retired (its `sha-<commit>` image),
and a hub refuses to start on one it cannot read
([hub.md](hub.md#upgrading)).

Each generation opened since beta-1 has frozen fixtures, written once from
fixed seeds and never written again: its Base, the stored rows of its hub
and holder, the transaction ids of its graph, and a statement input with
its decision. Their tests fail when this checkout no longer reads one,
builds other transactions for it, or decides its statement otherwise. A
new generation adds its own beside them.

### Changing a generation

What each change takes, in the order of rollout: hubs and providers
reading the new and the old first, then the apps, then hubs quoting the
new. An app of a build before refuses a quote it does not know, so a hub
quotes a new generation only once the apps it serves read it.

- **A graph id under the same program** (a new rule the program already
  decides): a `*_FROM` gate in `licash::recovery`, set in `Trust` for the
  program, its fixture. Contracts of earlier ids keep their rules by their
  id.
- **A statement program:** built and kept as `sp1/programs/<id>.elf`, named
  `SIGNET` in `apps/contracts`, the one before moved to `SIGNET_BEFORE`,
  its fixture ([sp1.md](sp1.md#programs-kept)). Every hub installs every
  program kept before it starts: the hub's image holds them.
- **Anything single-valued today:** the Base's form, `GRAPH_VERSION`, the
  opening's wire version, the hub's contract row format, the holder's
  component version, the chain program (a hub keeps one chain), a Lichen
  revision that builds other transactions, or the setup. Each is read as
  exactly one value, so changing it in place would leave the contracts of
  the one before unreadable. Before the first such change, its reader takes
  a set: the old code kept beside the new, chosen by what the contract
  stored, and the new generation's fixture beside the old one's. The old
  one is deleted only once its generation retires.
- **A Lichen bump** whose fixtures show other transactions for an existing
  generation: keep the old revision for that generation (a second, renamed
  dependency), as above.

## Publishing

Merge to `main`. To move the public deployments, pull `main` (or the
`sha-<commit>` chosen) on each, hub before standby, and say in the README
what changed for testers when it is worth saying.
