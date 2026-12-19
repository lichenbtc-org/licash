# The claim

This chapter covers the claim a holder files when she recovers on Bitcoin: its items and sources, the hold signatures, the claim digest $`E`$ her request commits to, the bytes she publishes in each format and how those bytes sit in a Bitcoin transaction. Read [01-primitives.md](01-primitives.md) and [02-notes.md](02-notes.md) first. The contract and its one-time keys are [07-contract.md](07-contract.md), the certificate's bytes are [06-locks.md](06-locks.md), the evidence against a claim and what it is owed are [10-recovery.md](10-recovery.md), and the proofs from the header chain that the published bytes carry are [11-statement.md](11-statement.md). Test vectors for this chapter are in [vectors/09-claim.json](vectors/09-claim.json) and [vectors/09-claim-carriers.json](vectors/09-claim-carriers.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash/src/claim.rs` (`UnsignedClaim`, `MAX_ITEMS`), `crates/licash/src/request.rs` (`Request`), `crates/licash/src/recovery.rs` (`Publication::bind`, `two_claims_void`)

A claim says: these notes, opened here, are mine, and of their value I recover $`b`$ (whole satoshis) through this contract. It lists the notes (the items), the spends and locks that some of them are outputs of (the sources), the activations and transaction facts it advertises about locks, and one hold signature for each note it names. It is for one contract: it binds the contract's Base digest and deposit, and a proof about one claim is of no use for another.

A contract has one claim. The holder signs her request on Bitcoin before she publishes anything: it carries her one-time signatures on the amount $`b`$ and on the claim digest $`E`$ ([07-contract.md](07-contract.md) gives the keys and the transactions). Later she publishes a claim whose digest is $`E`$ and whose amount is $`b`$: a publication whose digest or amount differs is no claim of that request. She cannot change the claim after the request is signed.

A holder MUST NOT sign two different digests with her request's one-time key on $`E`$, in this contract's request or in another request built on the same key. In a contract of graph id 16 or above (`two_claims_void`, which is $`\mathit{id} \ge \mathtt{PI1\_ALONE\_FROM}`$, true of every graph the reference builds) the hub may show its statement a second signature of that key on another $`E`$ (the signature's items from the witness of another request), and then the claim is owed nothing, even if only one of the two requests ever confirms, because a reorganization may mine either. Below graph id 16 the rule does not exist, and the reference builds no such contract. A backup made before a recovery started cannot show that the key is unused, so a wallet restored from one MUST start a new recovery and MUST NOT file a second claim for the same key.

A publication binds to a request by these checks, which a verifier MUST make (`Publication::bind`):

- The publication's Base digest is the Base's digest, its deposit is the Base's deposit, its cap is the Base's cap, and its keyset id is the Base's note keyset id.
- Its amount is the request's $`b`$.
- Its digest $`E`$ (computed as in [The claim digest](#the-claim-digest)) is the request's $`E`$.

## Items

**Reference:** `crates/licash/src/claim.rs` (`Item`, `Branch`, `Item::encode`), `crates/licash/src/recovery.rs` (`Publication::decode`, `eligible`, `item_valid`)

A claim has 1 to 64 items (`MAX_ITEMS`). An item opens one note: it names the note's identity $`P \mathbin{\Vert} Q`$ (64 bytes, [02-notes.md](02-notes.md)), its amount $`v`$ in msat and its blinding $`s`$, so that $`C = v \cdot X_v + m \cdot X_m + s \cdot G`$. What makes the amount the note's depends on the kind. The order of the items is the order the holder writes them, it is part of $`E`$, and it is not sorted.

Every item starts with these 105 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `kind` | 1 | `0x00` settled, `0x01` pending, `0x02` funded. |
| `message` | 64 | $`P \mathbin{\Vert} Q`$, both valid x-only keys. |
| `v` | 8 | `u64`, the amount in msat. |
| `s` | 32 | scalar, the blinding, below $`n`$. |

The kinds then continue as follows. The same bytes are hashed into $`E`$ and published.

| Kind | Meaning | Bytes after the 105 | Total |
| --- | --- | --- | --- |
| Settled (`0x00`) | A note the hub issued: its issuance proves the amount. | none | 105 |
| Pending (`0x01`) | Output `index` of the branch `branch` of the source `source`, the amount that source's output commits to. | `source` (32), `branch` (1: `0x00` Pay, `0x01` Refund), `index` (4, `u32`), `flag` (1: `0x00` no preimage, `0x01` preimage), then if the flag is `0x01` the `preimage` (32) | 143 or 175 |
| Funded (`0x02`) | A note the holder funded the contract with herself: it opens output `index` of the funded outputs the Base commits to ([07-contract.md](07-contract.md)), whether or not the hub issued it. | `index` (4, `u32`) | 109 |

A reader MUST refuse a kind byte, a branch byte or a flag byte outside the values above, and a `message` that is not two valid x-only keys.

### What makes the items well formed

A claim is refused unless all of these hold. They are the checks of `UnsignedClaim::with_tx`, in the reference's order where it is observable.

- The amount $`b`$ is not zero, is at most the Base's cap, and there is at least one and at most 64 items.
- Every item's $`v`$ is below $`2^{48}`$ and its $`s`$ is a scalar below $`n`$.
- No two items have the same $`P \mathbin{\Vert} Q`$.
- No two funded items have the same `index`, no two pending items have the same `(source, branch, index)`, and each pending item's `source` is a source of the claim.
- All pending items of one source have the same branch.
- A pending item of a transaction lock has no preimage (either branch). A pending item of a point lock is Pay with a preimage $`z`$ that pays the lock's terms, or Refund with none ([06-locks.md](06-locks.md) says what pays a lock). A pending item of a signature lock has no preimage (either branch): its Pay is owed by an activation record, and what pays it is a signature, which an item does not carry. A pending item of a hash lock is Pay with a preimage that pays the lock's terms, or Refund with none.
- A pending item of a plain source is Pay with no preimage, and every input of that source is a settled item of the claim.
- The amount $`b`$ is at most the whole satoshis of the sum of the amounts, in msat, of every item that is not of a plain source: $`b \le \lfloor \mathit{sum} / 1000 \rfloor`$, the sum taken without wrapping. The items of a plain source are the fallbacks: they are not counted.
- Every source is named by at least one pending item.
- For every source that is not plain, none of its inputs is an item of the claim and none is an input of another such source.
- The claim's hold authorizations are exactly the items' identities together with the inputs of every source of her own notes ([Hold signatures](#hold-signatures)).

What a verifier checks beyond this (that the opening matches the commitment of the output the item names, that a settled note was issued, that an activation is on the chain, what the claim is owed) is decided by the hub's statement and its evidence in [10-recovery.md](10-recovery.md) and [11-statement.md](11-statement.md). In short: a pending item must open the source's output named by its branch and index (the proposal's outputs for Pay, the lock's refund outputs for Refund), a funded item must open the funded output at its index with that output's public amount, and an item's hold signature must verify under its $`Q`$.

## Sources and references

**Reference:** `crates/licash/src/claim.rs` (`Source`, `OwnTerms`, `Source::reference_bytes`), `crates/licash/src/source.rs` (`Certificate`, `Metadata`, `input_root`, `metadata_root`), `crates/licash/src/recovery.rs` (`MAX_CERTIFICATE_BYTES`)

A source is the spend or lock whose outputs the pending items name. A claim carries one source for each distinct spend or lock its pending items refer to. A writer MUST list the sources in strictly increasing order of the source id (32 bytes, compared as bytes), once each, and $`E`$ is computed over that order ([The claim digest](#the-claim-digest)). **Reference default:** `UnsignedClaim` sorts the sources it is given by id when it builds the claim, and joins two of one id with the same unsigned metadata into one (two of one id with different metadata refuse the claim), so that the order a caller gives them in never changes $`E`$; it is the decoder of a publication that refuses sources out of order or repeated, as bytes that are not canonical (step 6 of [What a reader checks](#what-a-reader-checks)), because it compares the bytes with the encoding of the claim it built. A source states which notes it spends (its inputs, as identities $`P \mathbin{\Vert} Q`$, nonempty, in strictly increasing byte order) and, of a lock, its terms. There are five kinds, by their byte:

| Kind | Byte | Meaning |
| --- | --- | --- |
| Plain | `0x00` | A payment the holder signed and does not know to be complete. Its pending items are Pay fallbacks: worth nothing by themselves, they stand in for the inputs, which the claim holds as settled items, if the hub shows the payment released. Carries its id and inputs. |
| Own inputs, hash lock | `0x01` | A hash lock of the holder's own notes that the hub never certified. Carries id, inputs and the lock's terms of a hash lock (73 bytes, [06-locks.md](06-locks.md)). |
| Admitted | `0x02` | A hash, point, signature or transaction lock the hub certified: carries the certificate. Its terms and inputs are the certificate's. |
| Own inputs, point lock | `0x03` | As `0x01`, with the terms of a point lock (74 bytes). A publication decodes it only in the Tx format, and a claim naming any point lock is ineligible below graph id 21 ([The published bytes](#the-published-bytes)). |
| Own inputs, signature lock | `0x04` | As `0x01`, with the terms of a signature lock (105 bytes). A publication decodes it only in the Tx format, and a claim naming any signature lock is ineligible below graph id 22 ([The published bytes](#the-published-bytes)). |

A transaction lock is never of her own notes: its source is admitted or it is not claimed.

### The reference bytes

The bytes that stand for a source in $`E`$ (`reference_bytes`) are:

| Field | Size | Value |
| --- | --- | --- |
| `kind` | 1 | As above. |
| `id` | 32 | The source id. |
| `count` | 4 | `u32`, the number of inputs. Not for an admitted source. |
| `inputs` | 64 each | $`P \mathbin{\Vert} Q`$ of each input. Not for an admitted source. |
| `terms` | 73, 74 or 105 | The terms of the lock of her own notes. Only for kinds `0x01`, `0x03` and `0x04`. |

An admitted source is its kind byte and id alone: its inputs and terms are hashed in the metadata root ([The claim digest](#the-claim-digest)). A claim built from a source of the same id given twice, identical in every field except an admitted source's signature, counts it once, but a publication that repeats a source is refused as not canonical. Two different descriptions of one id are refused, even when both are signed.

### The certificate

An admitted source carries the hub's certificate: the bytes of [06-locks.md](06-locks.md) (`LICASH-SRC\x03` for a hash lock, `\x04` for a transaction lock, `\x05` for a point lock, `\x06` for a signature lock), at most 8,192 bytes. A claim is refused if a certificate does not verify under the claim's keyset. The certificate's signature and its tag are not hashed into $`E`$: its metadata is, and two valid signatures on the same metadata give the same $`E`$. The metadata of an admitted source, hashed in $`E`$, is (`Metadata::unsigned_bytes`):

| Field | Size | Value |
| --- | --- | --- |
| `keyset` | 32 | The note keyset id. |
| `source` | 32 | The source id. |
| `count` | 4 | `u32`, the number of inputs. |
| `inputs` | 64 each | $`P \mathbin{\Vert} Q`$, strictly increasing. |
| `terms` | 73, 77, 74 or 105 | The lock's terms: hash lock, transaction lock, point lock, signature lock. |

### How items refer to sources

A pending item names its source by id, a branch and an `index`. For Pay, the `index` is the position of the output among the source's outputs; for Refund, among the lock's refund outputs. A funded item names no source: its `index` is a position in the funded outputs of the Base, which the filing's witness lists ([The filing](#the-filing)).

## Activation and transaction records

**Reference:** `crates/licash/src/claim.rs` (`ActivationRecord`, `TxRecord`, `TxFact`), `crates/licash/src/chain.rs` (`ActivationRef`, `TxReference`)

A claim advertises what it relies on from Bitcoin about a lock. An advertisement earns nothing until its witness verifies on the chain the statement reads ([11-statement.md](11-statement.md)); the claim carries only the reference.

### Activation records

An activation record says that the lock's secret was published on Bitcoin, which makes the Pay branch of a certified hash or point lock owed, or, of a signature lock, that a signature that pays its terms for its source id was ([11-statement.md](11-statement.md#activation)). Each is 104 bytes, in strictly increasing order of `source`:

| Field | Size | Value |
| --- | --- | --- |
| `source` | 32 | The source id. |
| `height` | 4 | `u32`, the block's height. |
| `block hash` | 32 | The block's hash. |
| `txid` | 32 | The transaction's id. |
| `output` | 4 | `u32`, the output of the transaction that records the secret. |

A claim is refused if the records are not in strictly increasing source order, or if a record's source is not an admitted source with hash, point or signature terms whose branch in the claim is Pay.

### Transaction records

A transaction record says what the claim advertises of the transaction $`X`$ of a transaction lock: that $`X`$ was included (which owes the Pay early), or that a transaction $`Y`$ spending an input of $`X`$ was included (which owes the Refund). Each is 101 bytes, in strictly increasing order of `source`:

| Field | Size | Value |
| --- | --- | --- |
| `source` | 32 | The source id. |
| `kind` | 1 | `0x00` included (the Pay branch), `0x01` conflicted (the Refund branch). |
| `height` | 4 | `u32`. |
| `block hash` | 32 | The block of $`X`$ (included) or of $`Y`$ (conflicted). |
| `txid` | 32 | The id of $`X`$ or of $`Y`$. |

A claim is refused if the records are not in strictly increasing source order, if a record's source is not an admitted transaction lock, or if the branch of that source in the claim is not the branch of the record's kind. A claim has at most one record for a source. A claim may advertise no record for a transaction lock.

Records are written and hashed only of a claim that has a transaction lock (the digest) and only in the transaction format (the publication).

## Hold signatures

**Reference:** `crates/licash/src/hold.rs` (`Context`, `Context::signing_digest`, `Record`, `Envelope::sign`, `authorization_root`, `CONTEXT_BYTES`), `crates/licash/tests/hold.rs`

Each note a claim names is authorized by its hold key $`Q`$, a BIP340 key of the holder ([02-notes.md](02-notes.md): its secret is $`b_h + \text{hold tweak}`$, and a signer negates it if the point has an odd y). That signature is the whole of the authority to recover the note: no ownership of the spend key is checked. A claim needs one record for each item's identity and one for each input of a source of her own notes (kinds `0x01`, `0x03` and `0x04`); an input of an admitted or a plain source needs none.

### The hold root

The hold set is the identities that need a record, in strictly increasing byte order of $`P \mathbin{\Vert} Q`$, with no duplicates. Its root is:

```math
\mathit{hold\_root} = \mathrm{TH}(\texttt{"licash/hold-set/v2"}, \mathrm{BE32}(n) \mathbin{\Vert} \mathit{message}_1 \mathbin{\Vert} \ldots \mathbin{\Vert} \mathit{message}_n)
```

with each $`\mathit{message}_i`$ the 64 bytes $`P \mathbin{\Vert} Q`$. A set larger than the opening's `max_authorizations` is refused ([Limits](#limits)). The root does not contain the signatures, so $`E`$ can be computed before they are made.

### The context

The context binds a signature to one contract and one claim. It is 104 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `base` | 32 | The Base digest. |
| `deposit` | 36 | The deposit outpoint of the Base ([07-contract.md](07-contract.md)). |
| `amount` | 4 | `u32`, the claim's amount $`b`$. |
| `E` | 32 | The claim digest. |

### What is signed

The message of a record is 32 bytes, binding the note as well as the claim, so that a signature under a $`Q`$ that appears in more than one note is not a signature for another note:

```math
\mathit{digest} = \mathrm{TH}(\texttt{"licash/hold-note-authorization/v2"}, \mathit{context} \mathbin{\Vert} \mathit{message})
```

with $`\mathit{context}`$ the 104 bytes above and $`\mathit{message}`$ the note's 64 bytes $`P \mathbin{\Vert} Q`$. The record is the BIP340 signature of $`\mathit{digest}`$ under the x-only key $`Q`$ ([01-primitives.md](01-primitives.md)). A signer MUST refuse a key whose x-only public key is not the $`Q`$ of the note it signs for, and a zero key.

A record is the note's $`P \mathbin{\Vert} Q`$ with the signature (64 bytes). It verifies when the signature verifies for $`Q`$ under the digest of the claim's context. How records are written is in [The publication](#the-publication).

### What it commits its signer to

A record is the signer's word that the note is given up for this claim of this contract. A key that signs a second claim of the same note anywhere is evidence against both: the hub keeps the records of the claims it sees and cites a record of another claim against a claim that holds the note ([10-recovery.md](10-recovery.md)). From graph id 12 (`OWN_CLAIMS_FROM`) a record of the holder's own earlier claim in the same contract is no evidence against the claim that replaces it; before graph id 12 any other claim of the note is. Who knows a note's public fields, as its payer does, cannot sign for it. Exporting the hold root delegates this authority for every note paid to the address.

## The claim digest

**Reference:** `crates/licash/src/claim.rs` (`UnsignedClaim::with_tx`), `crates/licash/src/source.rs` (`metadata_root`, `input_root`), `crates/licash/tests/claim.rs` (`the_e_formula_counts_and_binds_every_item`)

$`E`$ is 32 bytes. A verifier recomputes it from the published claim and MUST compare it with the request's. Every `count` below is a `u32` (4 bytes, big-endian) and every root is $`\mathrm{TH}(\mathit{tag}, \mathit{bytes})`$ (SHA-256 of the tag's ASCII bytes followed by the bytes, with no length and no terminator) over the single byte string described: the count, then the elements' bytes concatenated, in the order given. No Merkle tree is used: there are no leaf or node hashes, and an empty list is the root of $`\mathrm{BE32}(0)`$ alone.

| Root | Tag | Input |
| --- | --- | --- |
| `items_root` | `licash/claim-items/v3` | `count` of items, then each item's bytes ([Items](#items)), in the claim's order. |
| `references_root` | `licash/claim-source-references/v2` | `count` of sources, then each source's reference bytes ([Sources and references](#the-reference-bytes)), in strictly increasing source id order. |
| `metadata_root` | `licash/claim-sources/v2` | `count` of admitted sources, then each one's `unsigned_bytes` ([The certificate](#the-certificate)), in strictly increasing source id order. |
| `activations_root` | `licash/claim-activations/v2` | `count` of activation records, then each record's 104 bytes, in strictly increasing source id order. |
| `tx_root` | `licash/claim-tx-records/v1` | `count` of transaction records, then each record's 101 bytes, in strictly increasing source id order. |
| `hold_root` | `licash/hold-set/v2` | As in [The hold root](#the-hold-root). |

The body root is $`\mathrm{TH}(\mathit{tag}, \mathit{base}, \mathit{deposit}, \mathit{keyset}, \mathrm{BE32}(b), \mathit{items\_root}, \mathit{references\_root}, \mathit{metadata\_root}, \mathit{activations\_root})`$, with a ninth part `tx_root` appended when any source of the claim is a transaction lock:

| Part | Size | Value |
| --- | --- | --- |
| `base` | 32 | The Base digest. |
| `deposit` | 36 | The deposit outpoint. |
| `keyset` | 32 | The note keyset id ([02-notes.md](02-notes.md)). |
| `b` | 4 | `u32`, the claim's amount. |
| `items_root` | 32 | |
| `references_root` | 32 | |
| `metadata_root` | 32 | |
| `activations_root` | 32 | |
| `tx_root` | 32 | Only if a source is a transaction lock. |

The tag is `licash/claim-body/v3` without `tx_root` and `licash/claim-body/v4` with it. A claim that names a transaction lock uses `v4` even if it advertises no transaction record (then `tx_root` is the root of $`\mathrm{BE32}(0)`$). Finally:

```math
E = \mathrm{TH}(\texttt{"licash/claim/v4"}, \mathit{body\_root}, \mathit{hold\_root})
```

The `count` of `references_root` is the number of distinct sources, and the inputs of every source are listed in strictly increasing order of $`P \mathbin{\Vert} Q`$. Nothing else enters $`E`$: not the certificates' signatures, not the hold signatures, not the witnesses of the filing and not the cap. The test `the_e_formula_counts_and_binds_every_item` pins the formula for a claim of settled items.

## The published bytes

**Reference:** `crates/licash/src/recovery.rs` (`Format`, `Publication::to_bytes`, `Publication::decode`, `Filing`, `Witness`, `MAX_PUBLICATION_BYTES`, `MAX_CERTIFICATE_BYTES`, `COMPACT_FROM`, `LEAN_FROM`, `TX_LOCK_FROM`, `POINT_LOCKS_FROM`, `SIGNATURE_LOCKS_FROM`)

What the holder publishes on Bitcoin is the filing: the publication $`P`$ (the claim and its hold signatures) followed by the public witness that lets the hub's statement evaluate the claim. The format is fixed by the contract's graph id (the `id` of the Base's graph terms, [07-contract.md](07-contract.md)), so that a contract is read by the same codec for as long as it lives. A reader MUST refuse bytes of another format's prefix.

| Format | Graph ids | Publication prefix | Filing prefixes (plain, anchored, funded) |
| --- | --- | --- | --- |
| Legacy | below 9 | `LICASH-P\x02` | `LICASH-F\x01`, `\x02`, `\x03` |
| Compact | 9 | `LICASH-P\x03` | `LICASH-F\x11`, `\x12`, `\x13` |
| Lean | 10 to 19 | `LICASH-P\x03` | `LICASH-F\x11`, `\x12`, `\x13` |
| Tx | 20 and above | `LICASH-P\x04` | `LICASH-F\x21`, `\x22`, `\x23` |

Each prefix is 9 bytes: the 8 ASCII bytes `LICASH-P` or `LICASH-F`, then one byte. The reference builds contracts of graph id 16 and above only (`supported`, refused when a contract is opened), so an implementation that only serves new contracts needs the Lean (16 to 19) and Tx (20 and above) formats; the reference's codec still decodes Legacy and Compact for contracts opened before. Transaction locks are read from graph id 20 (`TX_LOCK_FROM`), point locks from graph id 21 (`POINT_LOCKS_FROM`) and signature locks from graph id 22 (`SIGNATURE_LOCKS_FROM`). The Tx format is that of every graph id from 20: graphs 21 and 22 add no format. In a format below Tx a publication with a point or signature source of her own notes (kind `0x03` or `0x04`) or a transaction lock is refused when it is decoded. A point or signature lock certified by the hub (kind `0x02`) decodes in every format, and a claim that names a point lock in a contract of graph id below 21, or a signature lock in one below 22, is ineligible. Compact and Lean write the same bytes and judge differently ([10-recovery.md](10-recovery.md)).

### The publication

The publication is, in the Compact, Lean and Tx formats:

| Field | Size | Value |
| --- | --- | --- |
| `magic` | 9 | `LICASH-P\x03` (Compact, Lean) or `LICASH-P\x04` (Tx). |
| `base` | 32 | The Base digest. |
| `deposit` | 36 | The deposit outpoint. |
| `cap` | 4 | `u32`, the Base's cap. |
| `keyset` | 32 | The note keyset id. |
| `b` | 4 | `u32`, the claim's amount. |
| `item count` | 4 | `u32`, 1 to 64. |
| `items` | per item | As in [Items](#items). |
| `source count` | 4 | `u32`, at most 64. |
| `sources` | per source | See below. |
| `activation count` | 4 | `u32`, at most 64. |
| `activations` | 104 each | As in [Activation records](#activation-records). |
| `tx count` | 4 | `u32`, at most 64. Only in Tx. |
| `tx records` | 101 each | As in [Transaction records](#transaction-records). Only in Tx. |
| `record count` | 4 | `u32`, at most the opening's `max_authorizations`. |
| `records` | per record | See below. |

A source is, for kinds `0x00`, `0x01`, `0x03` and `0x04`, the reference bytes of [Sources and references](#the-reference-bytes) (kind, id, count, inputs, and the terms for `0x01`, `0x03` and `0x04`; the count is at most `max_authorizations`), and for kind `0x02`: the byte `0x02`, a `u32` length of at most 8,192 and the certificate's bytes.

A record is, in Compact, Lean and Tx, one of two forms followed by the signature:

| Form | Bytes | Size |
| --- | --- | --- |
| Item | `0x00`, the index of the item (1 byte) whose identity it is, signature (64) | 66 |
| Other | `0x01`, $`P \mathbin{\Vert} Q`$ (64), signature (64) | 129 |

A record whose identity is an item's MUST be written in the item form, and the other form only for identities that are not items (the inputs of a source of her own notes). Records are in strictly increasing order of identity, as the hold set is. In Legacy a record is $`P \mathbin{\Vert} Q`$ and the signature (128 bytes) with no form byte, and no `tx count` is written.

The smallest Lean publication (one settled item, no source, no activation, one record in item form) is 304 bytes by this layout, and 308 in Tx.

### What a reader checks

A reader of a publication, with the opening's note keyset and `max_authorizations`, MUST refuse (the reference decodes in this sequence):

1. Bytes longer than 64,000 or without the format's prefix.
2. A keyset id other than the opening's.
3. A count above its limit, a truncated field, an item, source, branch, flag, transaction record kind or record form byte it does not know, a source of kind `0x03` or `0x04` outside the Tx format, a record's item index beyond the items, and a certificate that does not verify under the keyset.
4. A claim that is not well formed ([What makes the items well formed](#what-makes-the-items-well-formed)), and a transaction lock in a format below Tx.
5. A record set that is not the claim's hold set, or whose context is not the claim's, or one of whose signatures does not verify. The hub's statement of a Lean or Tx contract does not verify signatures at this step: it verifies only those of the items the hub flags ([10-recovery.md](10-recovery.md)).
6. Bytes that are not the canonical encoding of what was decoded: a source out of order, a duplicate source, an item-form record written in the other form, trailing bytes.

### The filing

The filing is the publication and its witness. Its prefix is the funded form if the witness lists funded outputs, else the anchored form if the witness anchors its activations, else the plain form.

| Field | Size | Value |
| --- | --- | --- |
| `magic` | 9 | The filing prefix of the format. |
| `P` | $`4 + \mathrm{len}`$ | $`\mathrm{blob}`$ of the publication. |
| `note count` | 4 | `u32`: the number of settled items. |
| `notes` | $`\mathrm{blob}`$ each | The compact note ([02-notes.md](02-notes.md)) of each settled item, in item order, as the item's $`P \mathbin{\Vert} Q`$, $`v`$ and $`s`$ open it. |
| `source count` | 4 | `u32`: the number of sources. |
| `source witnesses` | per source | In the publication's source order, see below. |
| `activation count` | 4 | `u32`: the number of activation records. |
| `activation witnesses` | per record | The inclusion ([below](#the-inclusion)), then if the prefix is anchored or funded, $`\mathrm{blob}`$ of the checkpoint (the lock's, [11-statement.md](11-statement.md)). |
| `tx witness count` | 4 | `u32`, only in Tx: the number of transaction locks among the sources. |
| `tx witnesses` | per lock | Only in Tx, in source order: $`\mathrm{blob}`$ of the anchor checkpoint, then a kind byte: `0x00` none, `0x01` included then an inclusion, `0x02` conflicted then $`\mathrm{blob}`$ of the lock's transaction without witnesses, then an inclusion. |
| `funded count` | 4 | `u32`, only with the funded prefix. |
| `funded outputs` | 41 each | Only with the funded prefix: $`C`$ (33) $`\mathbin{\Vert}`$ $`v`$ (8, `u64`), every output the Base's holder funded, in order. |

A source witness is a kind byte and:

| Kind | Bytes |
| --- | --- |
| `0x00` signed | `count` (4) of notes, $`\mathrm{blob}`$ of each of the issued notes (the full note encoding of [02-notes.md](02-notes.md), in every format) of a source of her own notes' inputs in body order (none for another source), then $`\mathrm{blob}`$ of the signed proposal ([05-payments.md](05-payments.md)). For a plain source, an own-inputs source or an admitted source whose spend the holder signed. |
| `0x01` certified | $`\mathrm{blob}`$ of the proposal's commitment bytes ([05-payments.md](05-payments.md)), `count` (4) of owner signatures, then each signature (64). For an admitted source whose body the holder knows from its payer. |

A reader of the filing decodes the publication as above, then refuses: a count above its limit (items, sources, activations, transaction witnesses and funded outputs 64; the input notes and the owner signatures of a source witness `max_authorizations`); a settled-note count other than the number of settled items, or a note that differs from its item in identity, amount or blinding; a source witness whose proposal id is not its source's; an activation witness count other than the activations', or anchors present for some activations and not for others; a funded output list that is nonempty when no item is funded, empty when one is, or accompanied by an activation without anchor; a transaction witness count other than the transaction locks', or a proof whose kind does not fit the record of its lock (none for no record, included for an included record, conflicted for a conflicted one); trailing bytes; bytes that are not the canonical encoding. A settled note that is not issued under the keyset is refused at this step in a Legacy or Compact contract; in a Lean or Tx contract the statement does not verify the issuance of the notes here and the hub flags the invalid ones ([10-recovery.md](10-recovery.md)). A source witness of a kind that does not fit its source (signed for an admitted source with notes, or certified for a plain or own-inputs source), or whose body differs from the source's metadata, makes the claim ineligible when it is judged, not undecodable.

Legacy writes $`\mathrm{blob}`$ of the full note ([02-notes.md](02-notes.md)) for each settled item.

### The inclusion

An inclusion is written the same way in every witness:

| Field | Size | Value |
| --- | --- | --- |
| `transaction` | $`4 + \mathrm{len}`$ | $`\mathrm{blob}`$ of the transaction. |
| `index` | 4 | `u32`, its index in the block. |
| `path count` | 4 | `u32`, below 32 for the inclusion to verify ([11-statement.md](11-statement.md#inclusion)). |
| `path` | 32 each | The sibling hashes of its Merkle path. |
| `coinbase` | $`4 + \mathrm{len}`$ | $`\mathrm{blob}`$ of the block's coinbase transaction. |
| `coinbase path count` | 4 | `u32`, equal to `path count`. |
| `coinbase path` | 32 each | The sibling hashes of the coinbase's path. |

[11-statement.md](11-statement.md) says what each proves.

### Limits

- A filing is at most 64,000 bytes (`MAX_PUBLICATION_BYTES`), and so is a $`\mathrm{blob}`$ read from one. A holder also refuses to publish bytes above the Base's `max_publication_bytes` ([07-contract.md](07-contract.md): nonzero and at most `max_transaction_bytes`).
- A certificate is at most 8,192 bytes.
- A writer MUST NOT exceed, and a reader MUST refuse a count above: 64 items, sources, activation records, transaction records, transaction witnesses and funded outputs; `max_authorizations` records, source inputs, and input notes and owner signatures a source witness lists; no count of siblings in a Merkle path above the 32-byte entries that remain in the bytes (an inclusion verifies only with fewer than 32 siblings, [11-statement.md](11-statement.md#inclusion)). The Base requires `max_authorizations` to be at least 128 (the most inputs of a spend, 64, plus the most items, 64). **Reference default:** `UnsignedClaim::with_tx` checks the number of items and of hold authorizations itself; the numbers of sources, activation records and transaction records are then at most 64 because each source needs a pending item and each record a distinct source, and only the decoder bounds the number of inputs of an admitted source, so a writer holds to the limits itself.
- A transaction lock's transaction in a witness is read up to the opening's `max_transaction_bytes`.

## The carrier on Bitcoin

**Reference:** `crates/licash-statement/src/lib.rs` (`claim_script`, `envelope_script`, `enveloped`, `carried`, `carried_in_leaves`, `Carrier`, `SLOT_VOUT`, `CARRIER_BUDGET`, `CARRIER_PUSH`), `crates/licash-hp/src/lib.rs` (`carrier`), `crates/licash-contract/src/dispute.rs` (`Opening::commitment`, `commitment_from`, `sign_publication`, `envelope_tree`, `COMMITTED`)

The holder publishes the filing by spending the slot output of her request, output `2` (`SLOT_VOUT`; output 0 is the main output and output 1 the anchor). The statement reads the filing from the transaction that spends the slot: the publication transaction. Where the bytes sit in it is a function of the graph id, never of the input: graph id 15 and above (`LEAF_FROM`) use the leaf carrier, below it the nulldata carrier. Licash builds contracts of graph id 16 and above only, so a new implementation writes the leaf carrier and reads the nulldata one only to read old contracts.

### Pushes

Both carriers split the filing into chunks of at most 520 bytes (`CARRIER_PUSH`), in order, and push each chunk with the shortest push of the script rules:

| Chunk | Opcode and bytes |
| --- | --- |
| One byte, `0x01` to `0x10` | `OP_1` to `OP_16`, the byte $`\texttt{0x50} + n`$. |
| The one byte `0x81` | `OP_1NEGATE`, the byte `0x4f`. |
| 1 to 75 bytes | The length as one byte, then the chunk. |
| 76 to 255 bytes | `0x4c`, the length as one byte, then the chunk (`OP_PUSHDATA1`). |
| 256 to 520 bytes | `0x4d`, the length as $`\mathrm{LE16}`$, then the chunk (`OP_PUSHDATA2`). |

A writer MUST refuse a filing of 100,000 bytes or more and a script above 100,000 bytes (`CARRIER_BUDGET`, Bitcoin Core's default data carrier size). A reader accepts, as pushes, `OP_0` (empty), `OP_1NEGATE`, `OP_1` to `OP_16`, direct pushes of 1 to 75 bytes, and `OP_PUSHDATA1`, `OP_PUSHDATA2` and `OP_PUSHDATA4` pushes, minimal or not, each of at most 520 bytes; any other opcode makes the script not pushes only.

### The leaf carrier (graph id 15 and above)

The filing is in the witness of the publication transaction, in an envelope: a tapscript leaf that is never executed past its first check. The leaf script is:

| Field | Size | Value |
| --- | --- | --- |
| `key push` | 1 | `0x20`, the push of 32 bytes. |
| `key` | 32 | An x-only key. **Reference default:** the holder's payment key of the contract. A reader accepts any key. |
| `open` | 3 | `0xac 0x00 0x63`: `OP_CHECKSIG OP_FALSE OP_IF`. |
| `pushes` | | The filing's pushes, as above, in order. |
| `close` | 1 | `0x68`: `OP_ENDIF`. |

A coin whose output is the taproot output of an internal key with that one leaf (leaf version `0xc0`, tapscript; the leaf is the only one, so the script tree's root is its leaf hash), spent by its script path, reveals the leaf, and so the filing, in the transaction's witness. **Reference default:** the internal key is the same x-only key as the leaf's, so that a coin never spent for its filing is also spendable by its key path. The output commits to the leaf, so the bytes cannot be replaced by whoever relays the spend.

To publish, the holder (`Opening::commitment`) first sends a commitment transaction: it spends her purse output of the request (output 3, `PURSE_VOUT`, [07-contract.md](07-contract.md)) or, in a contract with no purse (graph id 18 and above), coins of her own; its output `0` (`COMMITTED`) is 330 sat (the dust limit) to the taproot output of the envelope of her filing, and its output `1` is the rest, less the fee, to her fee script. The publication transaction then spends the slot (`SLOT_VOUT` of the request) by its `publish` leaf and the commitment's output `0` by the envelope leaf. **Reference default:** its inputs are, in this order, the slot, signed with her claim key over every input and output (`SIGHASH_DEFAULT`) so that no input can be added to it, the request's anchor (output `1`), the commitment's output `0`, the commitment's output `1`, and any fee coins ([10-recovery.md](10-recovery.md#publication)); the whole filing is in the one input that spends the commitment's output `0`, and the reference signer refuses a publication in which no input or more than one input spends a coin of the envelope of her filing. A reader does not depend on this: it concatenates every input that carries an envelope.

A reader (`carried_in_leaves`) of the publication transaction in its witness serialization, which MUST spend the slot as one of its inputs, takes the filing as follows. For each input, in input order, it takes the witness: if it has at least three items and the last begins with `0x50` it is the annex and is left out; the script is the second to last item and the control block the last. The input counts only if the control block's first byte, with its lowest bit cleared, is `0xc0` and its length is 33 plus a multiple of 32. Then the script counts only if it is of the form $`\texttt{0x20} \mathbin{\Vert} \mathit{key}\ (32) \mathbin{\Vert} \texttt{0xac}\ \texttt{0x00}\ \texttt{0x63} \mathbin{\Vert} \mathit{pushes} \mathbin{\Vert} \texttt{0x68}`$ for any key, with pushes only, each at most 520 bytes. The filing is the concatenation, in input order, of the pushes' bytes of every input that counts. An input whose script is not an envelope carries nothing. A reader MUST take the transaction from a block by a Merkle path of the witness tree ([11-statement.md](11-statement.md)).

### The nulldata carrier (below graph id 15)

The filing is in the outputs of the publication transaction. The transaction spends the slot by its `publish` leaf as input `0`, signed `ALL|ANYONECANPAY` with the claim key so that fee inputs can be added, and has one output of value 0 whose script is `OP_RETURN` (`0x6a`) followed by the filing's pushes (other outputs, as fee change, may follow).

A reader (`SlotSpend::carrying`, which calls `carried`) takes the transaction from a block by a Merkle path of the transaction id tree, and MUST require that it spends the slot. It concatenates, in output order, the pushes of every output whose script begins `0x6a`. If one such output is not `OP_RETURN` followed by pushes only, the transaction carries no filing.

## Building a claim

**Reference:** `crates/licash-wallet/src/claims.rs`, `apps/contracts/src/holder/claims.rs` (`ClaimTerms`, `claim_slots`), `crates/licash/src/claim.rs`, `crates/licash/src/recovery.rs` (`Publication::sign`)

A wallet that builds a claim chooses its items, signs the hold records and computes $`E`$ before it signs its request. These are the rules it meets; which notes to prefer is the reference's choice.

- **Notes.** Each note the wallet claims is a settled item, with the opening of the note it holds. The reference never claims a note worth less than one satoshi on its own: such notes are claimed only as inputs of a payment claimed whole or as outputs of a lock branch.
- **Locks.** A refund of a lock the wallet made and the hub certified, once it expired at depth and neither branch was settled, is a pending Refund item of an admitted source. A pay branch of a lock that pays the wallet, which the hub did not issue, once activated on Bitcoin at depth, is a pending Pay item with the preimage and an activation record; of a signature lock, the pending Pay item has no preimage, and the activation record is of the activation that published the signature the wallet kept for the lock. The refund of a lock the hub never certified is a pending Refund item of a source of her own notes, with every input of the lock also signed for in the hold set. The outputs of a payment the wallet signed and has not seen completed are pending Pay items of a plain source, and its inputs settled items.
- **Funded notes.** A note the holder funded the contract with is a funded item, claimed first within the cap.
- **Hold records.** The wallet signs every hold record with the hold secret of each note ([02-notes.md](02-notes.md)), after it has $`E`$.
- **The amount.** $`b`$ is whole satoshis, at most the cap and at most the face value counted as in [What makes the items well formed](#what-makes-the-items-well-formed). The reference counts each note's value to the satoshi above against the cap, and lets a note above what is left of the cap be claimed for that much only.
- **The count.** The reference limits the hold records of a claim (the items plus the inputs of locks of her own notes) to the smaller of 64 and the Base's `max_authorizations` (`ClaimTerms`).
- **The size.** The filing is at most 64,000 bytes and at most the Base's `max_publication_bytes`.

Including a note that is already spent costs its item, not the claim. The hub cites the owner-signed spend against it, the item is worth nothing, and the rest of the claim is still owed ([10-recovery.md](10-recovery.md)). There is no penalty, but the item took a place among the 64 and a share of the cap, and the hold record the wallet signed for it stays with the hub and can void the note in any other claim of the holder's notes. A stale backup is therefore safe to claim from, as long as the wallet signs only one claim per request key.
