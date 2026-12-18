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
- An integer that is a `u64` in the protocol (an amount in msat or in satoshis) is a decimal string, because JSON numbers lose precision above `2^53`. A narrower integer (`u32`, `u16`, `u8`, a count, an index, a length) is a JSON number. Booleans are booleans.
- A field is named as the chapter names the quantity where it does (`b_s` for a scalar, `B_s` for its point, `ctx`, `index`), and by a short snake_case word where it does not.
- In the reader vectors of [01-primitives.json](01-primitives.json), `read` lists what to read, in order, from `bytes` after the fixed `prefix`: `u8`, `u32`, `u64` and `blob` read one field, `count:W` reads a count of entries each `W` bytes wide, and `end` requires that no byte remains. `values` holds what was read: a `u64` as a decimal string, a blob as hex.

A refusal is a vector whose `output` is `{ "valid": false }` and nothing else: the implementation under test MUST refuse the input. A vector the implementation accepts has `"valid": true` where there is a decision to make, and the values derived from the input beside it. A vector with no decision, such as the point of a scalar, has no `valid`.

## Values made with randomness

Some values cannot be recomputed because the reference draws randomness for them: a signature, the proof inside a note's issuance. Such a value is in `input`, the bytes the reference once produced, and `output` holds `"valid": true` and whatever is derived from it. An implementation verifies the input instead of recomputing it, and computes the derived values. A deliberately broken one has `"valid": false` and nothing else in `output`.

A signer that makes its own signature gets other bytes than the file's, which is correct: signatures are not deterministic ([01-primitives.md](../01-primitives.md#signing)).

## How they are produced and checked

Every value in `output` is computed by the reference implementation's own functions from the inputs written in a test, never typed in by hand. The tests are `crates/licash/tests/vectors/`, one module per file, and they fail when the committed file and the computed values differ, so the files cannot drift from the code. CI runs them with the rest of the workspace tests.

Check the committed files:

```text
cargo test --locked -p licash --test vectors
```

Rewrite them after a change of the reference implementation:

```text
LICASH_VECTORS=write cargo test --locked -p licash --test vectors
```

A random artifact of a file is read back from the committed file when it still verifies, so rewriting a file twice gives the same bytes. The tests in other crates use the shared helper `crates/licash/tests/vectors/harness.rs`.

## Files

| File | Chapter | What it covers |
| --- | --- | --- |
| [01-primitives.json](01-primitives.json) | [01-primitives.md](../01-primitives.md) | Points, scalars and x-only keys with their refusals, `TH` and `THs`, `H`, BIP340 signatures, the framing's writers and the refusals of its reader, bytes in JSON, amounts, whole satoshis and amount text, networks. |
| [02-notes.json](02-notes.json) | [02-notes.md](../02-notes.md) | A hub's keys from a seed, the value and note keysets, a wallet's roots and address, paying an address and receiving, the commitment, the bytes of a note, a compact note and a note's identity. |
