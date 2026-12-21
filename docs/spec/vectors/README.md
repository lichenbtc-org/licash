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
- An integer that is a `u64` or an `i64` in the protocol (an amount in msat or in satoshis, a fee rate, a time in seconds) is a decimal string, because JSON numbers lose precision above $`2^{53}`$. This is the files' own rule, whatever the protocol's JSON writes for the same quantity ([04-hub-api.md](../04-hub-api.md#bytes-and-numbers-in-json)). A narrower integer (`u32`, `u16`, `u8`, a count, an index, a length, a block height) is a JSON number. Booleans are booleans, and a list is a JSON array.
- A JSON body of the protocol that a vector carries (`body` in `input`, `json` in `output`) is in the protocol's own form, numbers as JSON numbers, as a reader takes it off the wire; the rule above is for the vector's own fields, not for what is inside such a body. Where the syntax of a number matters or a number exceeds $`2^{53}`$, `body` is instead the body's exact text, as a JSON string. A reader compares a `json` as JSON, not as text: the protocol fixes no order of fields or white space.
- A field is named as the chapter names the quantity where it does (`b_s` for a scalar, `B_s` for its point, `ctx`, `index`), and by a short snake_case word where it does not.
- `keyset` is, by its length, a keyset's id (32 bytes), a value keyset (132 bytes) or a note keyset (206 bytes), whichever the vector's section takes ([02-notes.md](../02-notes.md)). Where one object needs two of them, the others are `keyset_id`, `value_keyset` and `note_keyset`.
- `hub_seed` and `hub_index` name a hub by the seed and index its keys derive from, and `wallet_seed` a wallet by its seed ([02-notes.json](02-notes.json)), where a vector needs their secret keys: an issuance, a credential shown, a spend's witness, a payment received.
- In the reader vectors of [01-primitives.json](01-primitives.json), `read` lists what to read, in order, from `bytes` after the fixed `prefix`: `u8`, `u32`, `u64` and `blob` read one field, `count:W` reads a count of entries each `W` bytes wide, and `end` requires that no byte remains. `values` holds what was read: a `u64` as a decimal string, a blob as hex.

A refusal is a vector whose `output` is `{ "valid": false }` and nothing else: the implementation under test MUST refuse the input. A vector the implementation accepts has `"valid": true` where there is a decision to make, and the values derived from the input beside it. A vector with no decision, such as the point of a scalar, has no `valid`. A vector that only asks whether something holds (a secret pays a lock's terms, a hop admits an expiry, a route is admissible) has `valid` alone, true or false.

## Values made with randomness

Some values cannot be recomputed because the reference draws randomness for them: a signature, the proof inside a note's issuance. Such a value is in `input`, the bytes the reference once produced, and `output` holds `"valid": true` and whatever is derived from it. An implementation verifies the input instead of recomputing it, and computes the derived values. A deliberately broken one has `"valid": false` and nothing else in `output`.

A signer that makes its own signature gets other bytes than the file's, which is correct: signatures are not deterministic ([01-primitives.md](../01-primitives.md#signing)).

## How they are produced and checked

Every value in `output` is computed by the reference implementation's own functions from the inputs written in a test, never typed in by hand. Where a chapter states a formula for a value that no public function of the reference returns (a proof's challenge, a leaf hash), the test computes it by the formula and asserts that the reference agrees: its proof verifies under that challenge, its output key is the one that hash gives. Each file is built by one test, in the `vectors` test target of the crate that implements its chapter, or in a unit test of that crate where the functions it checks are private to it, and the test fails when the committed file and the computed values differ, so the files cannot drift from the code. CI runs them with the rest of the workspace tests.

| Crate | Workspace | Tests | Files |
| --- | --- | --- | --- |
| `licash` | root | `crates/licash/tests/vectors/` | 01, 02, 03, 05, 06, 09, 10, 11 (chain) |
| `licash-hub` | root | `crates/licash-hub/tests/vectors/` | 04, 14 (hub) |
| `licash-swaps` | root | `crates/licash-swaps/tests/vectors/` | 12 |
| `licash-onchain` | root | `crates/licash-onchain/tests/vectors/` | 13 |
| `licash-wallet` | root | `crates/licash-wallet/tests/vectors/` | 15 (wallet, and note in the unit test `payment_note::vectors`), 16, 17, 18, 19 (export, the unit test `imports::vectors`) |
| `licash-contract` | `regtest/` | `crates/licash-contract/tests/vectors/` | 07, 08, 09 (carriers), 11 |
| `licash-contracts` | `apps/` | `apps/contracts/tests/vectors/` | 08 (hub), 10 (hub), 17 (contracts, the unit test `holder::backup::vectors`) |
| `licash-nostr` | `apps/` | `apps/nostr/tests/vectors/` | 14, 15 |
| `licash-wallet-cli` | `apps/` | `apps/wallet-cli/src/restore/vectors.rs` | 16 (words, the unit test `restore::vectors` of the binary `licash-wallet`) |
| `licash-mobile` | `apps/` | `apps/mobile/core/tests/vectors/` | 17 (folder) |
| `licash-bridge` | `apps/` | `apps/bridge/tests/vectors/` | 19 |

Check the committed files, one command per workspace:

```sh
cargo test --locked --test vectors \
  -p licash -p licash-hub -p licash-swaps -p licash-onchain -p licash-wallet
cargo test --locked --lib -p licash-wallet vectors
cargo test --locked --manifest-path regtest/Cargo.toml --test vectors \
  -p licash-contract
cargo test --locked --manifest-path apps/Cargo.toml --test vectors \
  -p licash-contracts -p licash-nostr -p licash-bridge -p licash-mobile
cargo test --locked --manifest-path apps/Cargo.toml --lib \
  -p licash-contracts holder::backup::vectors
cargo test --locked --manifest-path apps/Cargo.toml --bin licash-wallet \
  -p licash-wallet-cli restore::vectors
```

Rewrite them after a change of the reference implementation by running the same commands with `LICASH_VECTORS=write` set; a failing check prints the command for its own crate.

A random artifact of a file is read back from the committed file when it still verifies, so rewriting a file twice gives the same bytes. The targets share one helper, `crates/licash/tests/vectors/harness.rs`.

## Files

| File | Chapter | What it covers |
| --- | --- | --- |
| [01-primitives.json](01-primitives.json) | [01-primitives.md](../01-primitives.md) | Points, scalars and x-only keys with their refusals, $`\mathrm{TH}`$ and $`\mathrm{THs}`$, $`H`$, BIP340 signatures, the framing's writers and the refusals of its reader, bytes in JSON, amounts, whole satoshis and amount text, networks. |
| [02-notes.json](02-notes.json) | [02-notes.md](../02-notes.md) | A hub's keys from a seed, the value and note keysets, a wallet's roots and address, paying an address and receiving, the commitment, the bytes of a note, a compact note and a note's identity. |
| [03-note-proofs.json](03-note-proofs.json) | [03-note-proofs.md](../03-note-proofs.md) | The transcript prefix, contexts and indexes, the public context, issuance, sealed issuance and its opening, the public amount, range, show and balance proofs with their refusals, sizes and limits, and the JSON forms. |
| [04-hub-api.json](04-hub-api.json) | [04-hub-api.md](../04-hub-api.md) | Hex, address and number forms with their refusals, problems and their statuses, a peer's message cleaned, the hub identity and its proof, the info of a fixed hub, the info's parts (locks, contracts, keeping, backups, relays), versions and features, fees and the `base_msat`/`ppm` shape. |
| [05-payments.json](05-payments.json) | [05-payments.md](../05-payments.md) | A spend's proposal bytes and id with the fields the id binds and the refusals of its limits, a witness, hold signatures, a grant with its head and commitment, the owners' digests and signed proposals, the release checks, what the payee opens, inquiry signatures, and a dust donation. |
| [06-locks.json](06-locks.json) | [06-locks.md](../06-locks.md) | Hash, point, signature and transaction lock terms with their refusals, what pays them (a signature lock: its digest and the signatures of an independent signer that pay it or not), their roots, a lock proposal and what changes its id, certificates, what the hub signs and how they are verified, the activation script, the hub's own-lock context and public proof, early releases and their opening proof, and the timing arithmetic of hops and routes. |
| [07-contract.json](07-contract.json) | [07-contract.md](../07-contract.md) | The Base's bytes, digest, refusals and boundaries, the pool, rest and words, a hub's and a holder's derived keys, the request keys digest and funded root, a graph's contract output, slots, purse and every pre-signed transaction (txid, sighash), the fold, the payouts of each ending, the purse, fee child and fee script, the least hub reserve, the gates of each graph id, which program each id uses, envelope scripts and script digits. |
| [08-opening.json](08-opening.json) | [08-opening.md](../08-opening.md) | The envelope and its refusals, the quote and Offer bytes, floors, ceilings and the holder's checks of a quote, the forced close's affordability rule, Open bytes with their refusals, the funded root, a setup's digest and key refusals, the Choose, Instance, Consent and Funded messages, and key sizes. |
| [08-opening-hub.json](08-opening-hub.json) | [08-opening.md](../08-opening.md) | Quotes and Offer bytes per network, the hub's price, surcharge and caps, the Opening's digest and signature, frames, the fold ask, its signature and the fold offer, the funded ask and its issue, a setup's status JSON and part sizes. |
| [09-claim.json](09-claim.json) | [09-claim.md](../09-claim.md) | Items of each kind, what makes a claim well formed, the reference bytes and roots of sources, certificates and the metadata root, activation and transaction records, the hold set root, context and hold signatures, the claim digest `E` and what changes it, publications in each format and what binds one to a contract, the filing, anchored filings, the inclusion of a transaction in a block, and the refusals of their readers. |
| [09-claim-carriers.json](09-claim-carriers.json) | [09-claim.md](../09-claim.md) | Pushes and the budget of the carriers, what a reader of pushes accepts, the envelope leaf with its hash, output key and control block, the filing read from the witness of a publication and from nulldata outputs, and that the carrier spends the slot. |
| [10-recovery.json](10-recovery.json) | [10-recovery.md](../10-recovery.md) | Graph id bands and formats, the Base's window bounds and fundability, the disclosure window, the pieces of an evidence list and their readers, the disclosure's bytes, and what a claim is owed (voiding, refusals, invalid items and flags, flooring). |
| [10-recovery-hub.json](10-recovery-hub.json) | [10-recovery.md](../10-recovery.md) | The digests of the hub's evidence, proof and dispute routes, and the claim key's signatures over them. |
| [11-statement.json](11-statement.json) | [11-statement.md](../11-statement.md) | The work formula, the chain program's leaf, empty subtrees, tree, frontier and openings, its journal (152 bytes) and batch with their refusals, the chain proof and its openings, and the statement's public values $`c`$, $`D`$ and $`H`$ (68 bytes). |
| [11-statement-chain.json](11-statement-chain.json) | [11-statement.md](../11-statement.md) | Checkpoint bytes, the refusals of its validity and its commitment, the header rules (ancestry, difficulty, proof of work, median time, version floors), targets, the retarget's clamp on mainnet, signet and Mutinynet, and the header budget. |
| [12-swaps.json](12-swaps.json) | [12-swaps.md](../12-swaps.md) | The provider's info document and each request and answer body with their refusals, the fee rule (`due`, rounding, saturation) and what a lock pays for notes, Lightning, Bitcoin payouts, deposits and receipts, the routing fee budget and the route's timelock limit, the point lock's tweak ($`T`$, $`P`$, $`s`$, the scalars of parts), pinned keyset proofs, the provider's lead, a client's margin limit, and the Lightning Address helpers. |
| [13-swaps-onchain.json](13-swaps-onchain.json) | [13-swaps-onchain.md](../13-swaps-onchain.md) | The scripts, leaf hashes, internal key, output key and addresses of a coin, claim and refund spends with sighash, witness and control block, key aggregation and a cosigned claim, silent payment addresses, shares, outputs and scans, deadline fee rates and replacement. |
| [14-discovery.json](14-discovery.json) | [14-discovery.md](../14-discovery.md) | Announcement events with their id, tags and content, the checks before publishing, relay filters, the reader's checks (kind, role, expiry, at most 15 minutes ahead, size, id, signature, content, network), the URL and host rules, the newest announcement of a key, the binding to a service's key, public keys and relays. |
| [14-discovery-hub.json](14-discovery-hub.json) | [14-discovery.md](../14-discovery.md) | The reference hub's Nostr key from its seed: the secret $`\mathrm{TH}(\texttt{"licash-hub/nostr"}, \mathit{seed})`$ and the x-only public key it names in `nostr`, for several seeds. |
| [15-delivery.json](15-delivery.json) | [15-delivery.md](../15-delivery.md) | NIP-44 conversation keys and payloads, a rumor, seal and gift wrap with fixed nonces, what a payee refuses of a wrap, drops, relay filters and paging, limits, the relays a wallet reaches, the Payment JSON. |
| [15-delivery-wallet.json](15-delivery-wallet.json) | [15-delivery.md](../15-delivery.md) | The receipt secret with `tag`, `key`, `ack` and `commitment`, the inbox bodies and their refusals, the terms, and the text rule of a payment note. |
| [15-delivery-note.json](15-delivery-note.json) | [15-delivery.md](../15-delivery.md) | The payment note: its key, the plaintext's layout and refusals, the proof of the payer's code, sealing, and what a payee opens of a note (its text and code kept or dropped, and each refusal). |
| [16-codes.json](16-codes.json) | [16-codes.md](../16-codes.md) | The seed's roots, mailbox, contract seed and silent payment keys, hub ids, payment codes (payload, text, reader refusals, hub locations), the `licash:` URI, Bitcoin URIs, references and memos, LNURL and Lightning Address, bearer notes (bytes, text, identifier, QR frames and their reading) and bearer drops. |
| [16-codes-words.json](16-codes-words.json) | [16-codes.md](../16-codes.md) | The seed's 24 BIP39 words and how a reader reads them. |
| [17-backups.json](17-backups.json) | [17-backups.md](../17-backups.md) | Terms, route ids and bodies, keys and object ids, the sealed object (recipes and refusals), the checkpoint document and its refusals, and joining the parts of a write. |
| [17-backups-folder.json](17-backups-folder.json) | [17-backups.md](../17-backups.md) | The folder backup: keys, folder, blob and snapshot names and how names are read, the sealed file's header, sealing and opening with their refusals, the snapshot archive's allowed paths and bytes, the manifest and its reader, detached states and their blobs, and reading a snapshot whole with every refusal of its checks. |
| [17-backups-contracts.json](17-backups-contracts.json) | [17-backups.md](../17-backups.md) | The keys of a contract's and a recovery's records, the contract body (encodings, refusals, one real funded record), the status (variants, fees JSON, reads and refusals, urgency), the recovery body and its refusals, and the framing refusals of the compact holder state. |
| [18-chain-data.json](18-chain-data.json) | [18-chain-data.md](../18-chain-data.md) | Input keys of each spent script kind, transaction tweaks and what leaves a transaction without one, the wallet's keys, candidate scripts and labels, scans of sent transactions, fallback outputs, BIP158 filter matching on a block, the block check, the sender's `K_MAX`, the JSON forms and tweak reads, public constants. |
| [19-bridge.json](19-bridge.json) | [19-bridge.md](../19-bridge.md) | The account key from a seed and a bridge's Nostr key, the audience's normal form and its refusals, the request digest, signed envelopes and what verification refuses, the sealed export (a kept export and its refusals), the JSON of every request and answer with refusals, the fee and credit arithmetic, and the chapter's limits. |
| [19-bridge-export.json](19-bridge-export.json) | [19-bridge.md](../19-bridge.md) | The sealed export: its key, claim notes and their refusals, a kept export of the reference's writer, sealed exports of formats `0x03` and `0x04`, and every refusal of the reader. |


## Notes on single files

- [03-note-proofs.json](03-note-proofs.json): a vector that verifies a proof also holds, in `output`, the commitments `A...` the verifier recomputes, `body` (what the proof hashes after the prefix $`\text{value keyset id} \mathbin{\Vert} \mathit{ctx} \mathbin{\Vert} \mathrm{LE32}(\mathit{index})`$ of [The transcript](../03-note-proofs.md#the-transcript)) and `challenge`, which equals the proof's $`e`$.
- [04-hub-api.json](04-hub-api.json): a `proof` is an input, because the hub's signatures are random. The `info/*` vectors give the hub's terms, and `output.info` is `GET /v1/info` as the hub answers it.
- [05-payments.json](05-payments.json): a grant is an input even with a fixed unlock $`t`$, because each packet's proof is random. Only $`T = tG`$ is recomputed.
- [06-locks.json](06-locks.json): the `kind` of a lock is `hash`, `point` or `tx`. Certificates, releases and the signatures of `pays/signature/*` are inputs, because their signatures and proofs are random.
- [07-contract.json](07-contract.json): a Base is given as `bytes` (a refusal edits one field of a valid Base), and a graph (`base`, `wallet_seed`, `opening_id`, `hub_secret`, `hmsg`, `funding`) gives each transaction as its unsigned serialization `tx`, its `txid` (the usual reversed text) and the `sighash` of input 0. The `sighash` of a terminal is `SIGHASH_ALL|ANYONECANPAY`, which the test checks against a signature the reference makes.
- [08-opening.json](08-opening.json): `setup` null in an Open means SP1's public setup, and `mock` is a boolean. A `check/*` vector gives the quote's bytes and in `change` what differs from a valid quote.
- [08-opening-hub.json](08-opening-hub.json): the signatures are inputs, because their auxiliary randomness is drawn. In `funded/ask` the proofs are `proof_0` and `proof_1`.
- [09-claim.json](09-claim.json): a claim is one object (`base`, `deposit`, `cap`, `keyset_id`, `b`, `items`, `sources`, `activations`, `tx_records`, `hold_set`), with the `kind` of an item or a source as the chapter's byte. `format` is `legacy`, `compact`, `lean` or `tx`.
- [09-claim-carriers.json](09-claim-carriers.json): an input `{"fill": "ab", "length": N}` stands for N repetitions of the byte. The `leaves/*` and `nulldata/*` vectors give a transaction (with and without its witness) and the filing it carries, empty when it carries none.
- [10-recovery.json](10-recovery.json): an `owed` vector gives `base` (its bytes), `checkpoint`, `headers` (empty), `filing`, `evidence` (the list's bytes), `b`, `E` and, where set, `flags`; `mask` and `invalid` are decimal strings. The filing's signatures are kept inputs.
- [11-statement.json](11-statement.json): a batch is `from` 1 (a start, with `checkpoint`) or 0 (a resume, with `journal`, `tip` and `tree`); a resume's output `verifies` is the journal whose receipt the program checks. Every `u128` is a decimal string.
- [11-statement-chain.json](11-statement-chain.json): a checkpoint is `bytes` or its fields (`profile`, `height`, `header`, `times`, `period`); in a push vector `checkpoint` is the state's bytes and `header` the 80 bytes pushed, and the output holds the state after it. Headers other than mainnet blocks 1 to 3 were mined at the lowest difficulty their profile allows.
- [12-swaps.json](12-swaps.json): a BOLT11 invoice is an input as text, made with a fixed timestamp. A `pinned/proof` is an input, since its signature is random.
- [13-swaps-onchain.json](13-swaps-onchain.json): a `tx` is a transaction's Bitcoin consensus serialization, a `funding` outpoint its 36-byte serialization, a `txid` the usual reversed text, and `g_P` and `g_Q` are 1 or -1. Signatures here are outputs: the reference signs a coin's spends without auxiliary randomness. A cosigned claim gives the starting signer's nonce secrets as inputs.
- [14-discovery.json](14-discovery.json) and the `open/*` vectors of [15-delivery.json](15-delivery.json): the input is a Nostr event's NIP-01 fields (`id`, `pubkey`, `created_at`, `kind`, `tags`, `content`, `sig`), then `role`, `network` and `now`, or `mailbox_secret`, `now`, `reads` and `seal_sig`. Signatures are random, so they are inputs; `seal_sig` is the signature inside the encrypted seal, kept so that the file can be rebuilt. A gift wrap is built with fixed NIP-44 nonces. `open/content-over-limit` describes its event (`content_bytes`) rather than giving it.
- [15-delivery-note.json](15-delivery-note.json): a `plaintext/*` vector builds a note from `payer_wallet_seed` and `payee_wallet_seed`, and an `open/*` vector gives `sealed` and the reader's seed; its output's `text` and `code` are `null` where the payee drops them, and `code` is the bytes of the code it keeps. Sealing draws nothing at random, so every value is rebuilt. These vectors are checked by a unit test, `payment_note::vectors` of `crates/licash-wallet/src/payment_note/vectors.rs`, because the functions are private to the crate.
- [16-codes.json](16-codes.json): in the frame vectors, `consumed` is the number of frames read, from the top of `frames`, when the message completes.
- [17-backups.json](17-backups.json): an object is given as a recipe (`seed`, `network`, `id`, `nonce`, `magic`, `made_at`, `part`, `parts`, `length`, `chunk`, `padding_byte`): an implementation builds it by [The sealed object](../17-backups.md#the-sealed-object) and checks `object_sha256` and `tag`, or that its reader refuses it. The fields `sealed_id`, `sealed_seed`, `xor_at`, `drop_last_byte` and `append_zero_byte` each break one rule on purpose. `object_of` names the vector whose object a body carries. Notes, keysets and releases are placeholder bytes: the vectors check the framing, not that notes rebuild. The chunks of the `join/*` vectors are short; a writer cuts at 32,710 bytes.
- [17-backups-folder.json](17-backups-folder.json): a sealed file is given as `sealed`, built by [The sealed file](../17-backups.md#the-sealed-file) (`seal/*` give every input and the nonce) or, for a snapshot, kept bytes whose gzip is the compressor's. `unpack/*` give the reader's `seed`, `network` and `most_unpacked` (a decimal string) and, when it accepts, the `manifest` and each file in hex. An input `{"fill": "ab", "length": N}` stands for N repetitions of the byte. A `generation` is a decimal string, except inside a manifest body, where it is a JSON number.
- [17-backups-contracts.json](17-backups-contracts.json): a body, status or recovery vector gives its fields, and its output the bytes; a reader reads the bytes back to the fields, and a refusal gives bytes only. A fold txid is the 32 bytes in consensus (internal) order, and a deposit is 36 consensus bytes. `real/funded` is a kept input, since a contract's compact state is random: its digests and lengths cannot be rebuilt without the holder. These vectors are checked by a unit test, `holder::backup::vectors` of `apps/contracts/src/holder/backup/vectors.rs`, because the record types are private to the crate.
- [18-chain-data.json](18-chain-data.json): a `tx` is a transaction's consensus serialization and `prevouts` the scripts its inputs spend, in input order. A key or tweak that does not exist is `null` (`{"tweak": null}`, `{"key": null}`), not a refusal. A scan's `addend` is what the spend key adds to $`b_{\mathrm{spend}}`$: $`t_k`$, plus $`\mathit{label}_m`$ when labeled.
- [19-bridge.json](19-bridge.json): `at` is a decimal string in the digest and signature vectors (a signed 64-bit integer). A vector of a JSON form names the reference's type in `type`. The sealed export is an input, and its reader is the owner's wallet at `nostr`.
- [19-bridge-export.json](19-bridge-export.json): the notes are real, of the wallet of seed `[2; 32]` under the hub of seed `00 01 .. 1f`, at indexes 0 and 1. A `claim_note` is kept, since a note's proof is random, and so is `real/empty`, an export of the reference's writer, which draws its ephemeral key itself; every other export is sealed from a fixed `ephemeral_secret`. The locks' signed proposals are placeholder bytes, so only a lock of a keyset the reader does not hold is accepted; `reader_keysets` lists the keysets the reader holds. These vectors are checked by a unit test, `imports::vectors` of `crates/licash-wallet/src/imports/vectors.rs`, because the export's key is private to the crate.
