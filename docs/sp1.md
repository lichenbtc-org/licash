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
| signet | `chain` (the chain program the statements of graph id 11 on verify proofs of) | `5003bc6eb0d6867d49dea90c24b8cf2593868836c7c1f7336caef201281f6b17` |
| signet | `hp` (the Hub's statement), new contracts (graph id 18, the slim graph: no reserve of hers, no default close, `SIGNET_SLIM`; its rules for graphs 16 and 17 are the program below's; a contract opened under that one is proven with it alone) | `00ef28e972ac2d8430476c809c0e4df39e821a5af8ab617c91fba0577d11150e` |
| signet | `hp` (the Hub's statement), contracts opened until the slim graph (graph id 17, the hub's disclosure counted only within the publication window, `SIGNET_DISCLOSE_BY`; those opened before on graph id 16; note format v6, of millisatoshis) | `006df8db48316d6dbd3b19730ce424e762ae0257c26dec387d49420f0cc1fdd2` |

The move to SP1 was a reset (Base v7, opening state 8): no contract opened
under RISC Zero is read or proven by this release, so `SIGNET_BEFORE` holds
only the program before the slim graph's (`006df8db…`), which the contracts opened until graph id 17 are proven
with. The RISC Zero ones are played by the release before, whose hub image
holds their programs, until they end ([Upgrading](hub.md#upgrading)); a
hub of this release refuses to start on a store holding one, and wallets
list them as opened under RISC Zero.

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
(none at a reset whose build reads no earlier Base). Formatting a guest's
source moves the lines its panics name, which are in its ELF: a new id.

A change of the format of notes, spends, Bases or the statement's input
without a new program fails `sp1/host`'s tests: they execute the pinned
`SIGNET` program on `sp1/host/bench.bin`, which must be as this library
writes it (export it again), and on each input the statement's tests export
from this checkout (`export_inputs`, `export_worst_inputs`, built by a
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
the program's id (`image_id`), the journal and the 256-byte Groth16 seal,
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
`LICASH_SETUP_HOURS`, 12); its verifying key read as Lichen reads it and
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

The hub takes a setup only once it is paid for: a spend of her notes that
pays the hub its fee for her own setup besides the fee of the spend itself,
which `contract setup upload` makes and posts first. One spend pays one
setup, and one payment buys one verdict: a transcript the check refuses
uses it up, so a holder who uploads garbage pays again for each try. Her contract commits to her key (`Open.setup`, LCOS 9);
its proofs are checked under it, never under SP1's public key. Contracts
paid for with notes open under SP1's public setup only.

Residual risk: the gnark fork is unaudited. A check of a transcript takes
the hub over an hour of a large machine, which every check is paid for in
advance: the fee, not a coin held, bounds it.

## Measured

Gas is SP1's model of what proving a run costs (`hp-exec` prints it), which
the hub plans with as cycles:

| Input | Gas |
|---|---|
| answered (`bench.bin`: 32 settled notes, a 16-note spend cited by her signatures, 15 headers) | 65.4 M |
| answered, of notes she funded her contract with | 76.9 M |
| worst evidence, each of 32 notes spent alone to one output | 70.6 M |
| worst evidence, each of 32 notes in a spend of 64 inputs and 128 outputs | 84.1 M |
| answered, chained (6 headers) | 51.1 M |
| a batch of the chain, 4 headers | 0.3 M |
| the same, verifying the batch before | 1.6 M |

Most of it is the notes' hashes to the curve, whose field arithmetic SP1
does not accelerate (RISC Zero's k256 did: the answered input of funded
notes took 40.6 M cycles there).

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

| Transaction | vB | graph 18 |
|---|---|---|
| `request` | 2 154 | 2 103 |
| `respond` | 491 | 435 |
| `contest` | 206 | 206 |
| `assert` | 7 700 (7 725 before graph 16, π2 and π3 in its witness) | 3 369 |
| `challenge_assert` | 20 717 | 17 037 |
| a terminal with its fee coin | 625 to 668 | 582 to 633 |

From graph 18 the hub signs π1 with a Winternitz key (`lichen_babe::reveal::WotsKey`,
131 digits) where it signed each of 254 two-bit digits with a Lamport
preimage, and the payouts' bit outputs have two leaves, not three
(`Terms::no_equiv`). Her reserve is none (`licash::recovery::reserve_free`): no purse
in `request` (one output less), and a default that pays the hub alone. The
graph 18 column is of a graph of 17 bits and a payout of 9 outputs, as
`a_slim_graph_opens_and_the_hub_proves_the_dispute` weighs it (with
`--nocapture`), the others as `a_dispute_is_made_of_transactions_of_known_size`
does. A contested path ends at 17 037 vB in its largest transaction against
20 717, an asserted and unchallenged one at 3 369 against 7 700.

An uncontested response is a `request`, her publication, a `respond` and
its terminal; the proof and its 28 kvB are for a contest alone.

Each way a forced close ends, her publication at 32 settled notes, the
hub's disclosure at its most (1 024 bytes), fee inputs and payout sweeps
left out (`each_exit_weighs_its_transactions_and_its_largest_carrier`, and
`..._in_leaf_envelopes`, of graph 16). From graph 15 her publication P reveals her
filing in a leaf envelope (13 411 bytes of witness) of a coin her
commitment C made of her purse: C and P weigh 3 921 vB (779 at one note,
1 488 at eight). Before, P carried it in nulldata, 13 375 bytes of it in
13 480 vB (915 at one note, 3 751 at eight):

| Path | Transactions | vB in all | Largest | Before graph 15: transactions, vB |
|---|---|---|---|---|
| the hub silent | 4 | 6 700 | 3 749 | 3, 16 259 |
| uncontested | 5 | 7 234 | 3 749 | 4, 16 793 |
| uncontested, disclosed | 6 | 7 663 | 3 749 | 5, 17 921 |
| contested, the hub silent | 6 | 7 397 | 3 749 | 5, 16 956 |
| asserted, unchallenged | 8 | 15 569 | 7 700 | 7, 25 852 |
| challenged, unanswered or answered | 9 | 36 251 | 20 717 | 8, 46 526 |

From graph 15 her publication and the hub's disclosure carry their bytes
in tapscript envelopes (`<key> OP_CHECKSIG OP_FALSE OP_IF <pushes>
OP_ENDIF`), in the witness, as `request`, `assert` and `challenge_assert`
carry theirs in items of 80 bytes at most: standard on Core of any taproot
release, not on Knots, which caps an input's witness at 1 650 bytes. Before
graph 15 (signet's contracts, until its program is rebuilt) they carry
them in one `OP_RETURN` output, standard on Bitcoin Core 30 and later alone
(an earlier Core relays 83 bytes of it at most, Knots 83 or fewer). The
regtest tests play both on a node that relays only what is standard.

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
