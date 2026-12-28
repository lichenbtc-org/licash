# Releases

Licash is in public beta on Mutinynet and signet, released from `main`:
each push to `main` whose CI passes publishes. `main` changes every day,
so every change keeps working with the builds already out
([Compatibility](#compatibility)), and with the contracts they opened
([Contract generations](#contract-generations)), but for the one that
[breaks it on purpose](#hubs-that-issue-notes-only).

Value notes are a reset: a hub or wallet (an app's, or a service's) of a
build before them is refused by the builds since, left as it is, and played
by that build until it ends. A wallet can keep its on-chain coins and give
up the rest ([Upgrading from before value
notes](#upgrading-from-before-value-notes)).

## What a build is

Once every job passes on `main`, the macOS ones aside, CI publishes:

- the services' images, tagged `main` and `sha-<commit>`:
  `ghcr.io/lichenbtc-org/licash-<image>` (hub, its standby, its prover,
  wallet, swaps, observatory, bridge). A deployment follows `main`, or names
  a `sha-<commit>` to choose when it moves. No image is tagged `latest`.
  They build on base images pinned by digest, moved by
  `scripts/update-dependencies.sh`.
- the Android app, `licash-main.apk`, and the desktop installers, with their
  `SHA256SUMS` and the app's `version.json`, on the `main-build` prerelease,
  replaced each time.
- the macOS app, a `.dmg` with a `.sha256` of its own, added to that
  prerelease once the macOS jobs pass too. GitHub often has no macOS runner
  to give and cancels them: the release then keeps the macOS app of an
  earlier commit. Re-running the failed jobs publishes it, while no later
  commit has been published.

The app's version code is its commit's time in minutes since 1970, and its
version the commit's day in UTC (Settings, About shows it with the commit):
each build installs over every build before it.
Before replacing the app, CI checks it is signed by the key of the app
published ([docs/android.md](android.md#releases)) and that its code is
above the one `version.json` says was published: a run of an older commit
finishing after a newer one publishes nothing, and a commit dated before
the one published (a clock behind) fails, fixed by a later commit.

## Upgrading from before value notes

Value notes ([value-notes.md](value-notes.md)) changed the stores of hubs
and wallets: a build since refuses one of a build before, leaves it as it
is, and names the build that reads it. A wallet is upgraded by an explicit
step that keeps its on-chain coins (its seed and address, its silent payment
coins and its cold storage) and gives up its notes, contracts and what is
under way. A copy of the old file and the files beside it is kept in
`<wallet>.before-value-notes/<UTC time>/`, which a build from before value
notes (a `sha-<commit>` image of it) reads.

To keep the worth of the notes, spend or pay out the notes and let the
contracts close first (notes of less than a sat cannot be paid out, and are
given up), then upgrade.

- **Apps (Android, desktop, web):** install the new app over the old one.
  Where it cannot open the wallet, it offers to keep the coins and give up
  the notes. Then open contracts as usual.
- **Command line:** `licash-wallet upgrade` lists what the wallet keeps and
  gives up, and `licash-wallet upgrade --give-up-notes [--yes]` does it
  ([wallet-cli.md](wallet-cli.md)).
- **Hubs, standbys:** a ledger of a build before value notes is still
  refused. Run that build until its contracts close, then make a hub anew
  with `init` in a new data directory on `main` (or a `sha-<commit>`), hub
  before standby ([deploy.md](deploy.md#upgrading)). Install the new
  program before starting the hub: it quotes the slim generation
  ([below](#contract-generations)).
- **Swap providers, observatories, bridges:** each keeps a wallet: run
  `licash-wallet upgrade` on its wallet file, then start it on `main` (or a
  `sha-<commit>`).
- **Bridges:** its wallets' requests now name the bridge they are for
  (`licash/bridge/request/v2`), which a bridge from before does not read and
  which a bridge since requires: apps from before cannot use an upgraded
  bridge, nor upgraded apps a bridge from before. Upgrade a public bridge as
  its apps move to `main`.

## Hubs that issue notes only

This change breaks the promise above on purpose: hubs now issue notes and
serve locks, and swap providers do everything else. Licash is in public beta
on Mutinynet with no users to keep, so everything moves at once, with no
period of serving both ways. What stops working with a build before it:

- A hub takes no deposits (plain or close deposits, so no close root) and
  runs no Lightning gateway (no `/v1/ln/pay` or `/v1/ln/receive`), no forward
  engine and no read of a provider's file. An older wallet that asks a hub
  for a deposit or the gateway is refused; it asks a swap provider instead.
  `LICASH_HUB_NOTIFY_KINDS` no longer takes `forwarded`.
- A swap of notes between hubs is of point locks only, with no hash
  fallback: a wallet or a provider of a build before, asking or offering one
  under a hash, is declined, and a wallet refuses a provider or a hub that
  names no `point-locks`. Payouts, Lightning and deposits through providers
  stay on hash locks.
- A contract before graph 18 (the ones with a reserve of the holder's) is no
  longer opened by a build since, which refuses it as holder and quotes 18 or
  later as hub. Play one out with the build before (its `sha-<commit>` image).
- Wallets no longer follow a hub's deposits, close deposits or Lightning
  gateway, and `licash-wallet contract recover` (finding a contract's
  reserve from the seed) is removed.
- A provider no longer issues notes at a hub of its own.

Upgrade hubs and providers first, then the apps, as in "Changing a
generation", and expect an app from before to fail against them.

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
  each version a build since value notes wrote, made in one transaction at its
  first open, and tested on a file written by the build before. A version
  above the build's is refused and left as it is: no downgrade. An Android
  app cannot be put back to the build before, as no lower version code
  installs, so a build of the app never refuses a wallet the build before
  it wrote.
- **Contracts:** below.

The steps so far add tables and nullable columns alone, and start no work:
the hub's ledger 6 to 7 (early releases of locks) and 7 to 8 (point locks),
the wallet 8 to 9 (early releases), 9 to 10 (transaction locks), 10 to 11
(point locks, the tweaks of swaps, the parts of a payment from several hubs)
and 11 to 12 (the privacy of withdrawals to cold storage and the plan drawn
under it), the provider 3 to 4 (point swaps and parts). A file of the build
before reads, once stepped, as having released, pointed and split nothing,
and withdraws to cold storage without privacy.

A hub marks its refusal of a setup's payment whose spend is used up with the header `Licash-Spend: used` ([spec/08-opening.md](spec/08-opening.md)), which a wallet of a build before ignores: that wallet pays again on any refusal, as it did. A wallet since pays a hub again for a setup on that header alone. A hub of a build before sets none, so against it such a wallet makes no second payment: a holder whose payment bought a check that was had uploads again once the hub is upgraded. Upgrade the hub first. No store changes: the hub reads the payments it recorded as it wrote them, and the wallet finds its payments under the keys it made them with.

A hub reads whether a setup is paid for from the record of its spend (`setups/payments/<proposal>`), which the marker `setups/paid/<digest>` only names, and takes what it cannot read in `setups/` for unknown, not for absent ([hub.md](hub.md)). No store changes, and nothing in `setups/` is rewritten, deleted or checked again at upgrade: a setup whose files read answers as it did, but one. A marker left over a spend used up, by a hub of a build before that stopped as it used the payment up, counts for nothing: where it bought a second check, an upload short of its parts is told `unpaid`, and a transcript whole waits for the operator. A setup whose files do not read answers 503 for its status, an upload and a payment, where it was taken for an upload begun and dropped as idle; an `attempts` or `tests` emptied by hand stops its check or its test proof, where it counted as none.

A failing test of a contract above (a fixture, a stored layout, a quoted
field) is a break of a build in use: change the code, not the test, unless
the break is intended, said in the commit, and served both ways as above.

## Contract generations

Providers supporting `private-ptlc-v1` keep provider schema 4. Opening a provider upgrades an existing `provider_ptlcs` component from version 1 to 2 in one transaction. Existing tickets and signatures keep their legacy access rules. Existing hash swaps are unchanged. An absent component stays absent until the first PTLC is recorded. No rescan is needed. Version 2 adds payout authorization, a unique private deposit ephemeral key and a saved proof challenge. An interrupted signing exchange starts again with fresh nonces. Older binaries cannot service version 2. Drain outstanding swaps before any rollback and use a compatible backup.

On Mutinynet beta, new HTTP split quotes require `private-ptlc-v1`. Earlier quotes, tickets and payouts can finish on the original routes. Third-party point locks with three or more payment outputs now require a private payout capability. The earlier wallet generated at most two outputs per point lock.

A contract is played under the rules it opened under, as long as it lives:
its Base's form (`LICASH-BASE\x08`) and graph version (3), its graph id
(the rules `licash::recovery` gates by `*_FROM`), its statement program and
the chain program that one verifies, the setup its proofs verify under, and
the transactions Lichen's graph builds for it at the pinned revision. Those
together are its generation, named as
`base8-graph19-00bfbfef` (its Base's form, graph and program). Graph 19 is
program `00bfbfef` with chain program `51c88711`: the slim graph
(no reserve of the holder's, no default close deposit, π1 signed with
Winternitz, so a forced close is paid from her own coins on Bitcoin and
weighs less, [sp1.md](sp1.md#measured)) over value notes
([value-notes.md](value-notes.md)), whose claims name 64 items at most
(`licash::claim::MAX_ITEMS`; the statement's masks of the items it voids or
flags are 64 bits, and a response's disclosure has 128 slots).

Graph 20 is `base8-graph20-00856902`: program `00856902`
with the same chain program `51c88711`, the slim graph over value notes as
graph 19, and in addition spends of 64 outputs a branch
(`licash::recovery::WIDE_FROM`; 16 before) and locks of the terms of a
transaction (`licash::recovery::TX_LOCK_FROM`, [`Format::Tx`]). The program
`00bfbfef` is kept as `SIGNET_BEFORE`: a contract is proven with the program
its Base names, and a holder's opening of a quote of graph 19 names it. A hub
with live contracts of graph 19 keeps proving them with `00bfbfef`, and keeps
the gate closed (spends of 16 outputs at most, no transaction lock; the hub
opens more only while its quote and every live contract are of graph 20 or
later, `Hub::max_outputs`) until they end. Wallets open quotes of graph 19
and 20 alike. The chain program did not change: a build of its sources from
this commit gives another id, so the statement keeps the id of
`sp1/hp-guest/chain.id` and the chain program kept
([sp1.md](sp1.md#programs-kept)).

Rollout of graph 20, in the order of "Changing a generation": hubs and
providers of this build first (they read both, and prove graph 19 with
`00bfbfef`), install the new program (the hub's image holds every program
kept) before starting the hub; then the apps; a hub of this build quotes
graph 20, which an app of a build before refuses ("a quote it does not know"),
so a hub runs this build only once the apps it serves read graph 20.

Graph 21, which hubs quote, is `base8-graph21-00a4c02f`: program `00a4c02f`
with the same chain program `51c88711`, graph 20's rules, and in addition
point locks, paid by the scalar of a point (`licash::recovery::POINT_LOCKS_FROM`,
`Trust::point_locks`). Graph 20's program `00856902` joins `00bfbfef` in
`SIGNET_BEFORE`, and `Trust::program_for` names the program of the graph a
Base names: `00bfbfef` before 20, `00856902` for 20, `00a4c02f` from 21 on. A
hub with live contracts of graph 19 or 20 keeps proving them with their
programs. The chain program did not change: the point-lock change edits
`crates/licash/src/chain.rs`, which `chain-guest` links, so a build of it from
this commit gives another id, and the statement keeps the id of
`sp1/hp-guest/chain.id` ([sp1.md](sp1.md#programs-kept)).

Rollout of graph 21, as graph 20's: hubs and providers of this build first
(they read all three programs' contracts), install the new program before
starting the hub; then the apps; a hub of this build quotes graph 21, which an
app of a build before refuses, so a hub runs this build only once the apps it
serves read graph 21.

Graph 22 is `base8-graph22-00959fd8`. It adds signature locks and the two-slot signature disclosure under statement program `00959fd8` with chain program `51c88711`. The new fixture is frozen beside the earlier ones. Install the new program alongside all previous programs, upgrade hubs and providers, then upgrade wallets. Hubs quote graph 22 by default. Pending graph 21 openings can finish and existing contracts continue under their own programs. Signature locks are admitted at once, beside live graph 21 contracts: their holders can claim no signature lock funds on Bitcoin, and can claim again notes they spent into one, a loss the hub accepts on test networks. Wallet schema 14 adds empty tables for invoices, orders, acceptances, offers and notice cursors without replaying prior payments.

Graph 23 is `base8-graph23-00a51b69`, under statement program `00a51b69` with chain program `51c88711`. A lock of her own notes the hub never certified, which one other spend shares inputs with, is owed what its other inputs held less its refund fee, where graph 22 voids it whole; two such spends still void it. The statement also reads an exit's transactions only with minimal CompactSizes. The new fixture is frozen beside the earlier ones, and graph 22's program `00959fd8` joins `SIGNET_BEFORE`. Install the new program alongside all previous programs, upgrade hubs and providers, then upgrade wallets. Hubs quote graph 23 by default: an app of a build before refuses its quote, so a hub runs this build once the apps it serves read graph 23. Pending graph 22 openings finish at graph 22 and existing contracts continue under their own programs. A wallet of this build claims, in a recovery of a graph 23 contract, a lock it gave up on the hub's proof that an input was spent elsewhere, once expired at depth, for its other inputs, which it reserves to the lock in the claim; no schema change, and a lock given up by an earlier version with no input marked gone is claimed as before.

Graph 24 is `base8-graph24-00f6c4be`, under statement program `00f6c4be` with chain program `51c88711`. A lock of her own notes the hub never certified is owed only if the hold key of each of its inputs signed the claim, as every wallet's claim does: before it, one lock's refund could be owed in several contracts at once by claims signed falsely for its inputs. No wallet changes what it files, and there is no schema change. The new fixture is frozen beside the earlier ones, and graph 23's program `00a51b69` joins `SIGNET_BEFORE`. Install the new program alongside all previous programs, upgrade hubs and providers, then upgrade wallets. Hubs quote graph 24 by default: an app of a build before refuses its quote, so a hub runs this build once the apps it serves read graph 24. Pending graph 23 openings finish at graph 23, and existing contracts continue under their own programs and rules, exposed as before to such claims until they end: a loss the hub accepts on test networks.

Graph 26 is `base8-graph26-00f6c4be`: graph 24's rules and programs (statement `00f6c4be`, chain `51c88711`) on BLS12-381 in place of BN254. BLS12-381 contracts are experimental and not for production: SP1's Groth16 wrapper on BLS12-381 is an open pull request (succinctlabs/sp1#3086, pinned by commit in `sp1/host`), there is no public trusted setup for it yet, hubs accept graph 26 only with mock proofs (but in an experiment on regtest alone, `--contracts-experimental-bls12-381` given to both hub and holder, under the genuine programs and her own setup), and the modified garbling has had no external audit. BN254 contracts are unchanged. Hubs quote graph 24 as before ([hub.md](hub.md#contracts-on-bls12-381)). There is no graph 25. Graph 26 has no frozen fixture. What making it usable takes is in [sp1.md](sp1.md#from-experimental-to-usable).

The new curve has values of its own in what is sent and stored, and BN254 is written as before: the opening's wire version is 6 (5 is skipped, being no version), the holder's state format 13, or 14 under her own key (12 is skipped), the hub's row format 7 or 8; the holder's store row stays 3. An installation upgrading from the release before redoes nothing: its contracts and pending openings are read as they are, no store is stepped or migrated, and nothing is rescanned.

Do not go back to the release before while an opening of graph 26 is active: it reads neither its messages nor its state. An older wallet gives up one she has not signed, deleting the instances it kept for it, and keeps a signed one without defending it. An older hub refuses to start on a store holding a signed one, as stored by a later release; one not signed it neither counts in what it lends nor carries on, and keeps its deposit reserved until it gives the opening up as idle.

Value notes are a reset: graphs 16 to 18 (programs `006df8db` and
`002cc80c`) are played by the build before, and their fixtures are retired
here. Graph 19, the first generation of value notes, is frozen in
`crates/licash-contract/tests/generations/base8-graph19-00bfbfef`, graph
20 in `base8-graph20-00856902` and graph 21 in `base8-graph21-00a4c02f`;
`crates/licash-contract/tests/generations.rs` says how to write the next.

Every build plays (pays, closes, recovers from, disputes and proves) every
generation a build since value notes opened contracts of while any such contract
may live. A generation retires only once the last build opening it is
replaced on every network and the longest contract a hub lets open
(`--contracts-max-blocks`, 52,560 blocks unless set) and its dispute
windows have passed since. A contract of a retired generation still alive
is played by a build from before it retired (its `sha-<commit>` image),
and a hub refuses to start on one it cannot read
([hub.md](hub.md#upgrading)).

Each generation opened since value notes has frozen fixtures, written once from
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
- **A limit a program reads** (a body's length, outputs of a branch):
  a `*_FROM` gate, as above, with the limit of the ids before kept as a
  named constant (`WIDE_FROM`: 64 outputs a branch, 16 before,
  `LEGACY_MAX_OUTPUTS`). A hub takes more than the old limit only while no
  contract of an earlier id lives and its quote is of the new
  (`Hub::max_outputs`, advertised in `Info::max_outputs`, absent meaning
  16): a spend of more could not be cited against a claim of its notes.
- **A statement program:** built and kept as `sp1/programs/<id>.elf`, named
  `SIGNET` in `apps/contracts`, the one before moved to `SIGNET_BEFORE`,
  its fixture ([sp1.md](sp1.md#programs-kept)). Every hub installs every
  program kept before it starts: the hub's image holds them. `Trust`
  names each while several programs live (`Trust::program_for`: the program of
  the graph a Base names), and the hub's prover chooses by the contract.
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
