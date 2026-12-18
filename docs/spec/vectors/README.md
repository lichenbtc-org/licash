# Test vectors

These files are the values the reference implementation computes from fixed inputs, for an engineer writing a wallet, a hub or another service in another language to check an implementation against. Each file belongs to one chapter of the [specification](../README.md) and its vectors name the section whose rules they exercise. A vector is a check of those rules, not a replacement for them: where a file and a chapter differ, the reference implementation decides and the difference is a bug in the chapter or the file, so please [open an issue](https://github.com/lichenbtc-org/licash/issues/new/choose).

## Format

A file is one JSON object: the chapter it belongs to and a list of vectors.

```json
{
  "chapter": "02-notes.md",
  "vectors": [
    {
      "name": "index/refund-0",
      "section": "Paying an address",
      "input": { "branch": "refund", "position": 0 },
      "output": { "index": 2147483648 }
    }
  ]
}
```

- `name` is unique in the file: lowercase words joined by hyphens, with `/` to group vectors of one kind (`th/two-parts`).
- `section` is the exact text of a heading of the chapter, `##` or `###`, whose rules the vector exercises.
- `input` holds everything needed to recompute `output` by the chapter's rules, and `output` holds what the rules give. An implementation takes the input, computes the output and compares it with the file.

Values are written the same way in every file:

- Bytes are lowercase hexadecimal strings. A scalar is 32 bytes big-endian, a point 33 bytes compressed (the 33 zero bytes for the identity) and an x-only key 32 bytes. A tag or a domain separation tag is a JSON string when it is text, and hex when it has a byte that is not printable ASCII (`LICASH-NT\x07`).
- An integer that is a `u64` in the protocol (an amount in msat or in satoshis, a fee rate) is a decimal string, because JSON numbers lose precision above $`2^{53}`$. This is the files' own rule, whatever the protocol's JSON writes for the same quantity ([04-hub-api.md](../04-hub-api.md#bytes-and-numbers-in-json)). A narrower integer (`u32`, `u16`, `u8`, a count, an index, a length, a block height) is a JSON number. Booleans are booleans, and a list is a JSON array.
- A field is named as the chapter names the quantity where it does (`b_s` for a scalar, `B_s` for its point, `ctx`, `index`), and by a short snake_case word where it does not.
- `keyset` is, by its length, a keyset's id (32 bytes), a value keyset (132 bytes) or a note keyset (206 bytes), whichever the vector's section takes ([02-notes.md](../02-notes.md)). Where one object needs two of them, the others are `keyset_id`, `value_keyset` and `note_keyset`.
- `hub_seed` and `hub_index` name a hub by the seed and index its keys derive from, and `wallet_seed` a wallet by its seed ([02-notes.json](02-notes.json)), where a vector needs their secret keys: an issuance, a credential shown, a spend's witness, a payment received.
- In the reader vectors of [01-primitives.json](01-primitives.json), `read` lists what to read, in order, from `bytes` after the fixed `prefix`: `u8`, `u32`, `u64` and `blob` read one field, `count:W` reads a count of entries each `W` bytes wide, and `end` requires that no byte remains. `values` holds what was read: a `u64` as a decimal string, a blob as hex.

A refusal is a vector whose `output` is `{ "valid": false }` and nothing else: the implementation under test MUST refuse the input. A vector the implementation accepts has `"valid": true` where there is a decision to make, and the values derived from the input beside it. A vector with no decision, such as the point of a scalar, has no `valid`. A vector that only asks whether something holds (a secret pays a lock's terms, a hop admits an expiry, a route is admissible) has `valid` alone, true or false.

## Values made with randomness

Some values cannot be recomputed because the reference draws randomness for them: a signature, the proof inside a note's issuance. Such a value is in `input`, the bytes the reference once produced, and `output` holds `"valid": true` and whatever is derived from it. An implementation verifies the input instead of recomputing it, and computes the derived values. A deliberately broken one has `"valid": false` and nothing else in `output`.

A signer that makes its own signature gets other bytes than the file's, which is correct: signatures are not deterministic ([01-primitives.md](../01-primitives.md#signing)).

## How they are produced and checked

Every value in `output` is computed by the reference implementation's own functions from the inputs written in a test, never typed in by hand. Where a chapter states a formula for a value that no public function of the reference returns (a proof's challenge, a leaf hash), the test computes it by the formula and asserts that the reference agrees: its proof verifies under that challenge, its output key is the one that hash gives. Each file is built by one test, in the `vectors` test target of the crate that implements its chapter, and the test fails when the committed file and the computed values differ, so the files cannot drift from the code. CI runs them with the rest of the workspace tests.

| Crate | Tests | Files |
| --- | --- | --- |
| `licash` | `crates/licash/tests/vectors/` | 01, 02, 03, 05, 06, 09 |
| `licash-onchain` | `crates/licash-onchain/tests/vectors/` | 13 |
| `licash-wallet` | `crates/licash-wallet/tests/vectors/` | 16 |

Check the committed files:

```text
cargo test --locked -p licash -p licash-onchain -p licash-wallet --test vectors
```

Rewrite them after a change of the reference implementation:

```text
LICASH_VECTORS=write cargo test --locked -p licash -p licash-onchain -p licash-wallet --test vectors
```

A random artifact of a file is read back from the committed file when it still verifies, so rewriting a file twice gives the same bytes. The three targets share one helper, `crates/licash/tests/vectors/harness.rs`.

## Files

| File | Chapter | What it covers |
| --- | --- | --- |
| [01-primitives.json](01-primitives.json) | [01-primitives.md](../01-primitives.md) | Points, scalars and x-only keys with their refusals, $`\mathrm{TH}`$ and $`\mathrm{THs}`$, $`H`$, BIP340 signatures, the framing's writers and the refusals of its reader, bytes in JSON, amounts, whole satoshis and amount text, networks. |
| [02-notes.json](02-notes.json) | [02-notes.md](../02-notes.md) | A hub's keys from a seed, the value and note keysets, a wallet's roots and address, paying an address and receiving, the commitment, the bytes of a note, a compact note and a note's identity. |
| [03-note-proofs.json](03-note-proofs.json) | [03-note-proofs.md](../03-note-proofs.md) | The transcript prefix, contexts and indexes, the public context, issuance, sealed issuance and its opening, the public amount, range, show and balance proofs with their refusals, sizes and limits, and the JSON forms. |
| [05-payments.json](05-payments.json) | [05-payments.md](../05-payments.md) | A spend's proposal bytes and id with the fields the id binds and the refusals of its limits, a witness, hold signatures, a grant with its head and commitment, the owners' digests and signed proposals, the release checks, what the payee opens, inquiry signatures, and a dust donation. |
| [06-locks.json](06-locks.json) | [06-locks.md](../06-locks.md) | Hash, point and transaction lock terms with their refusals, what pays them, their roots, a lock proposal and what changes its id, certificates, what the hub signs and how they are verified, the activation script, the hub's own-lock context and public proof, early releases and their opening proof, and the timing arithmetic of hops and routes. |
| [09-claim.json](09-claim.json) | [09-claim.md](../09-claim.md) | Items of each kind, what makes a claim well formed, the reference bytes and roots of sources, certificates and the metadata root, activation and transaction records, the hold set root, context and hold signatures, the claim digest `E` and what changes it, publications in each format, the filing and the refusals of its readers. |
| [13-swaps-onchain.json](13-swaps-onchain.json) | [13-swaps-onchain.md](../13-swaps-onchain.md) | The scripts, leaf hashes, internal key, output key and addresses of a coin, claim and refund spends with sighash, witness and control block, key aggregation and a cosigned claim, silent payment addresses, shares, outputs and scans, deadline fee rates and replacement. |
| [16-codes.json](16-codes.json) | [16-codes.md](../16-codes.md) | The seed's roots, mailbox, contract seed and silent payment keys, hub ids, payment codes (payload, text, reader refusals, hub locations), the `licash:` URI, Bitcoin URIs, references and memos, LNURL and Lightning Address, bearer notes (bytes, text, identifier, QR frames and their reading) and bearer drops. |

The other chapters have no file yet.

## Notes on single files

- [03-note-proofs.json](03-note-proofs.json): a vector that verifies a proof also holds, in `output`, the commitments `A...` the verifier recomputes, `body` (what the proof hashes after the prefix $`\text{value keyset id} \mathbin{\Vert} \mathit{ctx} \mathbin{\Vert} \mathrm{LE32}(\mathit{index})`$ of [The transcript](../03-note-proofs.md#the-transcript)) and `challenge`, which equals the proof's $`e`$.
- [05-payments.json](05-payments.json): a grant is an input even with a fixed unlock $`t`$, because each packet's proof is random. Only $`T = tG`$ is recomputed.
- [06-locks.json](06-locks.json): the `kind` of a lock is `hash`, `point` or `tx`. Certificates and releases are inputs, because their signatures and proofs are random.
- [09-claim.json](09-claim.json): a claim is one object (`base`, `deposit`, `cap`, `keyset_id`, `b`, `items`, `sources`, `activations`, `tx_records`, `hold_set`), with the `kind` of an item or a source as the chapter's byte. `format` is `legacy`, `compact`, `lean` or `tx`.
- [13-swaps-onchain.json](13-swaps-onchain.json): a `tx` is a transaction's Bitcoin consensus serialization, a `funding` outpoint its 36-byte serialization, a `txid` the usual reversed text, and `g_P` and `g_Q` are 1 or -1. Signatures here are outputs: the reference signs a coin's spends without auxiliary randomness. A cosigned claim gives the starting signer's nonce secrets as inputs.
- [16-codes.json](16-codes.json): in the frame vectors, `consumed` is the number of frames read, from the top of `frames`, when the message completes.
