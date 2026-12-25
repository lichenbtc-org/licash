# SP1 programs reference

- `hp-guest/`: the Hub's statement (`licash_hp::check`): the claim the
  holder's publication carries is owed at most the Hub's response `b′`. It
  commits Lichen's 68-byte journal `c ‖ H("licash/hp/word" ‖ Base digest)
  ‖ H(O_D ‖ checkpoint ‖ W)`, fixed when the contract opens, so the holder
  garbles for it before anyone proves. Its public values are that journal,
  and the Groth16 proof binds their SHA-256.
- `chain-guest/`: the chain program (`licash_chain::extend`): one batch of
  the hub's header chain, which verifies the proof of the batch before it.
  The statement of a contract of graph id 11 on reads Bitcoin through a
  proof of it, not through every header ([The header chain](#the-header-chain)).
- `host/`: `licash-sp1`, which executes and proves them. Every command also
  runs `licash_hp::check` (or `licash_chain::extend`) natively and fails when
  the guest disagrees with it.

Each is a workspace of its own. The guest reads the exit with
`crates/licash-statement` (what Bitcoin shows of it on Lichen's hub-proves
graph), a path dependency as `crates/licash-hp` and `crates/licash-chain` are.
The guests check signatures and multiply points with SP1's secp256k1
precompiles (`crates/licash/src/ec.rs`) and hash with its SHA-256 one.

## Prerequisites

Docker, for the guests: `sp1/build-guest.sh` builds them in SP1 6.10.0's
image, pinned by its digest, with its `succinct` toolchain, offline, from
the commit's sources alone (not the checkout's changes), so that the same
commit builds the same programs on any machine.

For the host: Rust (stable), `protoc` with Google's well-known protos
(Debian's `protobuf-compiler` and `libprotobuf-dev`), clang with libclang
(bindgen), and Go (gnark's Groth16 prover, linked in).

## Build

```sh
sp1/build-guest.sh chain   # sp1/guests/chain.{elf,id}
sp1/build-guest.sh hp      # sp1/guests/hp.{elf,id}
cargo build --release --manifest-path sp1/host/Cargo.toml                   # the CPU alone
cargo build --release --manifest-path sp1/host/Cargo.toml --features cuda   # and the GPU
```

The statement is built with the chain program's id, kept in
`sp1/hp-guest/chain.id`: build `chain` first, and `build-guest.sh chain`
fails unless the program it builds is that one (a new chain is a new id
there, and a new statement; `LICASH_CHAIN_ID_UPDATE=1` takes it).

A statement program's id is its verifying key's hash as SP1's Groth16
proofs bind it (`vk.bytes32()`, the contract's `Recipe::program`); the chain
program's is its verifying key's eight words, each little-endian
(`vk.hash_u32()`, as the chain's journal names it and the statement's
`verify_sp1_proof` takes it). `licash-sp1 vkey <elf>` prints both.

## Programs kept

Contracts open under the program `apps/contracts` names (`SIGNET` in
`apps/contracts/src/lib.rs`), which verifies proofs of the chain program it
names (`CHAIN`, also kept here, and the id in `sp1/hp-guest/chain.id`). Each
is kept in `sp1/programs/` as `<id>.elf`: a contract opened under one is
proven with it alone, so none is removed while its contracts are played. A
hub's prover lacking one responds to no contested claim of its contracts
(and alerts), so install every program before starting an upgraded hub.

| Network | Program | Id |
|---|---|---|
| signet | `chain` (the chain program the statements of graph id 11 on verify proofs of) | `51c887113f7e70209542e502ab5a780e93517422e65d7a46ebde4f4476e0b51d` |
| signet | `hp` (the Hub's statement), value notes (graph id 19, Base `\x08`), in `SIGNET_BEFORE` (`SIGNET_GRAPH_19`) | `00bfbfeff03201b7ef6a3af651b73b58de7f138b6e9c3bbf4234e4bf1968bb5a` |
| signet | `hp`, spends of 64 outputs a branch and transaction locks (graph id 20), in `SIGNET_BEFORE` (`SIGNET_GRAPH_20`) | `008569027fa35b1ef3e1153371b470b35df11ab9d0ec2073b48086c1e6234854` |
| signet | `hp`, point locks (graph id 21), in `SIGNET_BEFORE` (`SIGNET_GRAPH_21`) | `00a4c02f89eb761676603b3767ac50b7c65cd503b7c9c2077ad2a23f44828324` |
| signet | `hp`, signature locks (graph id 22), in `SIGNET_BEFORE` (`SIGNET_GRAPH_22`) | `00959fd81f8585437868783b726f684b2751d1703cf773a2facff59a938adad8` |
| signet | `hp`, partial recovery of a lock of her own notes and minimal CompactSizes (graph id 23), in `SIGNET_BEFORE` (`SIGNET_GRAPH_23`) | `00a51b6997b1c83ef38f4183053d494663a65e68ac12bf287ea1c25887ab1a30` |
| signet | `hp`, a lock of her own notes counted only if its inputs signed the claim (graph id 24 and on), `SIGNET` | `00f6c4be28cf82dc4d7ef7c9cd3005d331277046b4a693b142a05f633a5d0554` |

Value notes ([value-notes.md](value-notes.md)) are a reset, as the move to SP1
was: no contract opened before is read or proven by this release, so
the programs of the contracts before them (`hp`
`002cc80c…` and `006df8db…`, `chain` `5003bc6e…`) are no longer kept here.
They are played by the release before, whose hub image holds them, until
those contracts end ([Upgrading](hub.md#upgrading)); a hub of this release
refuses to start on a store holding one.

Graph 20 is the first change of the statement program since: `00bfbfef…`
moved to `SIGNET_BEFORE`, and `SIGNET` was `00856902…`. A contract is proven
with the program its Base names, so a hub with live contracts of graph 19
keeps proving them with `00bfbfef…`, and a holder's opening names the program
of its quote's graph (`Trust::program_for`). Both read the same chain
program, `51c88711…`: the sources of `chain-guest` did not change since it
was built, and a build of it from this commit gives another id
(`1bb02c0a…`, as `crates/licash` changed), which is why the statement keeps
the id in `sp1/hp-guest/chain.id` and `build-guest.sh chain` is not run to
update it. `00856902…` was built by `sp1/build-guest.sh hp` from commit `a6b5b99e`
(the guest's sources are those of every commit since it, which the
commit that names the program leaves as they are), twice, to the same ELF.

Graph 21 (point locks, [`licash::recovery::POINT_LOCKS_FROM`]) is the next:
`00856902…` moved to `SIGNET_BEFORE` beside `00bfbfef…`, and `SIGNET` is
`00a4c02f…`. `Trust::program_for` names `00bfbfef…` for the graphs before 20,
`00856902…` for 20, and `00a4c02f…` from 21 on. The chain program is that of
`sp1/hp-guest/chain.id` still, `51c88711…`: the point-lock change edits
`crates/licash/src/chain.rs` (an activation reveals the scalar of a point),
which `chain-guest` links but does not read (it uses `Checkpoint` and
`sha256d` alone), so `build-guest.sh chain` is not
run, as above, and the program kept is the one the statement verifies.
`00a4c02f…` was built by `sp1/build-guest.sh hp` from commit `fd98f23c` (the
last that edits the statement's sources, `crates/licash` and
`crates/licash-hp`; the guest's sources are those of every commit since it,
which the commit that names the program leaves as they are), twice, to the
same ELF (`2456c3e1…`). It reads the lock of her own notes the hub never
certified as a point lock too (`licash::claim::OwnTerms`), which a hash
lock's source tag 1 keeps its bytes beside.

Graph 22 (signature locks, [`licash::recovery::SIGNATURE_LOCKS_FROM`]) is the
next: `00a4c02f…` moved to `SIGNET_BEFORE` beside `00856902…` and
`00bfbfef…`, and `SIGNET` is `00959fd8…`. `Trust::program_for` names
`00bfbfef…` for the graphs before 20, `00856902…` for 20, `00a4c02f…` for 21,
and `00959fd8…` from 22 on (`Trust::before_signatures` holds the one of 21).
A holder refuses a quote of graph 22 under a program that does not read
signature locks (`Trust::signature_locks`), and a hub quotes it only under
one that does. The chain program is that of `sp1/hp-guest/chain.id` still,
`51c88711…`. `00959fd8…` was built by `sp1/build-guest.sh hp` from commit
`4fb9ad99`, which adds the dedicated `signature_key` and `acceptance_digest`
helpers the statement reads a recipient's signature through. The contracts of
graphs 19 to 21 keep their programs and fixtures: persisted contexts bound to
a Base keep the program it names.

Graph 23 (the partial recovery of a lock of her own notes,
[`licash::recovery::PARTIAL_OWN_FROM`], and minimal CompactSizes,
[`licash::recovery::MINIMAL_SIZES_FROM`]) is the next: `00959fd8…` moved to
`SIGNET_BEFORE` (`SIGNET_GRAPH_22`), and `SIGNET` is `00a51b69…`.
`Trust::program_for` names `00959fd8…` for 22 and `00a51b69…` from 23 on
(`Trust::before_partial` holds the one of 22). A holder refuses a quote of
graph 23 under a program that does not value such a lock
(`Trust::partial_own`). The chain program is that of `sp1/hp-guest/chain.id`
still, `51c88711…` (a build of it from this commit gives `3f80c35e…`, as
`crates/licash` changed, and is not used). `00a51b69…` was built by
`sp1/build-guest.sh hp` from commit `abf5befa`, twice, to the same ELF
(`5dbd58da…`).

Graph 24 (a lock of her own notes counted only if the hold key of each of
its inputs signed the claim, [`licash::recovery::SIGNED_INPUTS_FROM`]) is the
next: `00a51b69…` moved to `SIGNET_BEFORE` (`SIGNET_GRAPH_23`), and `SIGNET`
is `00f6c4be…`. `Trust::program_for` names `00a51b69…` for 23 and `00f6c4be…` from
24 on (`Trust::before_signed_inputs` holds the one of 23). A holder refuses a
quote of graph 24 under a program that does not ask it
(`Trust::signed_inputs`). The chain program is that of
`sp1/hp-guest/chain.id` still, `51c88711…`. `00f6c4be…` was built by
`sp1/build-guest.sh hp` from commit `584e1c43`, twice, to the same ELF
(`2bf97fee…`).

Mutinynet's contracts open under the same programs: the statement reads
the profile of the checkpoint it is given, the Base's digest binds it, and a
proof for one network is none for the other.

Signet's are a trial, and the programs check signet's headers by their work
alone, not by the network's signature of each block: headers that fool them
cost little to make.

The chain program is built from the commit that pinned it, not from the
newest: any edit to `crates/licash`, even one the chain never reads, builds it
to another id (it links that crate), and a hub keeps one chain. A build of it
from a later commit fails `build-guest.sh`'s check against
`sp1/hp-guest/chain.id` for this reason: that id is not to be updated for it,
and the file kept is the one to use.

To name new ones, build them from a commit, rebuild them in another checkout
to see the same ids, copy each `sp1/guests/<name>.elf` to
`sp1/programs/<id>.elf`, and name them in `apps/contracts`, moving the
programs named before to `SIGNET_BEFORE` for the contracts opened under them
(none at a reset whose build reads no earlier Base, as value notes). Formatting a guest's
source moves the lines its panics name, which are in its ELF: a new id.

A change of the format of notes, spends, Bases or the statement's input
without a new program fails `sp1/host`'s tests: they execute the pinned
`SIGNET` program on `sp1/host/bench.bin`, which must be as this library
writes it (export it again), and on each input the statement's tests export
from this checkout (`export_inputs`, `export_worst_inputs`, `export_txlock_inputs`, built by a
nested `cargo test` of `regtest/`), and fail if it decides one otherwise
than the library.

## Execute and prove

Export statement inputs (`licash_hp::HubInput::to_bytes`) from the
statement's tests, and the chain in two batches with the answered claim on
it (`licash_chain::Batch::to_bytes`):

```sh
LICASH_HP_INPUTS=$PWD/tmp/hp-inputs cargo test --release \
  --manifest-path regtest/Cargo.toml -p licash-hp --test statement -- export_
```

Then execute (public values and gas) or prove, to `<work-dir>/proof.json`:
the program's id (`image_id`), the journal and the 256-byte Groth16 seal (384 bytes on [BLS12-381](#bls12-381)),
verified before it is written. A proof stopped is made again whole:

```sh
licash=sp1/host/target/release/licash-sp1
$licash hp-exec tmp/hp-inputs/answered.bin
$licash hp-prove tmp/hp-inputs/answered.bin tmp/answered
$licash chain-prove tmp/hp-inputs/batch-1.bin tmp/chain-1 sp1/guests/chain.elf
$licash chain-prove tmp/hp-inputs/batch-2.bin tmp/chain-2 sp1/guests/chain.elf \
  --assume tmp/chain-1/receipt
$licash hp-prove tmp/hp-inputs/answered-chained.bin tmp/dispute sp1/guests/hp.elf \
  --assume tmp/chain-2/receipt
$licash probe
$licash bench tmp/bench.json
```

A chained statement (graph id 11 on) and every batch but the first verify a
compressed proof of the chain program, which each command takes with
`--assume <receipt>`, as `chain-prove` leaves it in `<work-dir>/receipt`.

`probe` prints what the machine proves with (`cuda` or `cpu`, the programs
installed, its memory) and what it lacks, and with a program (`probe
<program>`, as the hub runs it) whether that program proves `bench.bin` as
this build's library does. `hp-reads <base.bin> [program]` executes a
program on an input of a Base (an exit of nothing, no evidence), and fails
if it can't read it, as the hub checks each opening's. `bench` proves the
answered input and prints the seconds a unit of 2^22 gas takes and those of
the rest (the shrink and the Groth16 wrap, which do not grow with the gas),
as the hub plans its proofs on.

A program is a path, or an id installed in `$LICASH_SP1_SHARE/programs/<id>.elf`
(by default `../share/licash-sp1` beside the binary). The share holds too:

- `groth16/v6.1.0/`: SP1's public Groth16 setup, as its SDK downloads it
  (`https://sp1-circuits.s3-us-east-2.amazonaws.com/v6.1.0-groth16.tar.gz`,
  6.2 GB) with a `.complete` marker. Its verifying key must be the one SP1's
  verifier holds, which every contract's proof is checked against
  (`SP1_GROTH16_CIRCUIT_PATH` names another directory).
- `.sp1/bin/sp1-gpu-server`: SP1 6.10.0's GPU server, which the CUDA build
  starts (any other is refused by its sha256, and none is downloaded). It
  links `libcudart.so.12` and needs an NVIDIA driver of CUDA 12.8 or newer.
  SP1 has released none that proves on [BLS12-381](#bls12-381): that build, for development only, takes one built from the `sp1-gpu` sources of SP1's pull request, whose sha256 it is given when built (`LICASH_SP1_BLS12_381_GPU_SERVER_SHA256`, 64 lowercase hex characters, as `sha256sum` prints it) and refuses any other. Such a server reports the release's version, so only the hash tells them apart. `sp1/build-gpu-server-bls12-381.sh` builds one, with no GPU, and leaves beside it the `libcudart.so.12` it links; two builds of the same sources differ (in the kernels NVIDIA's compiler makes), so the hash is of one build. Built without the variable, the host takes no server (`LICASH_SP1_DEVICE=cpu` proves on the CPU).
- `bench.bin`: the benchmark's input.

The hub's image (apps/hub/Dockerfile) installs all of it: its prover proves
with no network. `LICASH_SP1_DEVICE=cpu` keeps a CUDA build off the GPU.
SP1's executor maps its runs in `/dev/shm`: the benchmark's crashes in a
container's default 64 MB (and in 128 MB), and `probe` wants 1 GB
(`--shm-size 2g`, Compose's `shm_size`).

A proof takes 48 GB of memory or more on the CPU: below 100 GB the prover
runs one worker of each of SP1's kinds, which halves its memory and takes
half again as long. With `LICASH_SP1_WITH_PARENT` set, as the hub sets it,
the prover and the GPU server it starts are killed when the process that ran
it ends.

## Setup trust

Groth16 needs a setup whose secret randomness must stay unknown: whoever
knew it could forge a proof the contract accepts, and cut a holder's payout
without her key. The STARK layers have no secret setup, and BABE's part is
agreed by wallet and hub when opening the contract. Contracts commit to the
setup they trust (`Recipe::setup`): SP1's public one for its Groth16
circuit v6.1.0, which relies on at least one honest, erasing contributor in
each phase of its ceremony. Verify its transcripts and the verifying key
against the one the contract commits to; erasure cannot be shown.

### A setup of her own

A holder who trusts no ceremony makes a setup of SP1's circuit of her own,
on a machine larger than a phone (about an hour, 24 GB of memory or more,
below), and opens
her contracts under it: none but she knew its randomness, so none but she
could forge a proof under it. `licash-setup` (sp1/setup, Go, on the gnark
fork SP1 links) makes it, one contribution to each phase and a constant
beacon (`licash/setup/v1`), and checks it:

```sh
cd sp1/setup && ./prepare.sh && go build -o licash-setup .
./licash-setup make <v6.1.0>/groth16_circuit.bin mine   # phase1.bin, phase2.bin, groth16_vk.bin
licash-wallet contract setup upload <hub> mine   # pays the hub for the check, then uploads
licash-wallet contract setup status <hub> mine
licash-wallet contract open <hub> --setup mine ...
```

Its transcript is 3.2 GB for Phase 1 and 1.04 GB for Phase 2, uploaded
to the hub, which derives the proving key from it itself. A transcript that
verifies is an honest setup for its circuit, whatever its holder knows of
it: its keys prove every statement the circuit holds, so she cannot craft
one under which the hub cannot prove. The hub still checks every step
before it opens a contract under it: each part's exact size before reading
it; the whole transcript verified, its points in their subgroups, by
`licash-setup verify` in a process of its own, its memory and time bounded
(`LICASH_SETUP_MEMORY_GB`, 64, three quarters of it its `GOMEMLIMIT`;
`LICASH_SETUP_HOURS`, 12; a value that is not a whole number is the
default, warned of); its verifying key read as Lichen reads it and
the one she names; then a proof of the benchmark's statement by its own
prover under the installed keys, verified under her key. Only then is it
ready.

Measured on a rented machine of 32 threads (Ryzen 9 7950X3D, 157 GB, an
RTX 3090, Ubuntu 24.04), December 2026: as fast as memory lets it, and with
Go held to 8 GB (`GOMEMLIMIT=8GiB`), the least its live heap needs. Each
step ran alone under `/usr/bin/time -v`, the proofs with the network
refused, of `bench.bin` by program `006df8db…` under the keys `verify`
installed. The binaries were built at commit `041e9639` (`sp1/setup` tree
`ea04cbf7`, `sp1/host` tree `a6240a7d`), of circuit v6.1.0
(`groth16_circuit.bin` SHA-256 `d6a66be2…`, 15 972 262 constraints):
`git log --oneline 041e9639.. -- sp1/setup sp1/host` lists what has
changed since. `38a58006`, which computes Phase
2's Lagrange basis in parallel, was not measured: `make` and `verify` are
likely faster now.

| | Time | Peak RSS | Disk |
|---|---|---|---|
| `make` (holder) | 58 min | 46.6 GB | 4.3 GB |
| `make`, `GOMEMLIMIT=8GiB` | 85 min | 24.3 GB | 4.3 GB |
| `verify` (hub) | 67 min | 49.4 GB | 10.1 GB with the transcript |
| `verify`, `GOMEMLIMIT=8GiB` | 92 min | 26.4 GB | 10.1 GB with the transcript |
| test proof, GPU (RTX 3090) | 64 to 68 s | | |
| test proof, CPU | 14 min | 98.5 GB | |

Phase 2's initialization is most of either (45 min of `make`, its
verification 47 min of `verify`); reading `phase1.bin` alone takes `verify`
15 min. The GPU does nothing for `make` or `verify`. Held to less memory,
Go collects more and takes longer, but needs about 25 GB whatever: a
holder with less than 64 GB sets `GOMEMLIMIT` (8GiB as measured) on a
machine of 32 GB at least; a hub's `LICASH_SETUP_MEMORY_GB` should stay 40
or more (its `GOMEMLIMIT` then 30 GB, and the address space Go reserves is
more than it holds; not tried below 64). The hub keeps the proving key (5.9 GB) and verifying key (492 B) of
each setup ready; the CPU prover takes what memory it finds (48 GB at least,
see [hub.md](hub.md)). Both keys derived matched the holder's byte for byte.

The hub takes a setup only once it is paid for: a spend of her notes to herself whose public fee is the hub's fee for her own setup besides the fee the spend itself owes, which `contract setup upload` makes and posts first. One spend pays one setup, and one payment buys one verdict: a transcript the check refuses uses it up, so a holder who uploads garbage pays again for each try. `contract setup upload` pays a hub again only once that hub says that her payment there is used up (the header `Licash-Spend: used` on its refusal, [spec/08-opening.md](spec/08-opening.md)), and makes two payments at most for a setup, whatever the hubs: a payment the hub refuses otherwise, or that something else answers for, it keeps and posts again at the next upload. Her contract commits to her key (`Open.setup`, LCOS 11);
its proofs are checked under it, never under SP1's public key. Contracts
paid for with notes open under SP1's public setup only.

All of this section is of BN254. For a setup on BLS12-381, which no contract opens under yet, see [A setup of one's own on BLS12-381](#a-setup-of-ones-own-on-bls12-381).

Residual risk: the gnark fork is unaudited. A check of a transcript takes
the hub over an hour of a large machine, which every check is paid for in
advance: the fee, not a coin held, bounds it.

## BLS12-381

BLS12-381 contracts are experimental and not for production: SP1's Groth16 wrapper on BLS12-381 is an open pull request (succinctlabs/sp1#3086, pinned by commit in `sp1/host`), there is no public trusted setup for it yet, hubs accept graph 26 only with mock proofs (but in an experiment on regtest alone, `--contracts-experimental-bls12-381` given to both hub and holder, under the genuine programs and her own setup), and the modified garbling has had no external audit. BN254 contracts are unchanged.

A contract of graph id 26 is one of graph 24 on BLS12-381 ([the specification](spec/07-contract.md)): the same guest programs, under the same ids, wrapped in Groth16 over BLS12-381 ([proof and setup](spec/11-statement.md#proof-and-setup)). Executing and the chain's compressed proofs are the same on both curves.

### Two builds

The host is built once for each curve, each build with one SDK (`--features cuda` for the GPU, as above):

```sh
cargo build --release --manifest-path sp1/host/Cargo.toml    # licash-sp1: SP1 6.10.0, BN254
cargo build --release --manifest-path sp1/host/Cargo.toml \
  --no-default-features --features prove-bls12-381           # licash-sp1-bls12-381
```

Each proves Groth16 on its curve alone and refuses the other by name; both install, check and seal setups of both. `setup-install`, `hp-prove`, `setup-test`, `probe` and `bench` take `--suite bn254` or `--suite bls12-381`, BN254 without it in either build. `chain-prove` and `chain-verify` are the same in both: a compressed proof has no curve, and either SDK takes the other's (`sp1/host/tests/chain.rs`, on the receipts in `sp1/host/fixtures`). On BLS12-381 only a setup of one's own (`--setup`) proves: `probe --suite bls12-381` reports that there is no public setup, and `bench`, which proves under the public one, is refused. The hub's image holds `licash-sp1` alone.

For tests and experiments alone, `LICASH_SP1_BLS12_381_BENCH_SETUP` names a setup installed by `setup-install` that `probe --suite bls12-381` and `bench --suite bls12-381` take in place of the public one, so that a hub's prover of BLS12-381 can be ready ([hub.md](hub.md#her-own-setup-on-bls12-381)). `probe` checks it as `setup-install` laid it out and names it in its report's `bench_setup`; `hp-prove` and `setup-test` never take it, a contract's proof being made under its own setup alone, and the BN254 build ignores it. Set to a setup not yet installed, `probe` reports it missing until it is.

### A setup of one's own on BLS12-381

`licash-setup-bls12-381` (`sp1/setup-bls12-381`, Go, on the gnark the pull request's FFI links, patched as `gnark.patch` says) is [`licash-setup`](#a-setup-of-her-own) on this curve. It takes the circuit whose SHA-256 it pins, which is the development circuit the pull request's SDK builds, not a released one:

```sh
cd sp1/setup-bls12-381 && ./prepare.sh && go build -o licash-setup-bls12-381 .
./licash-setup-bls12-381 make <groth16_circuit.bin> mine
./licash-setup-bls12-381 verify <groth16_circuit.bin> mine checked
licash-sp1-bls12-381 setup-install checked setup <circuit-dir> --suite bls12-381
licash-sp1-bls12-381 setup-test <work-dir> --setup setup --suite bls12-381
```

A hub configured for it takes such a setup at routes of its own ([hub.md](hub.md#her-own-setup-on-bls12-381)), checks it, installs its keys and proves a test statement under them, but no contract opens under it. `licash-wallet contract setup upload <hub> <dir> --suite bls12-381` pays for its check and uploads it ([wallet-cli.md](wallet-cli.md)), to a hub whose info says it takes them.

Measured at full size in December 2026, on a rented machine of 128 threads (EPYC 7B12, 125 GiB, no GPU), each step alone under `time -v`, with the binaries of commit `c43cde61` (`sp1/setup-bls12-381` tree `b40fe75e`, `sp1/host` tree `b8a231e5`) on the development circuit (15 973 406 constraints, domain 2^24). Go's collector was left lazy (`GOMEMLIMIT` at the machine's free memory less 8 GiB), so `make` and `verify` took what a large machine gives, not the least they need:

| | Time | Peak RSS | Disk |
|---|---|---|---|
| `make` (holder) | 53 min 36 s | 60.4 GiB | 6.4 GB: `phase1.bin` 4.83 GB, `phase2.bin` 1.56 GB |
| `make`, `GOMEMLIMIT=12GiB` | 2 h 27 min 55 s | 33.9 GiB | |
| `verify` (hub), reading Phase 1 on one core, as it did | 2 h 40 min 55 s | 69.1 GiB | 15.2 GB with the transcript: the proving key is 8.78 GB |
| `verify`, reading Phase 1 on all cores, as it does | 52 min 9 s | 70.7 GiB | |
| `verify`, as a hub bounds it by default (`LICASH_SETUP_MEMORY_GB` 64) | out of memory after 41 min 31 s | 47.9 GiB | |
| `verify`, as a hub bounds it with `LICASH_SETUP_MEMORY_GB=96` | 52 min 5 s | 67.2 GiB | |
| test proof, CPU, one worker of each of SP1's kinds | 12 min 6 s | 46.2 GiB | |
| test proof, CPU, SP1's default workers | 7 min 40 s | 106.7 GiB | |

Of `make`, Phase 2's initialization is 43 min 20 s and Phase 1 under 8 min (contributed in 3 min 45 s, sealed in 3 min 44 s). Of `verify`, Phase 2's verification is 44 min 35 s and Phase 1's 4 min 19 s. Reading `phase1.bin` was 1 h 50 min 37 s of one core, gnark decoding its 83.9 million points one at a time: it is 2 min 13 s since `gnark.patch` reads them in chunks decoded on all cores, each point by the same call with the same checks (commit `c855a389`; `sp1/setup`, of BN254, still reads them one at a time). Both derive the same keys from that transcript, and the verifying key is `make`'s byte for byte. The test proof is of `bench.bin` by program `00f6c4be…` under the installed keys; each 384-byte seal verifies under that key with Lichen's verifier, as a contract's statement checks it (`Kind::Sp1Own`), besides the prover's own check. The same statement under the same keys on a GPU is in [Measured on BLS12-381](#measured-on-bls12-381).

A hub bounds the address space of its check and tells Go three quarters of it ([A setup of her own](#a-setup-of-her-own)). Bounded as by the default `LICASH_SETUP_MEMORY_GB` of 64 (`ulimit -v`, `GOMEMLIMIT=49152MiB`), `verify` died in Phase 2's verification, Go out of memory with 61.8 GiB mapped: a hub so configured cuts the check short twice, then refuses the setup and deletes its transcript. Bounded as by 96 it passed, no slower than unbounded, and derived the same keys. So a hub that takes setups on BLS12-381 bounds each check, of either curve, by 96 unless told, and does not start told less, or a value that is not a whole number ([hub.md](hub.md#her-own-setup-on-bls12-381)): it needs a machine with that much memory to spare. Nothing between 64 and 96 was tried, nor a machine of fewer threads: 96 is the least bound known to pass, not the least that does.

A holder's `make` needs less than it took. Told `GOMEMLIMIT=12GiB` on the same machine, it held 33.9 GiB all the same, a limit Go exceeds rather than fail, and took 2.8 times as long, Go collecting throughout (Phase 2's initialization 1 h 56 min 28 s, Phase 1 unchanged). So a holder with less than 64 GiB sets `GOMEMLIMIT` (12GiB as measured) on a machine of 48 GiB at least: one of 32 GiB has less than `make` holds. No other limit was tried, nor a machine of fewer threads, and that transcript was not checked.

Those keys are one party's, made on a rented machine: never for production.

### Measured on BLS12-381

Proving, December 2026: the benchmark's statement (`setup-test`: `bench.bin` by program `00f6c4be…`, 12 shards) end to end through `licash-sp1-bls12-381`, on a rented machine with an RTX 3090 (24 576 MiB; Ryzen 9 5950X, 32 threads, 62.7 GiB; NVIDIA driver 580.126.09; in the hub's prover image, for its Debian alone). The host is of commit `57910d51` (`sp1/host` tree `ccfa2a52`), built with `--features prove-bls12-381,cuda`; the GPU server is the one `sp1/build-gpu-server-bls12-381.sh` builds from SP1's pull request, unpatched (sha256 `a5c0ffbf…d77b`); nothing was downloaded. Each proof ran alone under `time -v`, the GPU's memory sampled twice a second with `nvidia-smi`. BN254 beside it is that image's own installation (SP1 6.10.0, its released GPU server, the public setup) proving the same statement on the same machine. The setup of one's own is the full-size one [made and checked above](#a-setup-of-ones-own-on-bls12-381); the development keys are those the pull request's SDK makes. Neither is for production.

| | BLS12-381, a setup of one's own | BLS12-381, development keys | BN254, the public setup |
|---|---|---|---|
| GPU, the whole command (three runs) | 17.8 s | 17.9 to 18.0 s | 63.9 to 71.2 s |
| GPU, the proof as the host times it | 15.2 s | 15.2 to 15.4 s | 53.7 to 60.8 s |
| GPU memory, peak | 20 800 MiB | 20 768 MiB | 20 974 MiB |
| the machine's memory while on the GPU, peak | 10.7 GiB | 10.4 GiB | 31.9 GiB |
| CPU (`LICASH_SP1_DEVICE=cpu`), one worker of each kind | 10 min 42 s, 40.9 GiB | 11 min 9 s, 41.4 GiB | 12 min 4 s, 41.9 GiB |

When each stage ended on the GPU, in seconds from the request, by the server's log of one run:

| | BLS12-381 | BN254 |
|---|---|---|
| the core proofs of the 12 shards | 6.7 | 11.9 |
| one compressed proof | 7.0 | 12.4 |
| shrunk and wrapped | 8.9 | 18.6 |
| Groth16 proven, verified and exported | 15.0 | 58.0 |

The pull request's server proves Groth16 on the GPU (6 s), where SP1 6.10.0's proves it on the CPU (39 s, of which gnark's proving is 14 s and reading the circuit 17 s). That, not the curve, is the difference: on the CPU the two curves take about as long. A 24 GB card suffices for this statement, the only one measured, with 3.7 GiB to spare (the server refuses a card of under 20 GiB); longer statements make more shards of the same size, so should need no more, which was not measured.

Every GPU run of the tables, of both curves, preloaded a library that waits longer for the server's socket than SP1's client does (a second): it waited 0.15 to 0.25 s each time. Run again without it on the same machine, under the setup of one's own, the host proved in 17.7 to 17.9 s (three runs), and so did a host pinned to a server `sp1/build-gpu-server-bls12-381.sh` built from scratch (sha256 `92fbf664…5c1f`, three runs). All sixteen BLS12-381 proofs of that machine, and the two of the machine without a GPU, verify under their keys with Lichen's verifier as a contract's statement checks them, and none does under the other key or with a bit of its seal, journal or program id changed.

Not measured on BLS12-381: the statements of [Measured](#measured) other than the benchmark's and the claims [through a hub](#through-a-hub-on-regtest) (on the CPU alone), the header chain on a GPU, and a card other than the RTX 3090. A batch of the header chain took 1.5 to 2.7 min on the CPU of a 30 GiB machine under a 14 GiB cap with swap, an upper bound.

On Bitcoin and between the parties, on regtest with mainnet's counts (78 instances made, 10 kept, 68 opened). Transaction sizes vary by a few vB from run to run, and the hub's answer by the leaf it takes:

| | BN254 | BLS12-381 |
|---|---|---|
| SP1's proof, bytes | 356 | 484 |
| Groth16 seal, bytes | 256 | 384 |
| verifying key, bytes | 492 | 732 |
| π2 and π3, off chain, bytes | 96 | 144 |
| π1 signed, bits a coordinate | 254 | 381 |
| π1's Winternitz chains | 131 | 195 |
| `assert`, vB | 3 368 | 4 941 |
| `challenge_assert`, vB (WU) | 17 037 (68 146) | 25 418 (101 671) |
| `respond`, vB | 491 | 491 |
| the hub's answer to a challenge, vB | 615 | 623 |
| a garbled instance, bytes | 25 024 328 | 65 644 392 |
| an instance upload as sent, bytes (the hub takes 67 108 864) | 25 024 379 | 65 644 443 |
| the ten kept instances of a contract on the hub's disk | 250 MB | 656 MB |
| garbling 78 instances (12 cores, release build, light other load) | 20 to 21 s | 18 s |

Both `challenge_assert`s are standard: Bitcoin Core 32.1 relays them with `-acceptnonstdtxn=0`.

Constants that follow the curve: the coin of the fee child of `challenge_assert` is sized for 21 000 vB and 20 000 sat on BN254, 26 000 vB and 25 000 sat on BLS12-381 (`apps/contracts/src/holder/recovery.rs`); the hub gives an instance upload 30 minutes on BN254 and 45 on BLS12-381 (`instance_time`, `apps/contracts/src/hub.rs`), and the holder's transport allows 2 123 s for 65.6 MB. The least hub reserve of the slim graph is 25 533 sat on graph 24 and 35 487 on graph 26; the 60 000 sat a mainnet quote reserves covers both.

#### Through a hub, on regtest

December 2026, the experiment on regtest ([hub.md](hub.md#her-own-setup-on-bls12-381)) end to end with genuine proofs: `apps/hub/tests/experimental_bls12_381.rs` with `LICASH_TEST_GENUINE=1`, its hub in the test's process, on a rented machine of 128 threads (EPYC 7B12, 125 GiB, no GPU; in the hub's prover image, for its Debian and BN254's public setup), with the binaries of commit `fd8ad002` (`sp1/host` tree `9d702b92`, `sp1/setup-bls12-381` tree `47780442`, Lichen `466eb1c8`), on the development circuit. Her setup was made there, uploaded to the hub through its routes, checked, installed and tested by it; the hub's prover of BLS12-381 was benchmarked under it (`LICASH_SP1_BLS12_381_BENCH_SETUP`, [Two builds](#two-builds)), and two contracts of graph 26 opened under it were each claimed stale, for 131 071 sat where she held 98 304, and disputed to their ends. Every proof was made on the CPU, by one worker of each of SP1's kinds. Each step's time is the hub's log's or the host's; memory is the largest process's resident set, sampled every 10 s (so at least that), or `time -v`'s where it says.

| | Time | Memory |
|---|---|---|
| her `make` | 53 min 22 s | 60.8 GiB (`time -v`) |
| her upload, 6.39 GB to the hub on the same machine | 8.7 s | |
| the hub's check (`verify`, bounded by `LICASH_SETUP_MEMORY_GB=96`): Phase 1 read in 2 min 11 s and verified in 4 min 15 s, Phase 2 verified in 44 min 22 s | 52 min 7 s | 66.8 GiB |
| installed | 1 min | 8.78 GB of proving key on disk |
| its test proof (`setup-test`) | 11 min 57 s | 46.9 GiB |
| her upload to ready, all told | 66 min 19 s | |
| the benchmark of the hub's prover of BLS12-381, under her setup: Groth16 716.7 s, compressed 637.8 s; 65.8 s a unit of 2^22 gas, 78.9 s the rest | 22 min 46 s | 74.5 GiB |
| the same of BN254's (SP1 6.10.0, the public setup), before the hub started: Groth16 752.6 s, compressed 634.7 s; 65.5 s a unit, 117.9 s the rest | 23 min 24 s | 64.7 GiB (71.8 GiB `time -v`) |
| a claim's proof on BLS12-381 under her setup (`hp-prove`, program `00f6c4be…`, an input of 21 kB): two, one a dispute | 323.8 s, 322.2 s | 40.8 GiB, 40.7 GiB |
| of which gnark's Groth16, after reading the circuit in 25 to 27 s | 13.3 s, 13.2 s | |
| a batch of the header chain, by BN254's build, which those proofs take (three) | 115 to 116 s | 14.2 to 14.5 GiB |
| a dispute, her request to her sweep, blocks mined only while the hub proved nothing | 589 s (A), 556 s (B) | |

The hub derived the verifying key her `make` did, byte for byte (SHA-256 `cfaea11b…`). In dispute A the hub responded to her claim, proved it and asserted the proof, which verified under her key with Lichen's verifier (`Kind::Sp1Own`) as a contract's statement checks it; she challenged it all the same, and the hub's answer paid her the 98 304 sat she held (her sweep received 99 262). In dispute B the hub asserted a false proof beside its genuine one, her challenge of it stood, and her timeout paid her all she claimed (her sweep received 125 314). The machine's memory in use peaked at 81.1 GiB, during the benchmark: on either curve a benchmark held more than any proof of the flow. Before the hub started, a batch of the chain proven by BN254's build (112 s, 20.8 GiB `time -v`) was verified by BLS12-381's, which proved the next batch on top of it (104 s, 18.8 GiB) for BN254's to verify, as the hub's prover takes the chain's receipts across its two builds.

On Bitcoin, `assert`, `challenge_assert` and `respond` are those of the table above to a vB (4 940 and 4 941, 25 417 and 25 418, 491), the hub's answer to her challenge 607 vB by the leaf it took, her timeout's payout 625 vB, and her sweeps 787 and 2 367 vB. A contract's two kept instances took 131 288 720 bytes on the hub's disk, before instances took their salt (32 bytes more each since).

On the CPU the hub plans each exit's proof at hours, as it warns, and admits a contract only if it could prove an exit of each it holds at once within an assert window: at regtest's 10 minutes a block it refused the first opening, the worst exit of a contract of graph 26 and a batch of the chain planned at 12 802 s against the 4 800 s of 8 blocks (`no room for another contract`). The test plans its proofs at a tenth of their benchmark (`--contracts-proof-scale 0.1`, `LICASH_TEST_PROOF_SCALE`), which is sound only because it mines no block while the hub proves. A hub of either curve on the CPU is not one to take contracts: see the GPU above.

What this shows, and what it doesn't: one run, on a rented machine nobody vouches for, on the development circuit, with keys made on that machine, none of it for production; regtest's counts (4 instances, 2 kept), not mainnet's; deadlines that waited for every proof; and the two disputes' turns made by the test's hooks (`recovery::doubt_assertions` for her challenge of a true assertion, `Openings::assert_false_proofs` for the hub's false one), not by a party's own choice. Two attempts before it on the same machine stopped in the test, not in Licash: at the hub's telling that its prover of BLS12-381 was not ready before her setup was installed, and at the refusal above. The stand-in run of the same test (`cargo test --release -p licash-hub-service --test experimental_bls12_381 -- --ignored`, with a `bitcoind` and proofs forged from a known trapdoor) passes in about 5 min, with transactions of the same sizes.

### From experimental to usable

What has to happen, in order, once SP1 releases BLS12-381 support and its ceremony's keys.

1. **Publish Lichen's revision.** `crates/licash-contract/Cargo.toml`, `apps/contracts/Cargo.toml` and `apps/wallet-cli/Cargo.toml` take `lichen` from a `file://` source: move them to the published repository at a tagged commit, update every lockfile that builds them (`scripts/check lock`) and the revision in [the specification](spec/07-contract.md#what-is-lichens). In `.github/workflows/ci.yml`, add the host's BLS12-381 tests (`cargo test` of `sp1/host` with `--no-default-features --features prove-bls12-381`). Done when CI is green from a clean checkout, those tests among it.
2. **Move to SP1's release.** Replace the pull request's commit (`3549a2730`) in `sp1/host/Cargo.toml` (`sp1-sdk-bls12-381`, `sp1-verifier-bls12-381`) and in Lichen's `Cargo.toml` (`sp1-verifier-bls12-381`), and the gnark of `sp1/setup-bls12-381` (`prepare.sh`, `go.mod`, `gnark.patch`) with the one the release links. Whether one SDK then serves both curves, so that one build does (`sp1/host`'s features and `src/suite.rs`), or two remain, is to be decided by what is released. Moving BN254 off 6.10.0 to serve both from one release would change its setup, and may mean new guest programs, a new chain ([The header chain](#the-header-chain)) and a new graph id: to be decided. Done when no `Cargo.toml` takes SP1 from git and the host's tests pass in every build, `tests/chain.rs` among them.
3. **Embed the ceremony's verifying key.** In Lichen's `crates/babe/src/sp1.rs`, `verifying_key` and `setup_digest` are BN254's alone, and `statement::Kind::Sp1` verifies under them: give BLS12-381 its key, digest and recursion root, after verifying the ceremony's transcripts ([Setup trust](#setup-trust)). In Licash, `Trust::setup` (`crates/licash-contract/src/opening.rs`, set in `apps/contracts/src/lib.rs`) is one digest, BN254's: a contract on BLS12-381 needs its own. `kind` in `crates/licash-contract/src/graph.rs` refuses the public setup on BLS12-381. Replace the development fixtures (`crates/licash-contract/tests/data/sp1-bls12-381-dev`, `sp1/host/fixtures`). Done when a proof under the public setup verifies against the embedded key in a test that pins its digest.
4. **Let the host prove under the public setup.** `sp1/host/src/suite.rs` (`check_prover` refuses BLS12-381 without `--setup`), `src/lib.rs` (`bench`, `setup-install`'s circuit directory) and `src/probe.rs`: `curve_problems` says where the check goes, comparing the installed `groth16_vk.bin` with the embedded key as `groth16_problem` does on BN254. In `apps/hub/Dockerfile`, add the prover, its public setup and programs, and the GPU server the release takes. Once SP1 publishes a GPU server that proves on BLS12-381, its hash replaces the build-time pin (`LICASH_SP1_BLS12_381_GPU_SERVER_SHA256`, `src/probe.rs`). The hub's prover runs it as its second command (`LICASH_HP_PROVER_BLS12_381`, `apps/contracts/src/hub/prover.rs`), which is ready once that probe reports no problem and its benchmark is kept (`sp1-proofs/bench-bls12-381.json`). The one change to the hub expected is to the test of a holder's setup, which now runs once that probe answers with the program installed, whatever problems it reports (there is always one without a public setup): make it wait for the second prover to be ready, with no problem, in `next_test` (`apps/contracts/src/hub/prover.rs`, which reads `Second::tests`). Done when `probe --suite bls12-381` reports no problem in the hub's image and `bench --suite bls12-381` proves.
5. **Run a setup of one's own at full size on the released circuit, and through a hub.** One has been run by hand on the development circuit ([above](#a-setup-of-ones-own-on-bls12-381)). Pin the released circuit in `circuitSHA256` (`sp1/setup-bls12-381/main.go`), then `make`, `verify`, `setup-install` and `setup-test` again. Hubs take holders' setups on BLS12-381 only where configured ([hub.md](hub.md#her-own-setup-on-bls12-381)): one has been run through a hub at full size on the development circuit, uploaded by the experiment's test ([Through a hub](#through-a-hub-on-regtest)), none yet with `licash-wallet contract setup upload --suite bls12-381` or on the released circuit. Done when a hub says such a setup is ready and the figures above are of the released circuit.
6. **Measure again on production hardware.** Every figure of [Measured on BLS12-381](#measured-on-bls12-381), with the released circuit, the GPU server SP1 releases and the ceremony's keys, on the statements of [Measured](#measured) and through a hub. Done when no figure above is from the development circuit, a server built from the pull request, one statement or a loaded machine.
7. **Decide fees, deadlines and capacity from those figures.** The hub's fee and windows (`apps/contracts/src/hub/terms.rs`), the plan of its proofs' time (`apps/contracts/src/hub/prover.rs`), the fee coin (`CHALLENGE_BLS12_381`), `instance_time`, `MAX_BODY` (`apps/contracts/src/lib.rs`; 1 464 453 bytes spare), and the disk for 656 MB a contract. Done when each is kept or changed in a commit saying why. Done of the memory a setup's check is bounded by: the default `LICASH_SETUP_MEMORY_GB` of 64 was too little on this curve ([above](#a-setup-of-ones-own-on-bls12-381)), so a hub that takes its setups bounds every check, of either curve, by 96 unless told and refuses to start under less (`Limits::from_env`, `apps/contracts/src/hub/setups.rs`), rather than give the curve a bound of its own: checks run one at a time, so the machine keeps that memory for one check whichever curve's it is, and Go told three quarters of 96 collects a BN254 check less eagerly, within it. Measure it again on the released circuit, and between 64 and 96.
8. **External audit**, of Lichen's `crates/babe/src/bls12_381` and of the choice of curve by graph. Open questions for it: a hiding argument for tables seen before the input is chosen, with masks of the whole curve; the addition formula when the input equals a mask; where native code and gates disagree, on (0, 0) and on non-canonical coordinates (the tests of `bls12_381/garble.rs`); arkworks' multiplication in G1 of points outside G1; the pull request's key loader, which does not check subgroups (Lichen checks them after it); and the derivation of keys (`crates/licash-contract/src/keys.rs`), whose roots do not bind the curve: the opening requires instead that no root be of two openings, of one curve or of two, which is to be confirmed (her id and the hub's secret are drawn fresh for each opening and stored with its quote, and a snapshot or a message of the other curve is refused, as the module's documentation says). Done when its findings are fixed or accepted in writing.
9. **Lift the mock-only gates on graph 26**, only after the audit. `on_a_trusted_curve` (`apps/contracts/src/holder.rs`, on opening and on resuming), `Timing::with_bls12_381` and the graph a quote names (`apps/contracts/src/hub/terms.rs`), and the holder's check in `crates/licash-contract/src/opening.rs`; for holders' own setups, also the hub's refusal of an Open that names one on this curve (`Openings::open`, `apps/contracts/src/hub/run.rs`). Review before it: what a hub with live contracts of both curves installs, proves and reserves, how an operator turns graph 26 on (no option does today), and how a claim is admitted while a proof runs: `Prover::admit` (`apps/contracts/src/hub/prover.rs`) plans a running proof as if it could be set aside for one of an earlier deadline, which the hub's prover never does, and with proofs of two curves on the one prover that is likelier to matter. Freeze the fixture of `base8-graph26` in `crates/licash-contract/tests/generations`, and roll out as [Changing a generation](releases.md#changing-a-generation) says. Done when a contract opened with a genuine proof is disputed to its end on a test network. The experiment on regtest (`--contracts-experimental-bls12-381`, [hub.md](hub.md#her-own-setup-on-bls12-381)), which lifts them there alone, under a holder's own setup, to prove the path before the audit, is not this production gate; it has disputed two contracts to their ends with genuine proofs ([Through a hub](#through-a-hub-on-regtest)).

## Measured

Gas is SP1's model of what proving a run costs (`hp-exec` prints it as
"cycles"), which the hub plans with as cycles. Measured by executing program
`00bfbfef…` (graph 19; `00856902…` of graph 20 and `00a4c02f…` of graph 21 below; and `51c88711…` for the chain) on this checkout's exports
(`export_`), December 2026. A claim names 64 items at most
(`licash::claim::MAX_ITEMS`, 32 before): the 64-item inputs (`-64`) are the
most a statement is run on, and the 32-item ones are those of the table
before, run again on the new program.

| Input | Gas, 64 items | Gas, 32 items | Before value notes (32) |
|---|---|---|---|
| answered (32 settled notes in `bench.bin`, a 16-note spend cited by her signatures, 15 headers; `answered-64`: 64 notes, a 32-note spend) | 76.2 M | 40.9 M | 65.4 M |
| answered, of notes she funded her contract with | | 26.0 M | 76.9 M |
| answered, a cap paid by a rest output | | 40.8 M | |
| worst evidence, each note spent alone to one output (`worst-alone`, `worst-alone-64`) | 84.1 M | 46.1 M | 70.6 M |
| worst evidence, each note in a spend of 64 inputs and 16 outputs (`worst`, `worst-64`) | 92.4 M | 50.4 M | 84.1 M (64 inputs, 128 outputs) |
| the most evidence a statement reads, 128 (`worst-128`, below) | 109.7 M | | |
| answered, chained (6 headers, verifying a proof of the chain) | | 17.9 M (not run again) | 51.1 M |
| a batch of the chain, 4 headers | | 0.3 M | 0.3 M |
| the same, verifying the batch before (5 headers) | | 1.6 M (not run again) | 1.6 M |
| a flagged settled item (its issuance proof checked), beyond one not flagged | | 0.28 to 0.52 M | |

The chained answered input and the chain's second batch need a proof of the
chain program, which a CPU makes in minutes and tens of GB: they were not run
again on the chain program built with the 64-slot disclosures (`51c88711…`,
`24ee3a3c…` before it), whose first batch costs the same 0.33 M (the figures
are of the build before it, which the statement's cost does not depend on).

The 64-item inputs weigh 47 712 bytes (`answered-64`), 60 332
(`worst-alone-64`) and 357 740 (`worst-64`: 310 016 of its spends' bodies),
against 27 574, 33 829 and 182 533 at 32 items. Gas rises about as the items
do (1.9x for the answered input at twice the notes), the statement's cost
being its notes' and their spends'. The worst cases' shape is the one before
for as many notes, and `worst-64` is 64 evidence, each voiding its own note.

The items a statement voids or flags are bit masks of 64 bits (`Owed::mask`,
`HubInput::invalid`: 8 bytes under a lean filing, 4 at 32 items). Her
publication's worst case is 39 454 bytes at 64 settled notes with sealed
issuances (graph 7's legacy filing; 28 190 of graphs 9 and 10's, the compact
and lean), under `MAX_PUBLICATION_BYTES` (64 000), as
`the_most_a_claim_of_settled_notes_is_fits_the_publication_limit` checks.

**Evidence.** A statement's input carries 128 evidence at most
(`recovery::MAX_EVIDENCE`, twice the items). A claim of 64 items can use 64
distinct ones at most: each must void an item not voided before, or be the
spend of a plain source, which values its fallback, and a plain source takes
two items (the note it spends and its output) for the one spend and the one
voiding of its output that they allow. (Argued, not proven; the decoder's 128
is what the code relies on.) The evidence reaches 128 only by repeating: a plain
source's spend, cited again, values its fallback again and is not refused
(`worst-128`: 31 sources of one note each, each spend cited four times, and
another spend of the last note; 109.7 M, 81 518 bytes). The repeats add
secrets to the disclosure none, so no input needs more slots than it has
distinct sources, but the statement reads 128, and that is its worst case.

**Disclosure.** The Hub's response discloses the unlock of each granted spend
and the preimage of each Pay it cites, one 32-byte slot for each source, so a
claim whose 64 notes are each spent in a granted spend of its own needs 64
(`every_item_of_the_most_a_claim_holds_is_voided_by_a_granted_spend_of_its_own`:
it was refused at 32 slots, with the Hub able to cite 32 of the 64 spends).
`disclosure::SLOTS` is `recovery::MAX_EVIDENCE` (128): no more secrets than
evidence, however the limits move. A disclosure is the Hub's own spend of the
response's slot, which carries its bytes in a fee coin it makes for them, so
its size costs the graph nothing: the lean format writes only the slots used
(64 bytes for two secrets, 2 048 for 64), a quarter of a vB each in the
witness, so 64 secrets weigh 512 vB (256 for 32 before) besides the
transaction's own; the padded legacy formats write all 128 (4 096 bytes).

The "worst" inputs change shape from before value notes: `MAX_OUTPUTS` was 16
then (128 before), so the largest spend a proposal could hold was 64 inputs and
16 outputs (`worst`: 182 533 input bytes). It is 64 now, read by graph 20 on
(`LEGACY_MAX_OUTPUTS`, 16, before: the programs of graph 19 and before are
frozen with it), and the figures below are of 16 outputs, not run again. The statement no longer hashes a note
to the curve, which was most of the cost before (SP1 does not accelerate that
field arithmetic): `hp-exec` of the answered input of funded notes (26.0 M)
is under the answered one's (40.9 M) by its spends, and the worst inputs
cost more than the answered one by their spends of their own (one for each
note). A flagged settled item (the lean filing's issuance check,
`licash_hp::flagged`) costs 0.28 to 0.52 M beyond the same item unflagged
(17.3 M against 16.7 M here, on a filing of 32 settled items, 16 of them
spent, one forged; it varies with the note's bytes, `flagged.bin` and
`unflagged.bin` of the export). The chain's batches are of the chain
program, which no note enters.

Program `00856902…` (graph 20) decides the chained answered input of graph 19
as `00bfbfef…` does, journal for journal (`LICASH_HP_GRAPH=19 cargo test
--release --manifest-path regtest/Cargo.toml -p licash-hp --test statement --
export_chained_inputs`, then `hp-exec` of `answered-chained.bin` under
each): 17 437 091 cycles against 17 436 262, and on the same input of graph
20, 17 907 854 against 17 907 009 (`00bfbfef…` reads it too, as it holds no
wide spend). It decides every input of `export_` as the library does and
as `00bfbfef…` does, at most 1.3% more cycles: `answered-64` 75.95 M against
75.83 M, `worst-64` 92.58 M against 92.44 M, `worst-alone-64` 84.21 M against
84.07 M, `worst-128` 111.07 M against 109.71 M (the most a statement reads).
Those are inputs of graph 7 and 16 outputs a spend at most. The worst at 64
outputs a branch, and a claim naming transaction locks, are of graph 20
and chained (`export_txlock_inputs`, `hp-exec` on program `00856902…` with
chain program `51c88711…`, no proof of the chain run: the decision is the
statement's own), each as the library decides it:

| Input (graph 20, chained, 6 headers shown) | Bytes | Gas | Filing |
|---|---|---|---|
| `worst-tx-64`: 64 notes claimed, each cited from a spend of 64 inputs, 64 Pay outputs and a transaction lock of 64 Refund (609 600 bytes of bodies) | 650 530 | 51.9 M | |
| `tx-early`: 8 Pay of a lock of 8 + 8 outputs, its `X` (10 inputs, 13 outputs) included, and 8 of another lock | 23 087 | 23.7 M | 10 172 |
| `tx-default`: the same, nothing advertised, the Pay owed by the expiry at depth | 20 698 | 23.1 M | 8 942 |
| `tx-refund`: the Refund claimed, a conflict `Y` (10 inputs, 13 outputs) included | 24 079 | 23.7 M | 11 155 |
| `tx-evidence`: the default Pay, the Hub citing `Y` (owed nothing) | 24 173 | 24.2 M | 8 942 |
| `tx-early-64`: 32 of a lock of 64 + 64 outputs and 32 of another (64 items) | 64 042 | 109.2 M | 50 892 |
| `tx-default-64` | 61 652 | 109.1 M | 49 662 |
| `tx-refund-64` | 65 035 | 109.0 M | 51 875 |
| `tx-evidence-64` | 65 128 | 109.4 M | 49 662 |

The program decides each as the library does. A spend of the most a proposal
may be, cited whole (by its 64 signatures), encodes in 13 891 bytes, within
`MAX_EVIDENCE_BYTES` (64 000). The hub plans a statement's cycles at 10 000 a
header, 4 200 a byte and 40 a byte of a spend's body
(`apps/contracts/src/hub/prover.rs`), 7 M more for a chained one: 201 M for
`worst-tx-64` and 279 M for `tx-evidence-64`, 3.9 and 2.5 times what was
measured. A filing of 64 items over two locks of 64 + 64 outputs weighs 77% to
81% of `MAX_PUBLICATION_BYTES` (64 000): a third lock of that width is not
likely to fit (not tried). `worst-tx-64` is 1.8 times the bytes of `worst-64`
(357 740) and 56% of its gas (92.4 M, of graph 7: not like for like, the lean
filing of graph 20 checks a note's issuance only if flagged).

Program `00a4c02f…` (graph 21) decides the same inputs of `export_` as
`00856902…` does, journal for journal, at most 0.1% more cycles (executed
from this checkout's exports, December 2026; `00856902…` run again on the
same inputs): `answered-64` 75.14 M against 75.11 M, `worst-64` 92.89 M
against 92.81 M, `worst-alone-64` 84.44 M against 84.44 M, `worst-128`
111.31 M against 111.30 M (measured on the program before it
took a point lock of her own notes, which changes none of these inputs).
`point-locks` (`export_point_lock_inputs`, graph 21: the Pay of a certified
point lock activated on Bitcoin and paid by its scalar, the refund of a point
lock of her own notes, and a note of hers the hub's evidence voids) is
decided by the pinned program as the library decides it, in
`the_pinned_program_decides_what_the_current_code_exports`; its cycles were
not measured. The chained answered input was not run again (it needs a proof
of the chain program).

Program `00a51b69…` (graph 23) decides the same inputs of `export_` as
`00959fd8…` does, journal for journal, at most 0.2% more cycles (executed
from this checkout's exports, December 2026, both programs on the same
inputs): `answered-64` 76.04 M against 76.04 M, `worst-64` 92.42 M against
92.43 M, `worst-alone-64` 83.93 M against 83.94 M, `worst-128` 111.42 M
against 111.43 M, `worst-tx-64` 51.92 M against 51.93 M, `tx-evidence-64`
108.56 M against 108.56 M, `signature-lock` 9.78 M and `point-locks` 13.52 M
on both. Its own inputs (`export_partial_own_inputs`, graph 23, chained, 6
headers shown, no disclosure slot used):

| Input | Bytes | Gas | Planned |
|---|---|---|---|
| `partial-own`: a lock of her own notes of 4 notes of 4 sat, refund 14, fee 2, one other spend of 3 inputs sharing 2, cited by both (owed 6) | 15 515 | 14.06 M | 68.9 M |
| `partial-own-worst`: two locks of 49 notes (the most a publication of 64 000 bytes holds), each shared by two spends of 64 inputs and 64 outputs, each cited by its 49 shared inputs (owed 0) | 116 589 | 175.13 M | 381.4 M |

`partial-own-worst` is the dearest statement measured, 58% above `worst-128`:
from graph 23 a spend is cited by every input it shares with a lock of her
own notes, 196 signatures here. It is bound by the publication's size (one
lock of 64 notes, 116.9 M; three of 32, 173.6 M; 48 of one, 147.2 M), and the
hub's plan holds it at 2.2 times. `00959fd8…` refuses it, and takes
`partial-own` as owed at least what it owes (0).

Program `00f6c4be…` (graph 24), executed on the exports of
`export_a_lock_an_input_did_not_sign_for_owed_nothing`, checks
98 hold signatures of two locks of 49 notes the hub flags in 138.90 M
(`unsigned-own-worst`, 75 973 bytes), and with the evidence of
`partial-own-worst` against them too in 186.96 M (`unsigned-own-cited`,
116 593 bytes), which the hub does not cite against a lock it flags. That is
the dearest statement measured, under half of what the hub plans for its
size. `partial-own-worst` (graph 23) is 175.36 M under it.

The times below were measured before value notes, on the gas of the "before" column; they
are not measured again, and a CPU proof of
`answered` was not made. Of the chain program, `chain-prove` of its two
batches took 209 s and 293 s on the CPU (32 threads), December 2026.

On an RTX 3090 (24 GB): the answered input proves in 73 s (13 s more for
its program's setup once a process), a chained statement in 59 s, a batch of
the chain in 2 s; `bench` measured 1.33 s a unit of 2^22 gas and 45 s for
the rest. Proofs run one at a time: two or four at once on one GPU took as
long each. A mass exit proves on more GPUs, each proving whole proofs.

On the CPU (32 threads), the answered input took 1,017 s at 93 GB of
memory with SP1's defaults, 1,538 s at 46 GB with one worker of each kind
and 3,818 s at 40 GB with smaller shards too.

A dispute's cost is its notes', then its headers', and
almost none of it is Bitcoin's. A dispute's transactions weigh
(`a_dispute_is_made_of_transactions_of_known_size`):

| Transaction | graphs 16 and 17, vB | graph 18, vB |
|---|---|---|
| `request` | 2 154 | 2 103 |
| `respond` | 491 | 435 |
| `contest` | 206 | 206 |
| `assert` | 7 700 | 3 369 |
| `challenge_assert` | 20 717 | 17 037 |
| a terminal with its fee coin | 625 to 668 | 582 to 633 |

From graph 18 the hub signs π1 with one Winternitz key where it signed each
two-bit digit with a Lamport preimage, the payouts' bit outputs have no
equivocation leaf, and the holder has no reserve: `request` has no purse
output. The graph 18 column is of a graph of 17 bits and a payout of 9
outputs, as `a_slim_graph_opens_and_the_hub_proves_the_dispute` weighs it
(with `--nocapture`).

An uncontested response is a `request`, her publication, a `respond` and
its terminal; the proof and its 28 kvB are for a contest alone.

Each way a forced close ends, her publication at 32 settled notes (measured
before the limit became 64, not again at 64), the
hub's disclosure at its most (1 024 bytes of 32 secrets, graph 16's test; 64 now weigh 2 048 bytes, the Hub's own fee coin's), fee inputs and payout sweeps
left out (`each_exit_weighs_its_transactions_and_its_largest_carrier_in_leaf_envelopes`,
of graph 16). Her publication P reveals her
filing in a leaf envelope (13 411 bytes of witness) of a coin her
commitment C made of her purse (of her own coins from graph 18): C and P weigh 3 921 vB (779 at one note,
1 488 at eight).

| Path | Transactions | vB in all | Largest |
|---|---|---|---|
| the hub silent | 4 | 6 700 | 3 749 |
| uncontested | 5 | 7 234 | 3 749 |
| uncontested, disclosed | 6 | 7 663 | 3 749 |
| contested, the hub silent | 6 | 7 397 | 3 749 |
| asserted, unchallenged | 8 | 15 569 | 7 700 |
| challenged, unanswered or answered | 9 | 36 251 | 20 717 |

Her publication and the hub's disclosure carry their bytes
in tapscript envelopes (`<key> OP_CHECKSIG OP_FALSE OP_IF <pushes>
OP_ENDIF`), in the witness, as `request`, `assert` and `challenge_assert`
carry theirs in items of 80 bytes at most: standard on Core of any taproot
release, not on Knots, which caps an input's witness at 1 650 bytes. The
regtest tests play them on a node that relays only what is standard.

## The header chain

A contract of graph id 11 on (`licash::recovery::chained`) is decided on a
proof of the chain program, not on every header of its exit, so that a
dispute's cost does not grow with its age. The program (`sp1/chain-guest`,
`crates/licash-chain`) proves the hub's headers in batches. Each batch
verifies the proof of the one before, of the same program (`verify_sp1_proof`,
by the id the batch is given and its journal names, which the statement
checks is the one compiled into it), and appends a leaf to a Merkle tree for
each block: its height, its hash, the whole state a header is checked against
(`licash::chain::Checkpoint::commitment`: the last 11 times and the retarget
period's start, which the median and the retarget read) and the work since the
chain's start. The journal commits the tree's root, its frontier (so the next
batch extends that tree and no other), the last block's state and the work.

The statement (`licash_hp::headers`) verifies that proof, opens the leaf at
its contract's checkpoint and requires the state it commits to be the one Base
binds, then reads the blocks of the exit and those the judgment of the claim
looks up through openings of their leaves (32 siblings each). The chain may
start anywhere, below the contract's checkpoint, for that is all it takes to
tie it to the contract: every later leaf is that state after a header
`Checkpoint::push` accepted, as a chain checked from the checkpoint would reach.
The work above the last block of the exit is the chain's after it and that of
a few headers the statement checks itself. A block the judgment looks up that
the input does not open is a statement the hub cannot prove
(`Refusal::Openings`), never a claim owed nothing, which `licash::recovery`
would otherwise make of an activation it cannot find. The hub finds the blocks
to open by running the judgment until it asks for none (`licash_hp::open_chain`).

Measured with `hp-exec` and `chain-exec`, the chained statement costs the
same at any age (51.1 M gas on the answered input), and verifying a proof
of the chain costs the batch or statement about 1.3 M gas, which the GPU
proves in under 2 s more.

What the hub keeps and does about it is in docs/hub.md. A proof of the chain
program verifies under the recursion of the SP1 release that made it
(`sp1-sdk` is pinned at 6.10.0): a release that changes it is a new chain,
proven from its start.

## The lean filing

A contract of graph id 10 on (`licash::recovery::Format::Lean`) files as the
compact one does and is judged item by item: the statement verifies the
issuance proof and hold signature of the items its input flags as invalid
(`HubInput::invalid`) and no others, and takes the rest as valid, which can
only raise what her claim is owed. The Hub finds the invalid items natively
(`licash_hp::flagged`) and a flag on a valid item is no proof; an invalid item
is worth nothing and the rest of the claim is owed, where under the compact
filing one voids it whole. The Hub reads her filing with the statement's own
decoding for all it does about her claim (`licash::recovery::named`: the
evidence it looks up, the notes it retires), never with the strict one a
wallet reads its own filing with: bytes the statement decides on and the Hub
refused left it answering nothing.

The statement verifies no hold signature of the inputs of a lock on its own
inputs (`Source::OwnInputs`) either, flagged or not: the refund of a lock the
Hub never certified is owed with a signature that is not its input's hold
key's. The Hub cannot answer that claim with less, so it retires the input by
the lock her filing shows, which its owner signed
(`licash::recovery::Named::locks`), and cites that lock, a spend, against any
other claim of the note. A statement that verified those signatures would
close it for the contracts opened under it; none of those open today does.

On the answered input:

| | compact | lean |
|---|---|---|
| her filing decoded and judged | 37.3 M | 19.1 M |
| total | 63.5 M | 45.3 M |

What is left is the evidence's decoding (every note and signature of a spend
the Hub cites) and, for each item, its hash to the curve.
