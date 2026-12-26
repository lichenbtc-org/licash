# The statement and the chain

This chapter covers the statement a hub proves when a holder contests its response: how Bitcoin is read (the checkpoint, the header chain, the records of transactions), the statement's input, what it checks, the public values it commits, the programs that prove it and how a party knows which one a contract uses, and the proving setup. Read [01-primitives.md](01-primitives.md) first, then [07-contract.md](07-contract.md) (the Base), [09-claim.md](09-claim.md) (the claim) and [10-recovery.md](10-recovery.md) (what a claim is owed); this chapter does not repeat them. The proof system (SP1) and the check of its proof inside the contract (Lichen's BABE) are by reference. Test vectors for this chapter are in [vectors/11-statement.json](vectors/11-statement.json) and [vectors/11-statement-chain.json](vectors/11-statement-chain.json), in the format of [vectors/README.md](vectors/README.md).

Scope: the chapter specifies graph ids 16 and above, the ones this release opens ([07-contract.md](07-contract.md#the-lowest-graph-and-unknown-ids): the reference neither builds nor opens a graph below 16). For these the exit is read through the hub's header chain, the claim and the disclosure are carried in leaf envelopes, and a claim is owed nothing if the holder's key on $`E`$ signed two values. The code still holds the readings of earlier ids (every header of the exit shown, nulldata carriers); they are left out.

## Overview

**Reference:** `crates/licash-hp/src/lib.rs` (`check`, `decide_with`, `contract`, `verdict`), `crates/licash-statement/src/lib.rs` (`read_on`, `holds`), `sp1/hp-guest/src/main.rs`, `sp1/chain-guest/src/main.rs`

When a holder files a claim on Bitcoin, the hub answers it with a signed word $`b'`$ (the most it says the claim is owed). If the holder contests, the hub MUST prove the statement: the claim the holder's publication carries is owed at most $`b'`$, on the Bitcoin chain that grows from the contract's checkpoint, against the hub's evidence. The proof is made once and is verified inside the contract ([07-contract.md](07-contract.md)); nobody else has to check it. What follows from a proof or its absence is in [10-recovery.md](10-recovery.md).

Two programs are involved:

| Program | Proves | Its public values |
| --- | --- | --- |
| Chain program | A batch of consecutive Bitcoin headers, each checked as a header of a chain from a checkpoint, appended to a Merkle tree of blocks, with the proof of the batch before it verified inside. | The chain's journal ([The chain program](#the-chain-program)), 152 bytes. |
| Statement program | The statement above, for one contract. It verifies a proof of the chain program, opens the blocks of the exit in it, reads the exit's transactions, and decides what the claim is owed. | The 68-byte public values of [Public values](#public-values), fixed by the Base when the contract opens. |

The holder garbles the contract for the public values before anything is proven, so the public values are a function of the Base alone. The statement program holds when it commits them, and halts with a failure code otherwise (no proof of a failed run exists, [What the statement checks](#what-the-statement-checks)).

The hub also evaluates the same decision natively before it answers a claim, to choose $`b'`$. A holder MAY do the same to decide whether to let a response stand ([A holder's own check](#a-holders-own-check)).

What the statement does not check: Bitcoin's script and consensus rules (the signatures of the contract's transactions are read for their digits only), the current time, and on signet and Mutinynet the block signature in the coinbase. It relies on the cost of forging $`W`$ of work on top of the exit ([Work](#work)).

## The checkpoint

**Reference:** `crates/licash/src/chain.rs` (`Checkpoint`, `CHECKPOINT_TAG`, `version_floor`, `strict_target`, `pow_limit`), `crates/licash/src/spend.rs` (`ChainProfile`)

A checkpoint is a Bitcoin block both parties checked when the contract opened, with the context a header after it is checked against. A Base binds one: it carries the checkpoint's bytes ([07-contract.md](07-contract.md)).

### Bytes

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 10 | `LICASH-CP\x02` |
| `profile` | 1 | The network tag of [01-primitives.md](01-primitives.md): `0x00`, `0x01`, `0x03` or `0x04` |
| `height` | 4 | `u32`, the block's height |
| `header` | 80 | The block's header, as Bitcoin serializes it |
| `count` | 4 | `u32`, the number of times, 1 to 11 |
| `times` | 4 each | `u32` each, the header times of the last `count` blocks through this one, oldest first |
| `period` | 1 or 5 | `0x00` for none; or `0x01` then a `u32`: the time of the first block of the block's retarget period |

Every integer is big-endian except those inside the 80-byte header, which are Bitcoin's. Total: $`10 + 1 + 4 + 80 + 4 + 4 \times \mathit{count} + 1`$ bytes, plus 4 when `period` is present: 104 to 148. A reader MUST refuse bytes of another length, another tag, an unknown profile, a `count` outside 1 to 11, a `period` flag other than 0 or 1, and trailing bytes.

### Validity

A reader MUST also refuse a checkpoint unless all of these hold:

- `count` is $`\min(\mathit{height} + 1, 11)`$, and the last time equals the header's time (bytes 68 to 71 of the header, little-endian).
- The header's version (bytes 0 to 3, a little-endian `i32`) is at least the version floor of the height ([Header rules](#header-rules)).
- The header's bits are a valid target below the profile's limit and the header's hash meets it ([Header rules](#header-rules)).
- At height 0 the header is the genesis block of the profile's network (signet and Mutinynet share one).
- On a profile that retargets (mainnet, signet, Mutinynet), `period` is present and, when `height` is a multiple of the interval, equals the header's time. On regtest `period` is absent and the header's bits are `0x207fffff`.

### Commitment

The checkpoint's commitment is $`\mathrm{TH}(\texttt{"licash/header-checkpoint/v2"}, \mathit{context})`$ where $`\mathit{context}`$ is the bytes above without the tag: $`\mathit{profile} \mathbin{\Vert} \mathit{height} \mathbin{\Vert} \mathit{header} \mathbin{\Vert} \mathit{count} \mathbin{\Vert} \mathit{times} \mathbin{\Vert} \mathit{period}`$ (`period` as written: `0x00`, or `0x01` and its `u32`). The tag `LICASH-CP\x02` is not hashed. A Base names a checkpoint by carrying its full bytes, so both parties and the statement program read the same context; a leaf of the chain program ([The chain program](#the-chain-program)) commits the commitment of the state after its block, and the statement requires the leaf at the Base's checkpoint to commit exactly this value.

## The header chain

**Reference:** `crates/licash/src/chain.rs` (`Checkpoint::push`, `expected_bits`, `strict_target`, `Chain::verify`), `crates/licash-statement/src/btc.rs` (`work`, `target`, `Header`), `crates/licash-chain/src/lib.rs`

### Header rules

A header $`h`$ follows a state (a checkpoint, or the state after the last header pushed) at height $`n`$, with last hash $`p`$. A header is accepted only if all of these hold, and the state then moves to height $`n + 1`$. A header is 80 bytes: version (4, little-endian `i32`), previous hash (32), Merkle root (32), time (4, little-endian), bits (4, little-endian), nonce (4). A block hash is $`\mathrm{SHA256}(\mathrm{SHA256}(\mathit{header}))`$, in the byte order it is hashed (not reversed).

1. The previous hash equals $`p`$, and `h.bits` equals the bits the state expects ([Retargeting](#retargeting)). Else: refused as "ancestry or difficulty".
2. The bits are a valid compact target, and the target is nonzero and not above the profile's limit ([Targets](#targets)). Else refused. The expected bits of rule 1 always pass this rule, since they come from a valid state, so it refuses only through the checkpoint's own header ([Validity](#validity)).
3. The block hash, read as a 256-bit little-endian integer, is at most the target. Else refused as "proof of work".
4. The time is strictly greater than the median of the last `count` times of the state (sorted, the element at index $`\mathit{count} / 2`$, counting from 0), and the version is at least the floor of height $`n + 1`$. Else refused as "MTP or version". No upper bound on the time is checked.
5. The state is updated: when $`n + 1`$ is a multiple of the retarget interval, `period` becomes `h.time`; `h.time` is appended to the times and the oldest dropped beyond 11; the header and its hash replace the last.

The version floor of a height, a signed integer compared with the header's version, is:

| Profile | Height at or above | Floor |
| --- | --- | --- |
| mainnet | 388,381 | 4 |
| mainnet | 363,725 | 3 |
| mainnet | 227,931 | 2 |
| mainnet | below | none |
| regtest, signet, Mutinynet | 1 | 4 |
| regtest, signet, Mutinynet | 0 | none |

The highest row that applies is used.

### Targets

A compact target $`\mathit{bits}`$ has exponent $`\mathit{size} = \mathit{bits} \gg 24`$ and mantissa $`\mathit{word} = \mathit{bits} \mathbin{\mathrm{AND}} \texttt{0x007fffff}`$; when $`\mathit{size} \le 3`$, $`\mathit{word}`$ is shifted right by $`8 \times (3 - \mathit{size})`$ first. $`\mathit{bits}`$ is refused when $`\mathit{word}`$ is 0, when the sign bit `0x00800000` is set, when $`\mathit{size} > 34`$, when $`\mathit{word} > \texttt{0xff}`$ and $`\mathit{size} > 33`$, or when $`\mathit{word} > \texttt{0xffff}`$ and $`\mathit{size} > 32`$. The target is then Bitcoin's decoding of $`\mathit{bits}`$, and is refused when it is zero or above the profile's limit:

| Profile | Limit (32 bytes, big-endian) |
| --- | --- |
| mainnet | 4 bytes of `00` then 28 bytes of `ff` |
| regtest | `7f` followed by 31 bytes of `ff` |
| signet and Mutinynet | `00000377ae` followed by 27 bytes of `00` |

### Retargeting

The bits a state at height $`n`$ expects of the header at height $`n + 1`$:

| Profile | Rule |
| --- | --- |
| regtest | Always `0x207fffff`. |
| mainnet, signet, Mutinynet | The previous header's bits, unless $`n + 1`$ is a multiple of the interval (2016 on mainnet and signet, 40,320 on Mutinynet), where they are the retarget of the previous bits below. |

At a retarget, `period` is the time of the first block of the period that contains the previous header (the state's `period` before the new header updates it), and the new bits are computed as Bitcoin Core's `CalculateNextWorkRequired` does, with no minimum-difficulty exception on any network:

1. $`\mathit{elapsed} = \mathtt{previous.time} - \mathit{period}`$ as a signed 64-bit integer, clamped to $`[302400, 4838400]`$.
2. $`\mathit{target} = \lfloor \mathrm{decode}(\mathtt{previous.bits}) \times \mathit{elapsed} / 1209600 \rfloor`$ in 256-bit integers, where $`\mathrm{decode}`$ is the decoding of [Targets](#targets) and 1,209,600 seconds is two weeks, on Mutinynet too (40,320 blocks of 30 seconds).
3. $`\mathit{target}`$ is replaced by the network's maximum attainable target when it is not below it: mainnet `00000000ffff` followed by 26 bytes of `00` (the target of `0x1d00ffff`), signet and Mutinynet `00000377ae` followed by 27 bytes of `00`.
4. The bits are the compact encoding of $`\mathit{target}`$, rounded down: with $`\mathit{size}`$ the number of bytes of $`\mathit{target}`$, the mantissa is the three most significant bytes ($`\mathit{target}`$ shifted left by $`8 \times (3 - \mathit{size})`$ when $`\mathit{size} \le 3`$); when the mantissa has bit `0x00800000` set it is shifted right by 8 and $`\mathit{size}`$ grows by 1; the bits are $`\mathit{mantissa} \mathbin{\mathrm{OR}} (\mathit{size} \ll 24)`$.

This is `CompactTarget::from_next_work_required` of rust-bitcoin (0.32), the code the reference runs, and equals Bitcoin Core's rule for these networks.

### Work

The work of a header is $`\mathrm{work}(\mathit{bits})`$, a `u128`. With $`e = \mathit{bits} \gg 24`$ and $`m = \mathit{bits} \mathbin{\mathrm{AND}} \texttt{0x00ffffff}`$: it is 0 when $`m`$ is 0, when the sign bit `0x00800000` is set, when a nonzero mantissa byte lies at or above byte 32 of the target, or when the target is zero; otherwise, with $`\mathit{shift} = 256 - 8 \times (e - 3)`$, it is 0 when $`\mathit{shift} < 0`$, else $`\lfloor 2^{\mathit{shift}} / m \rfloor`$, which saturates at $`2^{128} - 1`$. The mantissa is used as it is even when $`e < 3`$. This is not Bitcoin Core's `GetBlockProof`, and an implementation MUST use this formula, since the contract's required work depends on it.

The work the contract requires on top of the exit is $`W = \mathit{work\_depth} \times \mathrm{work}(\text{bits of the checkpoint's header})`$, `work_depth` from the Base, the product saturating at $`2^{128} - 1`$.

### Bounds

A contract's `max_headers` (in its Base) bounds the chain from the checkpoint through the block of the publication: the statement refuses when $`\text{publication height} - \text{checkpoint height} > \mathit{max\_headers}`$. The Base's own rules tie it to the contract's deadlines ([07-contract.md](07-contract.md)). The chain program's tree holds at most $`2^{32} - 1`$ blocks, and its work sum MUST NOT overflow a `u128`.

### The chain program

The chain program proves a header chain in batches. Each batch starts either from a start state (a checkpoint nothing authenticates) or from a chain a previous batch proved, adds headers one at a time by the rules above, and commits the chain so far.

The leaf of a block:

| Field | Size | Value |
| --- | --- | --- |
| `height` | 4 | `u32` |
| `hash` | 32 | The block hash |
| `state` | 32 | The commitment ([Commitment](#commitment)) of the state after the block |
| `work` | 16 | `u128` big-endian: the sum of `work(bits)` of the blocks after the chain's start, through this one |

Its digest is $`\mathrm{TH}(\texttt{"licash/chain/leaf"}, \mathrm{BE32}(\mathit{height}), \mathit{hash}, \mathit{state}, \mathrm{BE128}(\mathit{work}))`$ over those 84 bytes. The tree is binary with depth 32 ($`2^{32}`$ leaves). Leaf $`i`$ is the digest of the block at height $`\mathit{start} + i`$; a node is $`\mathrm{TH}(\texttt{"licash/chain/node"}, \mathit{left}, \mathit{right})`$; the empty leaf is $`E_0 = \mathrm{TH}(\texttt{"licash/chain/empty"})`$ (the tag alone, $`\mathrm{SHA256}`$ of its ASCII bytes), and $`E(l + 1) = \mathrm{node}(E(l), E(l))`$. The root is the root of the full tree with every leaf at or after the last block set to $`E_0`$. The frontier digest is $`\mathrm{TH}(\texttt{"licash/chain/frontier"}, \mathrm{BE32}(\mathit{count}), f_0, f_1, \ldots)`$ where $`f_l`$ is the root of the complete subtree of $`2^l`$ leaves in the decomposition of the first `count` leaves into complete subtrees (the highest level first from the left), one for each bit set in `count`, listed lowest level first. An opening of a block is its 32 siblings from the leaf up, an empty subtree where the tree has none: with index $`i`$, at each level bit 0 of $`i`$ set puts the sibling on the left, and $`i`$ is then shifted right by one. A leaf is appended by the usual incremental rule: the new leaf joins the subtrees of the frontier like a binary counter incremented by one.

The chain's journal, the program's public values, is 152 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `chain` | 32 | The id of the chain program itself ([Programs](#programs)) |
| `start` | 4 | `u32`, the height of the first block (leaf 0) |
| `count` | 4 | `u32`, the number of blocks, at least 1 |
| `root` | 32 | The tree's root |
| `frontier` | 32 | The frontier digest |
| `tip` | 32 | The commitment of the state after the last block |
| `work` | 16 | `u128`, the work of the blocks after the start |

A reader MUST refuse a journal of another length, a `count` of 0, or a $`\mathit{start} + \mathit{count} - 1`$ that overflows a `u32`. The height of the last block is $`\mathit{start} + \mathit{count} - 1`$.

The program's input is a batch:

| Field | Size | Value |
| --- | --- | --- |
| `chain` | 32 | The chain program's own id (a program cannot hold it as a constant of itself) |
| `from` | 1 | `0x01`: start; `0x00`: resume |
| start state | blob | Of a start: the checkpoint's bytes ([The checkpoint](#the-checkpoint)) |
| journal | blob | Of a resume: the journal of the chain so far, 152 bytes |
| tip state | blob | Of a resume: the checkpoint bytes of the state after its last block |
| tree | 4 + 32 per set bit | Of a resume: `u32` `count`, then $`f_l`$ for each bit set in `count`, lowest level first |
| `headers` | 4 + 80 each | `u32` count, then headers |

The program does the following, and halts with exit code 2 if the input does not decode and 4 if any check fails (no proof of either can be made):

1. Of a start: the chain is one block, the start, with `work` 0, and its leaf is added.
2. Of a resume: the journal MUST decode (152 bytes, `count` at least 1, $`\mathit{start} + \mathit{count} - 1`$ not overflowing a `u32`); its `chain` MUST equal the input's `chain`; the program verifies a proof of the program with that id whose public values hash to $`\mathrm{SHA256}(\text{journal bytes})`$ (SP1's `verify_sp1_proof`, deferred: SP1 checks it when the batch is proven, so no chain is taken on trust); the tip state's commitment MUST equal the journal's `tip`; the tree's digest and root MUST equal the journal's `frontier` and `root`; its count MUST equal the journal's `count`; and $`\mathit{start} + \mathit{count} - 1`$ MUST equal the tip state's height.
3. Each header is pushed by the rules of [Header rules](#header-rules), its work added to the sum, and its leaf appended.
4. The program commits the journal with the input's `chain`.

A chain may start anywhere: the statement requires the leaf at the Base's checkpoint to commit the Base's state, and every later leaf is that state after a header accepted by the rules above, which is what a chain checked from the checkpoint reaches.

## Records read from Bitcoin

**Reference:** `crates/licash/src/chain.rs` (`Inclusion`, `Activation`, `ActivationRef`, `TxReference`, `TxInclusion`, `Conflict`, `activation_script`, `activation_secret`), `crates/licash/src/recovery.rs` (`Filing`, `put_inclusion`, `tx_anchored`)

A claim shows facts of Bitcoin in its filing ([09-claim.md](09-claim.md)): that an activation is on the chain, that a transaction lock's transaction is included, or that a conflicting transaction is. The statement verifies them against the chain from the Base's checkpoint through the block of the publication ([The chain the claim is judged on](#the-chain-the-claim-is-judged-on)). Locks and their terms are in [06-locks.md](06-locks.md). Every verification below is of positive evidence only: a failed one makes the claim ineligible ([10-recovery.md](10-recovery.md)); it is never read as proof that the fact is absent.

### Inclusion

An inclusion shows a transaction in a block by a Merkle path. Its bytes, as the filing carries them:

| Field | Size | Value |
| --- | --- | --- |
| `transaction` | blob | The transaction without witness data |
| `index` | 4 | `u32`, its position in the block |
| `siblings` | 4 + 32 each | `u32` count, then the Merkle path from the leaf up |
| `coinbase` | blob | The block's coinbase, without witness data |
| `coinbase_siblings` | 4 + 32 each | `u32` count, then the coinbase's path |

A reader MUST refuse a count above the remaining bytes divided by 32.

To verify an inclusion at `height` on a chain, with the transaction byte limit `max_transaction_bytes` of the Base's limits ([07-contract.md](07-contract.md)), a verifier MUST check, in order:

1. The chain has a header at `height`. Else refused ("header missing").
2. Neither `transaction` nor `coinbase` is 64 bytes long.
3. Each of `transaction` and `coinbase` is at most `max_transaction_bytes` long, is a Bitcoin transaction, and is its own serialization without witness data (no marker, no flag, no witness).
4. The path has fewer than 32 siblings, and the coinbase's path has as many.
5. `index` is not 0, `index >> depth` is 0 (`depth` the number of siblings), the transaction is not a coinbase, and the coinbase is one (a single input spending the null outpoint).
6. The path folds to the header's Merkle root, for both: from the transaction's txid at `index`, and from the coinbase's txid at index 0. A fold hashes $`\mathrm{SHA256}(\mathrm{SHA256}(a \mathbin{\Vert} b))`$ of two 32-byte values, where at each level the running value is $`a`$ when the low bit of the index is 0, else $`b`$, and the index is then shifted right by one.

The txid of a transaction is $`\mathrm{SHA256}(\mathrm{SHA256}(\text{its bytes without witness data}))`$, in internal byte order.

### Activation

An activation publishes a secret on Bitcoin, activating the locks under it that have not expired. The output script that publishes `secret` (32 bytes) is 45 bytes: `0x6a 0x2b` then `LICASH-ACT\x01` then `secret`. A reader takes the secret only from a script of exactly that form.

An activation of a signature lock (graph id 22 and above) publishes a signature (64 bytes) instead. Its output script is 77 bytes: `0x6a 0x4b` then `LICASH-ACT\x02` then the signature. A reader takes the signature only from a script of exactly that form: the magic distinguishes the two, so that a script of one is never read as the other's. Reading the 64 bytes checks nothing of them.

A claim names an activation by its reference, 72 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `height` | 4 | `u32`, the block's height |
| `block_hash` | 32 | The block's hash |
| `txid` | 32 | The transaction's id |
| `output` | 4 | `u32`, the output's index |

To verify an activation against a chain, an `anchor` checkpoint (the filing carries it beside the inclusion, [09-claim.md](09-claim.md)) and a lock's terms, a verifier MUST check, in order:

1. The anchor's profile is the chain's, and the chain's block at the anchor's height has the hash of the anchor's header.
2. The terms' profile is the anchor's, the terms' checkpoint equals the anchor's commitment, the terms' expiry is above the anchor's height, the reference's height is above the anchor's height and below the terms' expiry, the chain's block at the reference's height has the reference's `block_hash`, and its confirmations are at least the terms' depth. Confirmations are $`\text{tip height} - \mathit{height} + 1`$, the tip being the last block of the chain judged on, which is the block of the publication.
3. The inclusion verifies at the reference's height, and the transaction's txid equals `txid`.
4. The transaction has an output `output` whose script is an activation script (of a signature lock, a signature activation script).
5. The secret satisfies the terms: for a hash lock its SHA-256 is the lock's hash, for a point lock it is a nonzero scalar $`t`$ with $`tG`$ the lock's point, and for a signature lock the signature is a BIP340 signature by the terms' key of the digest that names the id of the source the claim's activation record is of ([06-locks.md](06-locks.md)): the source id is the record's, and a signature that pays another lock's id does not pay this one.

### Transaction inclusion and conflict

A transaction lock names the transaction $`X`$ it is waiting for. A claim shows either that $`X`$ is on Bitcoin or that another transaction $`Y`$ spending an input of $`X`$ is. The block and id are a transaction reference, 68 bytes: `height` (4), `block_hash` (32), `txid` (32), the layout of the activation reference without `output`.

For both, a verifier MUST check against a chain, an anchor and the lock's terms, in order:

1. The anchor is on the chain as in step 1 of an activation.
2. The terms' profile is the anchor's, their checkpoint equals the anchor's commitment, their `start` is at or above the anchor's height, the reference's height is above `start` and below the terms' `expiry`, the chain's block there has the reference's hash, and its confirmations are at least the terms' depth.
3. The inclusion verifies at the reference's height and the transaction's txid equals the reference's.

Of an inclusion of $`X`$, the txid MUST also equal the terms' txid. Of a conflict, the filing carries $`X`$ without witness data as well: it MUST be a transaction (within the byte limit, without witness data, not a coinbase) whose txid equals the terms' txid, the included transaction's txid MUST differ from it, and some input of the included transaction MUST spend an outpoint one of $`X`$'s inputs spends. The check of a transaction lock's anchor for a default payment alone (no record shown) is: the anchor's profile and block as in step 1, the terms' profile and checkpoint as in step 2, and `start` at or above the anchor's height.

The parts of these records travel in three places, and no tagged record of them is a protocol message. The claim's transaction records carry the reference and its kind ([09-claim.md](09-claim.md)). The filing carries, per transaction lock, the anchor (a `blob` of the checkpoint's bytes), then the kind byte, the lock's transaction without witness data (of a conflict) and the inclusion ([09-claim.md](09-claim.md)). The hub's evidence of tag 5 carries, of a conflict, the anchor, $`X`$ without witness data, the reference and the inclusion ([10-recovery.md](10-recovery.md)). Of an activation, the claim carries the reference and the filing the inclusion and the anchor.

## The transactions the statement reads

**Reference:** `crates/licash-statement/src/lib.rs` (`Request`, `SlotSpend`, `Respond`, `requested`, `responded`, `carried_in_leaves`, `read_on`, `SLOT_VOUT`), `crates/licash-statement/src/btc.rs`, `crates/licash-hp/src/lib.rs` (`RequestKeys`, `contract`, `payout`)

The statement locates four transactions of a contract, each by the output it spends, and shows each in a block ([07-contract.md](07-contract.md) has the contract's transactions, [10-recovery.md](10-recovery.md) when each is sent). It reads the contract's deposit $`O_D`$ (the Base's 36-byte outpoint: the txid in internal byte order, then the output index as a little-endian `u32`).

| Transaction | Locates it by | Parsed from it |
| --- | --- | --- |
| Request | It spends output 0 of the funding transaction, which spends $`O_D`$ | The holder's one-time signatures on $`b`$ (4 bytes) and on $`E`$ (32 bytes), from its witness |
| Publication | It spends output 2 of the request (`SLOT_VOUT`) | The claim's bytes, from the leaf envelopes of its inputs |
| Response | It spends output 0 of the request | The hub's one-time signature on $`b'`$ (4 bytes), from its witness |
| Disclosure | It spends output 2 of the response; optional | The disclosed bytes, from the leaf envelopes of its inputs |

The grounds of the graph are the same for every graph id the chapter covers. The ids differ in what the claim and the disclosure mean ([09-claim.md](09-claim.md), [10-recovery.md](10-recovery.md)) and in one rule here: from id 17 on, a disclosure counts only in a block at most `publication_window` (a Base graph term) above the response's ([What the statement checks](#what-the-statement-checks)); at id 16 it counts in any block.

### Bitcoin transactions

A non-witness transaction is read as: version (4), a count of inputs (a Bitcoin compact size, at least 1; a zero count, which is a witness marker, is refused), each input (36 bytes of outpoint, a compact-size script length and the script, 4 of sequence), a count of outputs, each output (8 bytes little-endian value, a compact-size script length and the script), then 4 of lock time and no more bytes. A witness transaction is read with the marker and flag `0x00 0x01` after the version and, for each input in order, a compact-size item count and each item as a compact-size length and bytes, before the lock time. A compact size follows Bitcoin's (`0xfd`, `0xfe`, `0xff` prefixes for 2, 4, 8 bytes, little-endian); below graph id 23 it need not be minimal; from 23 (`MINIMAL_SIZES_FROM`) each must be as short as its value allows (a value below `0xfd` in one byte, below $`2^{16}`$ in three, below $`2^{32}`$ in five), as Bitcoin reads it, and an exit with any longer one is refused before it is read: as not posted if in a transaction of her request (its funding, the request and its block's coinbase) or of the publication (with its block's coinbase), not responded if in the response's or its coinbase, not disclosed if in the disclosure's or its coinbase. A count or length beyond the bytes that remain is refused. An outpoint is a txid in internal byte order then a little-endian `u32`.

A transaction's txid is that of its form without witness data, which is derived from the witness form by dropping the marker, flag and witness fields.

### In a block

A transaction is in a block, with its witness, when its path in the block's witness tree and the coinbase's path in the txid tree are shown. The input shows: the transaction (witness serialization), the block's header, the `index`, the `path` (siblings), the coinbase without witness data, its path `coinbase_path`, and the coinbase's witness reserved value `reserved` (32 bytes). A verifier MUST check all of these:

- Neither the transaction nor the coinbase is 64 bytes long, and the coinbase is a coinbase.
- The coinbase's txid folds along `coinbase_path` at index 0 to the header's Merkle root, and `path` has as many siblings as `coinbase_path`, fewer than 32.
- `index` is not 0 and `index >> depth` is 0.
- The coinbase has an output whose script has at least 38 bytes and starts `0x6a 0x24 0xaa 0x21 0xa9 0xed`; the last such output counts, and the 32 bytes after the prefix are the witness commitment.
- With $`w = \mathrm{SHA256}(\mathrm{SHA256}(\mathit{transaction}))`$ folded along `path` at `index` (the fold of [Inclusion](#inclusion)), $`\mathrm{SHA256}(\mathrm{SHA256}(w \mathbin{\Vert} \mathit{reserved}))`$ equals the commitment.
- The transaction parses as a witness transaction.

### The request

The request input also carries the funding transaction without witness data, which is not itself shown in a block. The statement requires the funding transaction to have an input spending $`O_D`$, and the request to be in its block with an input that spends outpoint (the funding's txid, output 0). The witness of that input, bottom item first, MUST have exactly 158 items: 134 for the signature on $`E`$, 20 for the signature on $`b`$, then 4 more (the two signatures of the 2-of-2, the script and the control block).

A one-time signature is a Winternitz signature of 4-bit digits. A signature on $`n`$ bytes has $`2n`$ message digits (each byte as its high nibble then its low nibble) and $`c(n)`$ checksum digits, with $`c(n)`$ the least $`c`$ such that $`16^c > 15 \times 2n`$: $`c(4) = 2`$, $`c(32) = 3`$. Its witness items are, for each digit in order, a hash item then a digit item. The digit of an item is read as the contract's script reads it: an item longer than 4 bytes, or any negative number except negative zero, fails; otherwise the item as a little-endian number whose sign is the top bit of the last byte (the empty item is 0, and negative zero `0x80` with zero bytes before it is 0), capped at 15. The signature on $`E`$ has 67 digits, the one on $`b`$ 10. The statement reads $`E`$ (32 bytes) and the word of $`b`$ (4 bytes, a big-endian `u32`) from the message digits only; the signature itself is checked against the holder's keys as the next paragraph says.

The holder's one-time keys (`RequestKeys`) are 20 bytes per digit, the end of each digit's chain: 10 keys for $`b`$ then 67 for $`E`$, 77 keys, 1,540 bytes. A Base binds $`\mathrm{TH}(\texttt{"licash/hp/request-keys"}, \text{the 10 keys of } b \mathbin{\Vert} \text{the 67 keys of } E)`$. The statement requires the witness to be signed under them: for each digit of $`E`$ and then $`b`$, the hash item hashed $`15 - \mathit{digit}`$ times with HASH160 ($`\mathrm{RIPEMD160}(\mathrm{SHA256}(x))`$) equals the key, and the checksum digits, read as a big-endian base-16 number, equal the sum of $`15 - \mathit{digit}`$ over the message digits.

### The response

The response MUST be in its block, with an input spending outpoint (the request's txid, output 0). The witness of that input has exactly 24 items: 20 for the hub's signature on $`b'`$ and 4 more. The statement reads $`b'`$'s word from the digits. The hub's signature is not verified by the statement (the contract's script verifies it; the hub runs the program and could sign any amount, so the word is read where the holder reads it, on Bitcoin).

### Words and amounts

A word is counted with the contract's payout, Lichen's (`lichen-payout`): `bits`, `low_bits` from the Base's graph and `rest`, the part of the cap past the binary outputs ([07-contract.md](07-contract.md)). $`\mathrm{count}(\mathit{word})`$ is the word, except that when $`\mathit{rest} > 0`$ and bit $`\mathit{bits}`$ is set it is $`\mathit{word} - 2^{\mathit{bits}} + \mathit{rest}`$. The statement counts the holder's $`b`$ with $`\mathrm{count}`$ (a bit beyond the payout's outputs only inflates her claim); the result MUST fit a `u32`. The hub's word is $`\mathrm{amount}(\mathit{word})`$: absent when a bit is set at or above $`\mathit{bits} + 1`$ (with $`\mathit{rest} > 0`$) or at or above $`\mathit{bits}`$ (with none), and $`\mathrm{count}(\mathit{word})`$ otherwise; an absent amount, or one that does not fit a `u32`, refuses the response. Bits below $`\mathit{low\_bits}`$ count but no output pays them.

### Carried bytes

The publication and the disclosure are shown in a block as in [In a block](#in-a-block) and MUST have an input spending the slot output. The bytes they carry are those of the leaf envelopes of all their inputs, in input order, concatenated. An input carries bytes when it spends by a taproot script path (BIP341): its witness, with an annex removed (a last item starting `0x50`, when at least two items precede it), has the control block last, the leaf script second to last, the control block's first byte $`\mathbin{\mathrm{AND}} \texttt{0xfe}`$ equal to `0xc0`, and a length of at least 33 with $`(\mathit{length} - 33)`$ a multiple of 32. The leaf script is an envelope when it is exactly:

```math
\texttt{0x20} \mathbin{\Vert} \mathit{key}\,(32) \mathbin{\Vert} \texttt{0xac 0x00 0x63} \mathbin{\Vert} \mathit{pushes} \mathbin{\Vert} \texttt{0x68}
```

that is, a push of an x-only key, `OP_CHECKSIG OP_FALSE OP_IF`, then only pushes, then `OP_ENDIF`. The bytes carried are the pushed values concatenated: `OP_0` pushes none, `OP_1NEGATE` (`0x4f`) the byte `0x81`, `OP_1` to `OP_16` (`0x51` to `0x60`) the byte 1 to 16, `0x01` to `0x4b` that many bytes, `OP_PUSHDATA1` (`0x4c`) one length byte then bytes, `OP_PUSHDATA2` (`0x4d`) a little-endian 2-byte length, `OP_PUSHDATA4` (`0x4e`) a 4-byte one; each push at most 520 bytes. A leaf script that is not an envelope, or has anything else among its pushes, carries nothing. The publication's carried bytes are the filing ([09-claim.md](09-claim.md)): no limit applies here other than the filing's own. A hub MUST shape the transactions so that these are the claim's bytes and the disclosure's bytes.

## The statement's input

**Reference:** `crates/licash-hp/src/lib.rs` (`HubInput`), `crates/licash-hp/src/headers.rs` (`ChainProof`), `crates/licash-statement/src/lib.rs` (`Exit`, `Request`, `SlotSpend`, `Respond`), `crates/licash-statement/src/codec.rs`, `crates/licash-chain/src/lib.rs` (`Opening`)

The statement program reads its input as one raw byte string (SP1's `read_vec`). Integers are big-endian. A `blob` is $`\mathrm{BE32}(\mathit{length}) \mathbin{\Vert} \mathit{bytes}`$; a `list` of fixed-size items is $`\mathrm{BE32}(\mathit{count}) \mathbin{\Vert} \mathit{items}`$, and a reader MUST refuse a count above the remaining bytes divided by the item size.

| Field | Size | Value |
| --- | --- | --- |
| `base` | blob | The Base's bytes ([07-contract.md](07-contract.md)); it MUST decode and validate |
| `exit` | variable | [The exit](#the-exit) |
| `evidence` | blob | The hub's evidence ([10-recovery.md](10-recovery.md)); its notes and signed spends MUST verify under the Base's keyset |
| `keys` | 1,540 | The holder's request keys: the 10 keys of $`b`$, then the 67 of $`E`$, 20 bytes each |
| `invalid` | 8 | `u64`: bit $`i`$ set when the hub flags item $`i`$ of the claim as invalid ([10-recovery.md](10-recovery.md)) |
| `chain` | variable | [The chain proof](#the-chain-proof) |
| `other_e` | 1 or 1 + 134 blobs | `0x00` for none, or `0x01` then 134 blobs of at most 20 bytes each: the items of the holder's other signature on $`E`$ |

Any other first byte of `other_e`, a blob of more than 20 bytes, or a byte after the last field is refused. `other_e` is present when the hub holds a second signature of hers on another $`E`$ ([What the statement checks](#what-the-statement-checks)).

### The exit

| Field | Size | Value |
| --- | --- | --- |
| `headers` | 4 + 80 each | The headers after the chain's tip ([The chain proof](#the-chain-proof)) |
| `request` | variable | The request |
| `publish` | variable | The publication |
| `respond` | variable | The response |
| `disclosure` | 1 or more | `0x00` for none, or `0x01` then a slot spend (the disclosure); any other byte is refused |

The request:

| Field | Size | Value |
| --- | --- | --- |
| `funding` | blob | The funding transaction without witness data |
| `tx` | blob | The request, witness serialization |
| `header` | 80 | The header of its block |
| `index` | 4 | `u32` |
| `path` | 4 + 32 each | The siblings in the witness tree |
| `coinbase` | blob | The block's coinbase without witness data |
| `coinbase_path` | 4 + 32 each | Its siblings in the txid tree |
| `reserved` | 32 | The coinbase's witness reserved value |

A slot spend (the publication and the disclosure) has these fields: `tx` (blob, the witness serialization), `header` (80), `index` (4), `path`, `coinbase` (blob), `coinbase_path`, `reserved` (32). The response has the same layout. For a contract of a graph id below 15 the slot spend had no `reserved` and carried nulldata; not specified here.

### The chain proof

| Field | Size | Value |
| --- | --- | --- |
| `journal` | blob | The chain program's journal, 152 bytes |
| `tip` | blob | The checkpoint bytes of the state after the journal's last block |
| `openings` | 4 + 1,156 each | `u32` count, then openings |

A count above the remaining bytes divided by 1,024 is refused. An opening:

| Field | Size | Value |
| --- | --- | --- |
| `height` | 4 | `u32` |
| `state` | 32 | The commitment of the state after the block |
| `work` | 16 | `u128`, the leaf's work |
| `header` | 80 | The block's header |
| `path` | 32 * 32 | The 32 siblings, from the leaf up |

The hub opens the checkpoint's block, the blocks of the request, the publication, the response and the disclosure, and every block that the judgment of the claim looks up (an activation's block, an anchor, an inclusion's block). It finds the last by running the judgment and opening the blocks it asks for until it asks for no more. The input's `exit.headers` are the headers after the chain's tip, which only add work on top.

## What the statement checks

**Reference:** `crates/licash-hp/src/lib.rs` (`decide_with`, `check_with`, `verdict`, `Refusal`), `crates/licash-hp/src/headers.rs` (`View::new`), `crates/licash-statement/src/lib.rs` (`read_on`, `holds`, `Reject`), `sp1/hp-guest/src/main.rs`

The program halts with exit code 2 when the input does not decode, and 4 when any check below fails; SP1's Groth16 binds an exit code of 0, so no proof of such a run exists. Otherwise it commits the public values. Chapter 10 defines what a claim is owed (`owed`); this chapter only uses it. The checks, in order:

1. The contract's graph is chained (always, for the ids covered), and the publication and the disclosure are slot spends of the leaf form (they carry `reserved`), a function of the Base alone.
2. The proof of the chain program whose public values are the `journal` is verified (the program's id is the one compiled into the statement, [Programs](#programs)).
3. The chain is read ([The chain the claim is judged on](#the-chain-the-claim-is-judged-on)): the journal decodes, its `chain` equals the compiled id, its `count` is positive; each opening's height lies in $`[\mathit{start}, \mathit{start} + \mathit{count})`$ and its leaf folds, at index $`\mathit{height} - \mathit{start}`$, to the journal's `root`; the checkpoint's block is opened and its `state` equals the Base's checkpoint commitment; the `tip` decodes as a checkpoint, its commitment equals the journal's `tip` and its height is the journal's last; each header of `exit.headers` is pushed to it by [Header rules](#header-rules), the work summed (an overflow refuses). Else refused.
4. The exit is read, in the order of the failures it answers: the request is in its block and spends the funding, which spends $`O_D`$, and its witness reads (else "posted"); $`b`$ counts and fits a `u32` (else "posted"); the publication spends the slot of the request and carries (else "posted"); the response spends output 0 of the request, its witness reads and its amount exists and fits a `u32` (else "responded"); $`b'`$ is 0 or below $`b`$, else the response conceded the claim; the disclosure, if any, spends the slot of the response (its txid from the response's transaction, which when a disclosure is present MUST be a bare transaction, else "responded") and carries (else "disclosed"); the headers of the request, the publication, the response and the disclosure are each the header of an opened block above the checkpoint's height (else "depth"); and the work above the last of these blocks (the highest) is at least $`W`$: the journal's `work` less the opened block's `work`, plus the work of the `exit.headers` (else "depth").
5. $`\mathrm{TH}(\texttt{"licash/hp/request-keys"}, \ldots)`$ of `keys` equals the Base's `holder_wots`, and the request's witness is signed under `keys` as above. Else the hub cannot prove.
6. If `other_e` is present: the contract's graph owes nothing to a doubly signed $`E`$ (every id covered), the evidence is empty and `invalid` is 0; the holder's request witness and `other_e` each are signatures on $`E`$ under the keys (134 items, hash chains and checksum valid); the two sets of message digits differ. The claim is then owed 0: the exit is read, but the claim is not judged and no chain through the publication is built; the remaining checks hold on that owed 0. Any failure refuses.
7. The chain the claim is judged on is built and the claim is judged ([The chain the claim is judged on](#the-chain-the-claim-is-judged-on)), by `owed` of [10-recovery.md](10-recovery.md), under the request $`(b, E)`$, with `invalid` as the flags, the evidence and the filing the publication carried. If the judgment looked up a block of the chain that no opening shows, the hub cannot prove, and the claim is not owed nothing for it. If the evidence does not prove, refused.
8. The response disclosed what the judgment needs: when the claim's disclosures are not all empty, the bytes the disclosure carried (none if there is no disclosure, or if the disclosure's block is more than `publication_window` above the response's, from graph id 17 on) MUST equal the disclosures' encoding of [10-recovery.md](10-recovery.md). Else refused.
9. The claim is owed at most $`b'`$. Else refused.
10. The program commits the public values ([Public values](#public-values)) and exits with code 0.

### The chain the claim is judged on

The judgment of a claim looks blocks up in a chain from the Base's checkpoint through the block of the publication: the checkpoint's own header, and the blocks of the openings with heights above the checkpoint's and at most the publication's. A lookup of a height outside that range finds no block, as in a chain that does not have it. A lookup inside the range of a block no opening shows is recorded, and makes the hub unable to prove (step 7). The statement also refuses when $`\text{publication height} - \text{checkpoint height} > \mathit{max\_headers}`$. Confirmations of a height are $`\text{tip height} - \mathit{height} + 1`$ with the publication's height as the tip.

### A holder's own check

A holder MAY decide natively, from the headers from the checkpoint through the publication's block, whether the hub's response stands: if $`b'`$ is not 0 and not below her request's amount, the response conceded the claim and she wins by contesting; else she computes `owed` and the disclosure check of steps 7 and 8 and accepts the response when the claim is owed at most $`b'`$. The statement is a deterministic function of these inputs, so a response a holder accepts this way is one the hub cannot prove otherwise.

## Public values

**Reference:** `crates/licash-statement/src/lib.rs` (`Contract`, `JOURNAL_LEN`, `Contract::journal`, `Contract::digest`), `crates/licash-hp/src/lib.rs` (`contract`, `C`), `crates/licash-contract/src/graph.rs` (`journal`), `crates/licash/src/base.rs` (`Base::digest`)

The statement commits 68 bytes (SP1's public values), a function of the Base alone:

| Field | Size | Value |
| --- | --- | --- |
| `c` | 4 | $`\mathrm{LE32}(0)`$: Licash names a contract by its Base's digest, so `c` is always 0 (little-endian) |
| `D` | 32 | $`\mathrm{TH}(\texttt{"licash/hp/word"}, \text{Base digest})`$, the word |
| `H` | 32 | $`\mathrm{TH}(\texttt{"lichen/hp/contract"}, \mathit{deposit}, \mathrm{BE32}(\text{checkpoint height}), \text{checkpoint hash}, \mathrm{BE128}(W))`$ |

In `H`: $`\mathit{deposit}`$ ($`O_D`$) is the Base's 36-byte deposit outpoint (the txid in internal byte order, then the output index as a little-endian `u32`), $`\text{checkpoint height}`$ and $`\text{checkpoint hash}`$ are those of the Base's checkpoint (the hash being the block hash of its header, in internal byte order), and $`W`$ is $`\mathit{work\_depth} \times \mathrm{work}(\mathit{bits})`$ of [Work](#work), 16 bytes big-endian. $`\text{Base digest}`$ is $`\mathrm{TH}(\texttt{"licash/base/v8"}, \text{Base bytes})`$, 32 bytes ([07-contract.md](07-contract.md)). Total $`4 + 32 + 32 = 68`$.

The comments of `sp1/hp-guest/src/main.rs` and `crates/licash-hp/src/lib.rs` write this as $`c \mathbin{\Vert} \mathrm{hash}(\texttt{"licash/hp/word"} \mathbin{\Vert} \text{Base digest}) \mathbin{\Vert} \mathrm{hash}(O_D \mathbin{\Vert} \text{checkpoint} \mathbin{\Vert} W)`$: the same layout, leaving out the tag `lichen/hp/contract` of the last hash and the byte orders above.

Each party recomputes the values from the Base: the holder to garble the contract's instances for them, the hub to check the proof it makes, the contract to verify it. The values do not name the programs, the chain program's id or the exit: the program's id is in the Base, and the claim, the response and the chain are read from Bitcoin by the program.

## Programs

**Reference:** `apps/contracts/src/lib.rs` (`SIGNET`, `SIGNET_GRAPH_21`, `SIGNET_GRAPH_20`, `SIGNET_GRAPH_19`, `CHAIN`, `trust`), `crates/licash-contract/src/opening.rs` (`Trust`, `program_for`, `MOCK_CHAIN`, `MOCK_SETUP`), `crates/licash/src/base.rs` (`Recipe`, `Base::check`), `sp1/build-guest.sh`, `sp1/hp-guest/chain.id`, `sp1/programs`, `docs/sp1.md`

A program is identified by a 32-byte id derived from its verifying key by SP1. The id of a statement program is its verifying key's hash as SP1's Groth16 proofs bind it (`vk.bytes32()`), written as 64 hexadecimal digits. The id of the chain program is its verifying key's eight words (`vk.hash_u32()`), each little-endian in the 32 bytes. Each program kept is the ELF `sp1/programs/<id>.elf`, built by `sp1/build-guest.sh` in SP1 6.10.0's build image (`ghcr.io/succinctlabs/sp1`, pinned by the digest in the script) from a commit's sources alone, offline; the same commit builds the same ELF and id on any machine, and `docs/sp1.md` names the commit each program was built from.

A contract's Base names the statement program (`recipe.program`) and the setup (`recipe.setup`, [Proof and setup](#proof-and-setup)).

### The programs in force

| Program | Id | Used by |
| --- | --- | --- |
| Chain | `51c887113f7e70209542e502ab5a780e93517422e65d7a46ebde4f4476e0b51d` | Every statement program below: it verifies proofs of this program alone |
| Statement | `00bfbfeff03201b7ef6a3af651b73b58de7f138b6e9c3bbf4234e4bf1968bb5a` | Graph ids below 20 |
| Statement | `008569027fa35b1ef3e1153371b470b35df11ab9d0ec2073b48086c1e6234854` | Graph id 20 |
| Statement | `00a4c02f89eb761676603b3767ac50b7c65cd503b7c9c2077ad2a23f44828324` | Graph id 21 |
| Statement | `00959fd81f8585437868783b726f684b2751d1703cf773a2facff59a938adad8` | Graph id 22 |
| Statement | `00a51b6997b1c83ef38f4183053d494663a65e68ac12bf287ea1c25887ab1a30` | Graph id 23 |
| Statement | `00f6c4be28cf82dc4d7ef7c9cd3005d331277046b4a693b142a05f633a5d0554` | Graph ids 24 and 26 (the program hubs open new contracts under) |

These are the ids on signet and Mutinynet (one set serves both: the program reads the profile of the checkpoint, and the Base's digest binds it). A contract is proven with the program its Base names for as long as it lives, so older programs stay. Mainnet has none: a build opens no contract there. On regtest the mock authority is used ([Mock](#mock)).

`sp1/build-guest.sh NAME` writes the program it builds to `sp1/guests/NAME.elf` and its id to `sp1/guests/NAME.id`. That directory is build output and not part of the repository, and an id found there is in force only if it is one of those above. A build from the current sources gives none of them: `crates/licash` changed after the programs in force were built, and every program links it, so the same program built today has another id (`docs/sp1.md`). No contract names that id and no statement verifies it. The chain id in force is the one in `sp1/hp-guest/chain.id`, the one `CHAIN` holds. `build-guest.sh chain` refuses, unless `LICASH_CHAIN_ID_UPDATE=1`, a build whose id is not the one in `sp1/hp-guest/chain.id`, because a new chain is a chain no statement built with the old id verifies.

### Binding the statement to the chain program

The chain program's id is compiled into each statement program as a constant (the contents of `sp1/hp-guest/chain.id`, 64 hexadecimal digits, read as 32 bytes, then as eight little-endian words). The statement program verifies a compressed proof of the chain program with those words and public values hashing to $`\mathrm{SHA256}(\text{journal bytes})`$, and requires the journal's `chain` field to equal it. So the chain program's id is part of the statement program's id: a different chain program is a different statement program, and a party that trusts a statement program's id trusts the chain id compiled into it. The chain program, in turn, verifies the proof of the batch before it by the `chain` id of its input and its journal, so every batch of a chain is of one program. A proof of the chain program verifies under the recursion of the SP1 release that made it: a release that changes it is a new chain, proven from its start.

### What a party trusts

Each party carries a table of programs by graph id and a setup digest, fixed by its release (`Trust`). A quote does not name a program: it names a graph id ([08-opening.md](08-opening.md)). Both parties derive the Base from the quote and the holder's Open, writing into it the program their own table names for that graph id (`program_for`: the row of the table above whose range holds the id) and the setup digest of the Open (her own key's if the Open carries one, else the one the party trusts). A party MUST refuse a Base that differs from the one it derives, and, before it garbles or funds, MUST check that the Base's `recipe.program` equals the program its own table names for the Base's graph id and that its `recipe.setup` equals the setup it trusts (`Base::check`), and that the funding still lets the holder request in time. A party also refuses an opening whose trust (mock or genuine) differs from its own. A party also refuses a graph whose rules its program does not read: a table records which features its program decides (the compact and lean filings, the chain, own claims, leaf envelopes, the doubly signed $`E`$, the disclosure window, the slim graph, the transaction locks, the point locks, the signature locks), and a quote of a graph id that needs one the program lacks is refused. A party whose table names no program that reads the signature locks refuses a quote of graph id 22 or above, and a hub quotes one only when its program does ([08-opening.md](08-opening.md)).

A party that does not trust the ids above rebuilds each program from the commit `docs/sp1.md` names, compares the ids, and installs its own table. A program that accepts anything would let the hub void any claim, and a program built from other sources is another id.

A hub MUST keep every program of its live contracts (each as `sp1/programs/<id>.elf`): one lacking a program cannot prove any contested claim of the contracts opened under it.

An independent implementation of the statement is a different program with a different id, and works only with parties whose tables name it. The programs above are the ones other parties' tables hold.

## Proof and setup

**Reference:** `crates/licash-contract/src/graph.rs` (`kind`), `crates/licash-contract/src/opening.rs` (`Trust`, `setup_of`, `MOCK_SETUP`), Lichen's `crates/babe/src/sp1.rs` and `statement.rs` (`setup_digest`, `Key`, `Kind`, `seal`, `public_inputs`), `docs/sp1.md` ("Setup trust")

The proof system is SP1 (Succinct's zkVM), at the release this repository pins (6.10.0). The hub proves the statement program with the exit's input and wraps the proof in Groth16 over BN254. SP1's bytes of that proof are 356 bytes: a 4-byte selector (the first four bytes of $`\mathrm{SHA256}`$ of the Groth16 verifying key), the exit code (32 bytes, zero), the recursion root of the release (32 bytes), the nonce (32 bytes, zero), then the 256-byte seal. The contract takes the seal: three points $`A`$, $`B`$, $`C`$, each coordinate 32 bytes big-endian, with $`B`$'s coordinates as `x.c1, x.c0, y.c1, y.c0`, as gnark and Solidity write them; a party MUST refuse a seal whose selector is another key's, whose exit code or nonce is not zero, or whose recursion root is not the release's. Lichen's contract checks the proof under the public inputs fixed at opening, none read from the proof: the program's id, the $`\mathrm{SHA256}`$ of the 68 public values with its top three bits cleared, the exit code 0, the recursion root and the nonce 0. A hub that proves with another program, or other public values, produces a proof the contract does not accept.

On BLS12-381 (graph id 26) the programs are the same, and the Groth16 wrap is that of succinctlabs/sp1#3086 at the commit this repository pins, under that release's recursion root. SP1's bytes of the proof are 484, laid out as above, and the seal is the last 384: the same three points in the same order, each coordinate 48 bytes. The hub's prover for it is a build of its own, `licash-sp1-bls12-381` (`docs/sp1.md`). BLS12-381 contracts are experimental and not for production: SP1's Groth16 wrapper on BLS12-381 is an open pull request (succinctlabs/sp1#3086, pinned by commit in `sp1/host`), there is no public trusted setup for it yet, hubs accept graph 26 only with mock proofs (but in an experiment on regtest alone, `--contracts-experimental-bls12-381` given to both hub and holder, under the genuine programs and her own setup), and the modified garbling has had no external audit. BN254 contracts are unchanged.

### The setup

Groth16 needs a setup whose secret randomness must stay unknown: whoever knew it could forge a proof the contract accepts and cut a holder's payout. The public setup is SP1's, for its circuit v6.1.0, on BN254. On BLS12-381 SP1 has published none: a contract on it needs a holder's own setup or the mock authority. A contract names the setup its proofs verify under by its digest, `recipe.setup`: $`\mathrm{SHA256}(\text{Groth16 verifying key bytes} \mathbin{\Vert} \text{recursion root})`$. For SP1's public setup this is Lichen's `setup_digest`, `b577d1e1ba2b52d635d27e2887916d1b1bbe6cde172b7d7bca51551cd031846b` at the pinned revision. A build linking another SP1 release has another digest, and refuses the contracts of this one.

A holder who trusts no ceremony makes a setup of her own for the same circuit ([08-opening.md](08-opening.md) for the routes: the Open carries her key, and the hub checks the transcript she uploads before it opens). The key is in gnark's encoding, 492 bytes on BN254 (732 on BLS12-381, its G1 points 48 bytes and G2 points 96, [08-opening.md](08-opening.md#how-a-setup-is-named)): $`\alpha`$ (G1, 32), $`\beta`$ (G1, 32 and G2, 64), $`\gamma`$ (G2, 64), $`\delta`$ (G1, 32 and G2, 64), $`\mathrm{BE32}(6)`$, six G1 points (32 each) of the five public inputs, and two zero counts of commitments (4 each). Its digest is the same formula, and the contract's proofs verify under it, never under SP1's key; the seal's selector is then $`\mathrm{SHA256}(\text{her key bytes})[..4]`$. A key is accepted only when it is gnark's one encoding of a key with five public inputs and no commitments, every point on its curve, in its subgroup and not zero, with $`\beta`$ and $`\delta`$ in G1 matching their G2 forms. These checks make the key well-formed and not SP1's circuit's: taking one is trusting its setup. The statement and its public values are the same under either setup.

### Mock

On regtest the contract opens under a mock authority (`Trust::mock`): the program id is 32 bytes of `0x0b`, the chain program's 32 bytes of `0x0c`, and the setup digest 32 bytes of `0x0d`. No program runs for the chain, and a mock proof is anyone's: a Groth16 proof of a toy circuit whose public input is $`\mathrm{SHA256}(\text{public values})`$ read as a little-endian integer reduced modulo the field, under keys from a fixed seed, so that the same journal always has the same proof. A mock proof says nothing of the claim: it tests the protocol, not the statement.
