# Registry

This appendix lists the strings and numbers that keep one use of a hash, a key or a byte encoding apart from another: the domain tags of the hashes, the magic prefixes of the byte encodings and the prefixes of the text forms, and the Nostr kinds, feature names, problem codes, versions, graph ids and protocol constants. It ends with the outside specifications the chapters cite. Each entry links the chapter that specifies it, and that chapter decides what the entry means, how its inputs are laid out and what a reader MUST do with it. Where a chapter and the reference implementation differ, the implementation is right and the difference is a bug in this specification.

## Domain tags of TH

**Reference:** `crates/licash/src/crypto.rs` (`tagged_hash`, `scalar_from_hash`), and the literals at the uses named in each chapter, mostly under `crates/licash/src/` (`note.rs`, `value.rs`, `spend.rs`, `source.rs`, `claim.rs`, `authorization.rs`), `crates/licash-wallet/src/` (`code.rs`, `checkpoint.rs`, `payment_note.rs`), `crates/licash-api/src/` (`inbox.rs`, `lib.rs`), `apps/contracts/src/lib.rs`

Each tag is passed to $`\mathrm{TH}`$ or $`\mathrm{THs}`$ of [01-primitives.md](01-primitives.md#hashes): the SHA-256 of the tag bytes followed by the parts, with no length and no terminator. The tags are in byte order.

| Tag | Used for | Chapter |
| --- | --- | --- |
| `licash donation name\x00` | Name of a donation code's Lightning Address | [16-codes.md](16-codes.md#the-lightning-address) |
| `licash-hub/nostr` | The reference hub's Nostr secret key, from its seed | [14-discovery.md](14-discovery.md#keys) |
| `licash/authorize-grant/v3` | Digest a payer signs to authorize a grant | [05-payments.md](05-payments.md#authorization) |
| `licash/authorize-plain/v2` | Digest an owner signs to authorize a proposal id or a release | [05-payments.md](05-payments.md#authorization) |
| `licash/base/v8` | Digest of a Base | [07-contract.md](07-contract.md#bytes) |
| `licash/bearer/drop` | Secret of a bearer drop, from the note's seed | [16-codes.md](16-codes.md#the-bytes-of-a-drop) |
| `licash/bearer/drop/mailbox` | Nostr secret key of a bearer drop's mailbox | [16-codes.md](16-codes.md#the-bytes-of-a-drop) |
| `licash/bearer/id` | Identifier of a bearer note | [16-codes.md](16-codes.md#the-identifier) |
| `licash/bridge/account` | A wallet's secret key at a bridge | [19-bridge.md](19-bridge.md#the-account-key) |
| `licash/bridge/payout` | Key a bridge sends an account's payout under | [19-bridge.md](19-bridge.md#payout) |
| `licash/bridge/request/v2` | Digest of a signed bridge request | [19-bridge.md](19-bridge.md#the-digest) |
| `licash/bridges/seed` | Root of a wallet's bridge keys, from its seed | [16-codes.md](16-codes.md#what-the-seed-derives) |
| `licash/chain/empty` | Empty leaf of the header chain's Merkle tree | [11-statement.md](11-statement.md#the-chain-program) |
| `licash/chain/frontier` | Digest of the frontier of the header chain's tree | [11-statement.md](11-statement.md#the-chain-program) |
| `licash/chain/leaf` | Leaf of the header chain's Merkle tree | [11-statement.md](11-statement.md#the-chain-program) |
| `licash/chain/node` | Inner node of the header chain's Merkle tree | [11-statement.md](11-statement.md#the-chain-program) |
| `licash/checkpoint/body` | Digest of a backup's body | [17-backups.md](17-backups.md#what-is-backed-up) |
| `licash/checkpoint/id` | Backup id key, from the seed and the network | [17-backups.md](17-backups.md#keys-and-identifiers) |
| `licash/checkpoint/key` | Backup seal key, from the seed and the network | [17-backups.md](17-backups.md#keys-and-identifiers) |
| `licash/checkpoint/object` | Id of a backup's checkpoint object | [17-backups.md](17-backups.md#keys-and-identifiers) |
| `licash/checkpoint/record` | Id of a backup's record object | [17-backups.md](17-backups.md#keys-and-identifiers) |
| `licash/claim-activations/v2` | Root of a claim's activation records | [09-claim.md](09-claim.md#the-claim-digest) |
| `licash/claim-body/v3` | Root of a claim's body without transaction records | [09-claim.md](09-claim.md#the-claim-digest) |
| `licash/claim-body/v4` | Root of a claim's body with transaction records | [09-claim.md](09-claim.md#the-claim-digest) |
| `licash/claim-items/v3` | Root of a claim's items | [09-claim.md](09-claim.md#the-claim-digest) |
| `licash/claim-source-references/v2` | Root of a claim's source references | [09-claim.md](09-claim.md#the-claim-digest) |
| `licash/claim-sources/v2` | Root of the metadata of a claim's sources | [09-claim.md](09-claim.md#the-claim-digest) |
| `licash/claim-tx-records/v1` | Root of a claim's transaction records | [09-claim.md](09-claim.md#the-claim-digest) |
| `licash/claim/v4` | The claim digest $`E`$ | [09-claim.md](09-claim.md#the-claim-digest) |
| `licash/code/hub` | Hub id, from the hub's address | [16-codes.md](16-codes.md#the-hub-id) |
| `licash/code/seed` | Seed of an extra payment code | [16-codes.md](16-codes.md#what-the-seed-derives) |
| `licash/codes/seed` | Root of a wallet's extra codes, from its seed | [16-codes.md](16-codes.md#what-the-seed-derives) |
| `licash/contract-backup/recovery/v1` | Key of the backup record of a contract's recovery | [17-backups.md](17-backups.md#the-record-keys) |
| `licash/contract-backup/v1` | Key of the backup record of a contract | [17-backups.md](17-backups.md#the-record-keys) |
| `licash/contract-open/v1` | Digest a holder's deposit key signs to open a contract | [08-opening.md](08-opening.md#open) |
| `licash/contract/holder` | Root of a holder's keys for one contract | [07-contract.md](07-contract.md#derivation) |
| `licash/contract/hub` | Root of a hub's keys for one contract | [07-contract.md](07-contract.md#derivation) |
| `licash/contract/seed` | A wallet's contract seed, from its seed | [16-codes.md](16-codes.md#what-the-seed-derives) |
| `licash/contracts/dispute/v1` | Digest signed with the claim key to dispute off chain | [10-recovery.md](10-recovery.md#the-dispute-route-test-feature) |
| `licash/contracts/evidence/v1` | Digest signed with the claim key to ask for evidence | [10-recovery.md](10-recovery.md#the-evidence-route) |
| `licash/contracts/fold-ask/v1` | Digest signed to ask a hub to fold a contract | [08-opening.md](08-opening.md#what-is-signed) |
| `licash/contracts/proof/v1` | Digest signed with the claim key to ask for a proof | [10-recovery.md](10-recovery.md#the-proof-route) |
| `licash/ecdh` | Receipt secret shared by payer and payee of a payment | [02-notes.md](02-notes.md#paying-an-address) |
| `licash/funded-outputs/v3` | Root of a contract's funded outputs | [07-contract.md](07-contract.md#the-root-of-the-funded-outputs) |
| `licash/funded-preimage/v2` | Preimage of the lock that issues a contract's funded notes | [08-opening.md](08-opening.md#funded-notes) |
| `licash/grant-commitment/v3` | Commitment of a grant's head | [05-payments.md](05-payments.md#the-head-and-its-commitment) |
| `licash/grant/v3` | Digest of a grant's rest | [05-payments.md](05-payments.md#the-head-and-its-commitment) |
| `licash/header-checkpoint/v2` | Commitment to a header checkpoint | [11-statement.md](11-statement.md#commitment) |
| `licash/hold-note-authorization/v2` | Digest a hold signature signs | [09-claim.md](09-claim.md#what-is-signed) |
| `licash/hold-set/v2` | Root of a claim's hold set | [09-claim.md](09-claim.md#the-hold-root) |
| `licash/hold-tweak/v2` | Tweak of an output's hold key $`Q`$ | [02-notes.md](02-notes.md#paying-an-address) |
| `licash/hp/request-keys` | Digest of a holder's request keys | [07-contract.md](07-contract.md#the-digest-of-the-holders-request-keys) |
| `licash/hp/word` | The word of a contract, from its Base digest | [11-statement.md](11-statement.md#public-values) |
| `licash/hub/identity/v1` | Identity of a hub | [04-hub-api.md](04-hub-api.md#the-hub-identity) |
| `licash/inbox/ack` | Acknowledgement that the payee holds a payment | [15-delivery.md](15-delivery.md#the-receipt-secret) |
| `licash/inbox/commitment` | Commitment of an acknowledgement | [15-delivery.md](15-delivery.md#the-receipt-secret) |
| `licash/inbox/key` | Key the payee shows a hub to take a payment from its inbox | [15-delivery.md](15-delivery.md#the-receipt-secret) |
| `licash/inbox/tag` | Tag by which a payee finds a payment in the feed | [15-delivery.md](15-delivery.md#the-receipt-secret) |
| `licash/inquiry/v1` | Digest signed to inquire about a note | [05-payments.md](05-payments.md#inquiries) |
| `licash/issuer/admission/v4` | Admission secret of an issuer key, from a hub's seed | [02-notes.md](02-notes.md#how-a-hub-derives-its-secrets) |
| `licash/issuer/value/v4` | Value seed of a keyset, from a hub's seed | [02-notes.md](02-notes.md#how-a-hub-derives-its-secrets) |
| `licash/keyset/v4` | Id of a note keyset | [02-notes.md](02-notes.md#the-note-keyset) |
| `licash/lock-admission/v2` | Retired: what a certificate of an earlier format signed | [06-locks.md](06-locks.md#what-the-hub-signs) |
| `licash/mailbox` | A wallet's Nostr mailbox secret key, from its seed | [15-delivery.md](15-delivery.md#the-mailbox-key-and-the-relays) |
| `licash/note/dh` | Secret of the proof of a payer's code in a payment note | [15-delivery.md](15-delivery.md#the-proof-of-the-payers-code) |
| `licash/note/from` | Digest of the proof of a payer's code in a payment note | [15-delivery.md](15-delivery.md#the-proof-of-the-payers-code) |
| `licash/note/key` | Key a payment note is sealed under | [15-delivery.md](15-delivery.md#sealing) |
| `licash/notes/export` | Key a bridge's sealed export is sealed under | [19-bridge.md](19-bridge.md#the-sealed-export) |
| `licash/offer/v1` | Digest a hold signature of an offer signs | [05-payments.md](05-payments.md#hold-signatures) |
| `licash/point-lock-admission/v1` | What a hub signs to certify a point lock | [06-locks.md](06-locks.md#what-the-hub-signs) |
| `licash/point-lock-terms/v1` | Root of a point lock's terms | [06-locks.md](06-locks.md#digests) |
| `licash/receive/owner` | Seed of a one-time owner, from its root | [16-codes.md](16-codes.md#what-the-seed-derives) |
| `licash/receive/seed` | Root of a wallet's one-time owners, from its seed | [16-codes.md](16-codes.md#what-the-seed-derives) |
| `licash/root/hold/v2` | Hold root `b_h`, from a wallet's seed | [02-notes.md](02-notes.md#owner-keys-and-the-address) |
| `licash/root/scan/v2` | Scan key `b_v`, from a wallet's seed | [02-notes.md](02-notes.md#owner-keys-and-the-address) |
| `licash/root/spend/v2` | Spend root `b_s`, from a wallet's seed | [02-notes.md](02-notes.md#owner-keys-and-the-address) |
| `licash/seed` | Seed of an output's owner key, from the receipt secret | [02-notes.md](02-notes.md#paying-an-address) |
| `licash/source-inputs/v3` | Root of the inputs of a lock's source | [06-locks.md](06-locks.md#what-the-hub-signs) |
| `licash/source-proposal/v3` | Id of a proposal, of a lock proposal and of a release | [05-payments.md](05-payments.md#proposal-id) |
| `licash/timed-lock-admission/v1` | What a hub signs to certify a hash lock | [06-locks.md](06-locks.md#what-the-hub-signs) |
| `licash/timed-lock-terms/v1` | Root of a hash lock's terms | [06-locks.md](06-locks.md#digests) |
| `licash/tweak` | Tweak of an output's owner key $`P`$ | [02-notes.md](02-notes.md#paying-an-address) |
| `licash/tx-lock-admission/v1` | What a hub signs to certify a transaction lock | [06-locks.md](06-locks.md#what-the-hub-signs) |
| `licash/tx-lock-terms/v1` | Root of a transaction lock's terms | [06-locks.md](06-locks.md#digests) |
| `licash/value/amount` | Mask of an output's amount, from the receipt secret | [02-notes.md](02-notes.md#paying-an-address) |
| `licash/value/balance` | Challenge of a balance proof | [03-note-proofs.md](03-note-proofs.md#the-balance-proof) |
| `licash/value/is` | Challenge of an issuance proof | [03-note-proofs.md](03-note-proofs.md#issuance) |
| `licash/value/key` | Secret of a value key, from a keyset's value seed | [02-notes.md](02-notes.md#how-a-hub-derives-its-secrets) |
| `licash/value/keyset` | Id of a value keyset | [02-notes.md](02-notes.md#the-value-keyset) |
| `licash/value/m` | Attribute $`m`$ of a note, from its owner and hold keys | [02-notes.md](02-notes.md#the-commitment) |
| `licash/value/public` | Public context, and challenge of a public amount proof | [03-note-proofs.md](03-note-proofs.md#the-public-context) |
| `licash/value/range` | Challenge of a range proof | [03-note-proofs.md](03-note-proofs.md#the-range-proof) |
| `licash/value/release` | Challenge of the opening proof of a release | [06-locks.md](06-locks.md#what-shows-the-output-is-the-locks) |
| `licash/value/s` | Blinding scalar of an output's commitment, from the receipt secret | [02-notes.md](02-notes.md#paying-an-address) |
| `licash/value/seal` | Challenge of a sealed issuance | [03-note-proofs.md](03-note-proofs.md#sealed-issuance) |
| `licash/value/show` | Challenge of the showing of a credential | [03-note-proofs.md](03-note-proofs.md#showing-a-credential) |
| `licash/value/u` | Issuance nonce $`u`$ of a commitment (reference default) | [03-note-proofs.md](03-note-proofs.md#issuance) |
| `licash/value/u-key` | Key of a keyset's issuance nonces, from its value seed | [02-notes.md](02-notes.md#how-a-hub-derives-its-secrets) |
| `lichen/hp/contract` | Digest of a contract's deposit, checkpoint and work | [11-statement.md](11-statement.md#public-values) |

## Tags of TH340

**Reference:** `crates/licash-onchain/src/key_agg.rs` (`tagged`, `key_agg`), `crates/licash-onchain/src/silent.rs` (`tagged`, `Scanner::fallback`), `crates/licash-onchain/src/silent_claim.rs` (`tagged`, `challenge`), `crates/licash-onchain/src/cosign.rs` (`deterministic_nonce`), `apps/mobile/core/src/snapshot.rs` (`tagged`)

Each tag is passed to $`\mathrm{TH340}`$, the tagged hash of BIP340 ([01-primitives.md](01-primitives.md#hashes)): $`\mathrm{SHA256}(\mathrm{SHA256}(\mathit{tag}) \mathbin{\Vert} \mathrm{SHA256}(\mathit{tag}) \mathbin{\Vert} \mathit{parts})`$.

| Tag | Used for | Defined by | Chapter |
| --- | --- | --- | --- |
| `BIP0340/challenge` | Challenge of a BIP340 signature | BIP340 | [01-primitives.md](01-primitives.md#verification) |
| `BIP0352/Inputs` | Input hash of a silent payment | BIP352 | [13-swaps-onchain.md](13-swaps-onchain.md#the-output) |
| `BIP0352/Label` | Tweak of a labeled silent payment key | BIP352 | [18-chain-data.md](18-chain-data.md#finding-silent-payments-with-tweaks) |
| `BIP0352/SharedSecret` | Tweak of an output of a silent payment | BIP352 | [13-swaps-onchain.md](13-swaps-onchain.md#the-output) |
| `KeyAgg coefficient` | Coefficient of a key in an aggregate key | BIP327 | [13-swaps-onchain.md](13-swaps-onchain.md#internal-key) |
| `KeyAgg list` | Hash of the list of aggregated keys | BIP327 | [13-swaps-onchain.md](13-swaps-onchain.md#internal-key) |
| `MuSig/deterministic/nonce` | Deterministic nonce of the cosigner that signs last | BIP327 | [13-swaps-onchain.md](13-swaps-onchain.md#key-aggregation-and-signing) |
| `MuSig/noncecoef` | Coefficient of the aggregate nonces | BIP327 | [13-swaps-onchain.md](13-swaps-onchain.md#key-aggregation-and-signing) |
| `TapBranch` | Hash of a Taproot branch | BIP341 | [13-swaps-onchain.md](13-swaps-onchain.md#tree-output-key-and-address) |
| `TapLeaf` | Hash of a Taproot leaf | BIP341 | [13-swaps-onchain.md](13-swaps-onchain.md#tree-output-key-and-address) |
| `TapTweak` | Tweak of a Taproot output key | BIP341 | [13-swaps-onchain.md](13-swaps-onchain.md#tree-output-key-and-address) |
| `licash/backup/blob` | Name of a folder backup's blob, from the seal key and the digest of the state | Licash | [17-backups.md](17-backups.md#folder-keys-and-names) |
| `licash/backup/folder` | Folder id of a folder backup, from the seed and the network | Licash | [17-backups.md](17-backups.md#folder-keys-and-names) |
| `licash/backup/key` | Seal key of a folder backup's files, from the seed and the network | Licash | [17-backups.md](17-backups.md#folder-keys-and-names) |
| `licash/payout-share` | Challenge of a silent payout's share proof | Licash | [13-swaps-onchain.md](13-swaps-onchain.md#the-share) |
| `licash/payout-share-nonce` | Nonce of a silent payout's share proof | Licash | [13-swaps-onchain.md](13-swaps-onchain.md#the-share) |
| `licash/silent/fallback` | Tweak of a fallback output of silent payment keys | Licash | [18-chain-data.md](18-chain-data.md#fallback-outputs) |

## Other domain strings

**Reference:** `crates/licash/src/value.rs` (`H_MESSAGE`, `H_DST`, `OWN_LOCK_PURPOSE`, `public_context`), `crates/licash-onchain/src/silent.rs` (`Keys::from_seed`)

Strings that separate one use from another without being the tag of a $`\mathrm{TH}`$. A string with a `\x` escape has that byte in its place.

| String | Bytes in hex | Used for | Chapter |
| --- | --- | --- | --- |
| `licash/value/H` | `6c69636173682f76616c75652f48` | Message hashed to the curve to give the second generator $`H`$ | [01-primitives.md](01-primitives.md#the-second-generator-h) |
| `LICASH-VALUE-H\x01` | `4c49434153482d56414c55452d4801` | Domain separation tag of that hash to the curve | [01-primitives.md](01-primitives.md#the-second-generator-h) |
| `Bitcoin seed` | `426974636f696e2073656564` | HMAC-SHA512 key of BIP32's master key, for the silent payment keys of the wallet seed | [16-codes.md](16-codes.md#what-the-seed-derives) |
| `lock` | `6c6f636b` | Purpose of the public context of a hub's own lock | [03-note-proofs.md](03-note-proofs.md#the-public-context) |

## Magic prefixes

**Reference:** `crates/licash/src/` (`note.rs`, `authorization.rs`, `release.rs`, `spend.rs`, `source.rs`, `chain.rs`, `base.rs`, `recovery.rs`, `value.rs`), `crates/licash-contract/src/wire.rs` (`MAGIC`, `VERSION`, `VERSION_WOTS`), `crates/licash-wallet/src/` (`txlocks.rs`, `checkpoint.rs`, `bearer.rs`, `bearer_drop.rs`, `imports.rs`, `payment_note.rs`), `apps/mobile/core/src/snapshot.rs` (`MAGIC`)

A prefix is the first bytes of the encoding it starts, and a reader MUST refuse bytes that do not start with the one expected. A `\x` escape is one byte. The version and format bytes in the last rows are alone at the head of their encodings. The length is in bytes.

| Prefix | Bytes in hex | Length | What it starts | Chapter |
| --- | --- | --- | --- | --- |
| `LICASH-KS\x07` | `4c49434153482d4b5307` | 10 | Note keyset | [02-notes.md](02-notes.md#the-note-keyset) |
| `LICASH-NT\x07` | `4c49434153482d4e5407` | 10 | Note | [02-notes.md](02-notes.md#the-note) |
| `LICASH-SP\x03` | `4c49434153482d535003` | 10 | Proposal, and the body a release signs | [05-payments.md](05-payments.md#bytes) |
| `LICASH-GR\x04` | `4c49434153482d475204` | 10 | Grant | [05-payments.md](05-payments.md#the-grant) |
| `LICASH-SS\x03` | `4c49434153482d535303` | 10 | Signed proposal | [05-payments.md](05-payments.md#signed-proposal) |
| `LICASH-SRC\x03` | `4c49434153482d53524303` | 11 | Source of a hash lock | [06-locks.md](06-locks.md#bytes) |
| `LICASH-SRC\x04` | `4c49434153482d53524304` | 11 | Source of a transaction lock | [06-locks.md](06-locks.md#bytes) |
| `LICASH-SRC\x05` | `4c49434153482d53524305` | 11 | Source of a point lock | [06-locks.md](06-locks.md#bytes) |
| `LICASH-ACT\x01` | `4c49434153482d41435401` | 11 | Activation of a lock on Bitcoin | [06-locks.md](06-locks.md#the-activation-output) |
| `LICASH-RELEASE\x01` | `4c49434153482d52454c4541534501` | 15 | Release of a lock's outputs | [06-locks.md](06-locks.md#the-release) |
| `LCTL\x01` | `4c43544c01` | 5 | Handover of a transaction lock | [06-locks.md](06-locks.md#paying-a-transaction-lock-the-handover) |
| `LICASH-BASE\x08` | `4c49434153482d4241534508` | 12 | Base | [07-contract.md](07-contract.md#bytes) |
| `LCOP\x00\x03` | `4c434f500003` | 6 | Envelope of an opening, version 3 | [08-opening.md](08-opening.md#the-envelope) |
| `LCOP\x00\x04` | `4c434f500004` | 6 | Envelope of an opening, version 4 | [08-opening.md](08-opening.md#the-envelope) |
| `LICASH-P\x02` | `4c49434153482d5002` | 9 | Publication, Legacy format | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-P\x03` | `4c49434153482d5003` | 9 | Publication, Compact and Lean formats | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-P\x04` | `4c49434153482d5004` | 9 | Publication, Tx format | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-F\x01` | `4c49434153482d4601` | 9 | Filing, Legacy format, plain | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-F\x02` | `4c49434153482d4602` | 9 | Filing, Legacy format, anchored | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-F\x03` | `4c49434153482d4603` | 9 | Filing, Legacy format, funded | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-F\x11` | `4c49434153482d4611` | 9 | Filing, Compact and Lean formats, plain | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-F\x12` | `4c49434153482d4612` | 9 | Filing, Compact and Lean formats, anchored | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-F\x13` | `4c49434153482d4613` | 9 | Filing, Compact and Lean formats, funded | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-F\x21` | `4c49434153482d4621` | 9 | Filing, Tx format, plain | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-F\x22` | `4c49434153482d4622` | 9 | Filing, Tx format, anchored | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-F\x23` | `4c49434153482d4623` | 9 | Filing, Tx format, funded | [09-claim.md](09-claim.md#the-published-bytes) |
| `LICASH-CP\x02` | `4c49434153482d435002` | 10 | Checkpoint of the header chain | [11-statement.md](11-statement.md#bytes) |
| `LCK1` | `4c434b31` | 4 | Plaintext of a sealed backup object | [17-backups.md](17-backups.md#the-sealed-object) |
| `LCAB` | `4c434142` | 4 | Sealed file of a folder backup, a snapshot or a blob | [17-backups.md](17-backups.md#the-sealed-file) |
| `LCOC` | `4c434f43` | 4 | Compact holder state in a contract's backup record | [17-backups.md](17-backups.md#the-compact-holder-state) |
| `\x01` | `01` | 1 | Body of a contract's backup record (kind byte) | [17-backups.md](17-backups.md#the-contract-body) |
| `\x02` | `02` | 1 | Body of a recovery's backup record (kind byte) | [17-backups.md](17-backups.md#the-recovery-body) |
| `\x01` | `01` | 1 | Status of a contract's backup record (version byte) | [17-backups.md](17-backups.md#the-status) |
| `\x01` | `01` | 1 | Payment note plaintext (format byte) | [15-delivery.md](15-delivery.md#the-plaintext) |
| `\x01` | `01` | 1 | Bearer drop (version byte) | [16-codes.md](16-codes.md#the-bytes-of-a-drop) |
| `\x02` | `02` | 1 | Bearer note (version byte) | [16-codes.md](16-codes.md#the-bytes-of-a-bearer-note) |
| `\x03` | `03` | 1 | Sealed export of notes only (format byte) | [19-bridge.md](19-bridge.md#the-sealed-export) |
| `\x04` | `04` | 1 | Sealed export that holds lock refunds (format byte) | [19-bridge.md](19-bridge.md#the-sealed-export) |
| `\x01` | `01` | 1 | Range proof (version byte) | [03-note-proofs.md](03-note-proofs.md#the-range-proof) |

### Text forms

**Reference:** `crates/licash-wallet/src/code.rs` (`LicashCode::hrp`, `PaymentCode`), `crates/licash-wallet/src/bearer.rs` (`UR_TYPE`), `crates/licash-wallet/src/bearer_drop.rs`, `crates/licash-wallet/src/locks/receipts/code.rs`, `crates/licash-wallet/src/lnurl.rs`, `crates/licash-onchain/src/silent.rs` (`SpAddress`)

| HRP or scheme | Network | What | Chapter |
| --- | --- | --- | --- |
| `licash` | Mainnet | Payment code, bech32m human-readable part | [16-codes.md](16-codes.md#the-text-of-a-code) |
| `tlicash` | Regtest, default signet, Mutinynet | Payment code, bech32m human-readable part | [16-codes.md](16-codes.md#the-text-of-a-code) |
| `licashbearer` | Mainnet | Bearer note, bech32m human-readable part | [16-codes.md](16-codes.md#the-text-of-a-bearer-note) |
| `tlicashbearer` | Regtest, default signet, Mutinynet | Bearer note, bech32m human-readable part | [16-codes.md](16-codes.md#the-text-of-a-bearer-note) |
| `licashdrop` | Mainnet | Bearer drop, bech32m human-readable part | [16-codes.md](16-codes.md#the-text-of-a-drop) |
| `tlicashdrop` | Regtest, default signet, Mutinynet | Bearer drop, bech32m human-readable part | [16-codes.md](16-codes.md#the-text-of-a-drop) |
| `licashreceipt` | Mainnet | Receipt offer, bech32m human-readable part | [16-codes.md](16-codes.md#the-compact-code) |
| `tlicashreceipt` | Regtest, default signet, Mutinynet | Receipt offer, bech32m human-readable part | [16-codes.md](16-codes.md#the-compact-code) |
| `licashproof` | Mainnet | Receipt proof, bech32m human-readable part | [16-codes.md](16-codes.md#the-compact-code) |
| `tlicashproof` | Regtest, default signet, Mutinynet | Receipt proof, bech32m human-readable part | [16-codes.md](16-codes.md#the-compact-code) |
| `licash-receipt:` | All | Prefix of the legacy JSON text of a receipt offer | [16-codes.md](16-codes.md#the-text-of-an-offer) |
| `licash-proof:` | All | Prefix of the legacy text of a receipt proof | [16-codes.md](16-codes.md#the-text-of-a-proof) |
| `licash:` | All | URI scheme of a payment URI, and the scheme before a bearer note, a bearer drop, or the compact code of a receipt offer or proof | [16-codes.md](16-codes.md#the-licash-uri) |
| `ur:licash-bearer/` | All | Prefix of the frames of an animated QR code of a bearer note | [16-codes.md](16-codes.md#the-qr-form-of-a-bearer-note) |
| `bitcoin:` | All | URI scheme of a Bitcoin payment URI | [16-codes.md](16-codes.md#codes-to-pay-on-bitcoin) |
| `sp` | Mainnet | Silent payment address, bech32m human-readable part (BIP352) | [16-codes.md](16-codes.md#codes-to-pay-on-bitcoin) |
| `tsp` | Regtest, default signet, Mutinynet | Silent payment address, bech32m human-readable part (BIP352) | [16-codes.md](16-codes.md#codes-to-pay-on-bitcoin) |
| `lnurl` | All | LNURL of a donation code, bech32 human-readable part | [16-codes.md](16-codes.md#the-lnurl) |
| `lightning:` | All | Scheme a reader accepts before an LNURL or a Lightning Address, never written | [16-codes.md](16-codes.md#reading-an-lnurl-or-a-lightning-address) |

## Nostr event kinds

**Reference:** `apps/nostr/src/announce.rs` (`KIND`, `Role`), `apps/nostr/src/mailbox/envelope.rs` (`PAYMENT`, `DROP`, `wrap`, `open`), `apps/bridge/src/nwc.rs` (`info_event`, `addressed`, `reply`), `apps/bridge/src/lnurl.rs` (`zap_request`), the `nostr` 0.45 crate (`Kind`: the seal, the gift wrap, the Nostr Wallet Connect and zap kinds)

| Kind | Used for | Who publishes | Chapter |
| --- | --- | --- | --- |
| `38338` | The announcement of a service, addressable. Tags `d` and `t` by role: hub `hub` and `licash-hub`, swap provider `swaps` and `licash-swaps`, bridge `bridge` and `licash-bridge`; a third tag `expiration` | A hub, a swap provider or a bridge, signed by its own announcing key | [14-discovery.md](14-discovery.md#the-event), [Tags](14-discovery.md#tags) |
| `8338` | The rumor of a mailed payment: the `Payment` as JSON in `content`, no tags, never signed | The payer's one-off key, inside a seal | [15-delivery.md](15-delivery.md#the-rumor) |
| `8339` | The rumor of a bearer drop: the bearer note's text in `content`, no tags, never signed | The sender's one-off key, inside a seal | [15-delivery.md](15-delivery.md#drops) |
| `13` | The seal around a rumor (NIP-59), no tags, encrypted to the mailbox key | The payer's one-off key | [15-delivery.md](15-delivery.md#the-seal-and-the-gift-wrap) |
| `1059` | The gift wrap around a seal (NIP-59), tags `p`, `expiration` and `nonce`; what a payee asks relays for | A fresh key of the payer, used once | [15-delivery.md](15-delivery.md#the-seal-and-the-gift-wrap), [Relay filters](15-delivery.md#relay-filters) |
| `13194` | The info event of Nostr Wallet Connect (NIP-47): the six methods in `content`, one tag `encryption` | The bridge, signed by its service key | [19-bridge.md](19-bridge.md#the-info-event) |
| `23194` | A Nostr Wallet Connect request | An NWC client, signed by its connection's key | [19-bridge.md](19-bridge.md#requests) |
| `23195` | A Nostr Wallet Connect response | The bridge, signed by its service key | [19-bridge.md](19-bridge.md#responses) |
| `23196`, `23197` | The notifications of NIP-47: a bridge sends none and declares none | Nobody | [19-bridge.md](19-bridge.md#notifications) |
| `9734` | A zap request (NIP-57), carried in the `nostr` parameter of an address's callback and checked by the bridge | The zapper's client | [19-bridge.md](19-bridge.md#zap-requests) |
| `9735` | A zap receipt (NIP-57) | The bridge, signed by its service key | [19-bridge.md](19-bridge.md#the-zap-receipt) |

## Feature names

**Reference:** `crates/licash-api/src/lib.rs` (`FEATURE_REFUND_RELEASED`, `FEATURE_LOCK_VOID`, `FEATURE_TX_LOCKS`, `FEATURE_POINT_LOCKS`, `FEATURE_DUST_DONATIONS`, `FEATURE_COSIGN`, `FEATURE_FORCED_DISPUTES`), `crates/licash-api/src/inbox.rs` (`FEATURE_NOTE`), `crates/licash-api/src/swaps.rs` (`FEATURE_RECEIVE_EXACT`, `FEATURE_LIGHTNING_QUOTE`, `FEATURE_RELEASE`, `FEATURE_POINT_SWAPS`, `FEATURE_PARTS`, `FEATURE_COSIGN`)

A feature is a string in the `features` array of an info document. A name is meant by the document that lists it: `point-locks` is a hub's feature and a swap provider's, two promises under one name, and `cosign` is a swap provider's only. The bridge's info document has no `features` field ([19-bridge.md](19-bridge.md#the-info-document)): a bridge names none.

| Name | Named by | What it promises | Chapter |
| --- | --- | --- | --- |
| `refund-released` | Hub | It serves `POST /v1/refund/released`, the refund of a lock before it expires on the release of its Pay outputs | [04-hub-api.md](04-hub-api.md#features), [06-locks.md](06-locks.md#post-v1refundreleased) |
| `lock-void` | Hub | It serves `POST /v1/lock/void`, the refund of a lock request it never admitted | [04-hub-api.md](04-hub-api.md#features), [06-locks.md](06-locks.md#voiding-a-lock-request-post-v1lockvoid) |
| `tx-locks` | Hub | It admits locks of a transaction's terms: every one of its contracts reads them | [04-hub-api.md](04-hub-api.md#features), [06-locks.md](06-locks.md#transaction-terms) |
| `point-locks` | Hub | It admits point locks: every one of its contracts reads them | [04-hub-api.md](04-hub-api.md#features), [06-locks.md](06-locks.md#point-terms) |
| `point-locks` | Swap provider | It takes swaps of notes under point locks, between hubs that name `point-locks` themselves | [12-swaps.md](12-swaps.md#features), [Swapping notes between hubs](12-swaps.md#swapping-notes-between-hubs) |
| `dust-donations` | Hub | It takes a dust donation: a spend of one output whose inputs are all its fee | [04-hub-api.md](04-hub-api.md#features), [05-payments.md](05-payments.md#dust-donations) |
| `note` | Hub | It keeps the sealed payment note of `keep.note` with the payment | [04-hub-api.md](04-hub-api.md#features), [15-delivery.md](15-delivery.md#terms) |
| `inbox-batches` | Hub | It serves the recent inbox head and numbered binary batches | [15-delivery.md](15-delivery.md#shared-inbox-batches) |
| `forced-disputes` | Hub, on a test network only | It disputes a contract's claim on its holder's request though the claim is owed whole, and serves the dispute route | [04-hub-api.md](04-hub-api.md#features), [10-recovery.md](10-recovery.md#the-dispute-route-test-feature) |
| `parts` | Swap provider | It takes a swap paid by several locks at as many hubs | [12-swaps.md](12-swaps.md#features), [Swaps paid by several locks](12-swaps.md#swaps-paid-by-several-locks) |
| `release` | Swap provider | It answers `POST /v1/swaps/release`, giving up a lock | [12-swaps.md](12-swaps.md#features), [Giving up a lock](12-swaps.md#giving-up-a-lock) |
| `lightning-quote` | Swap provider | It answers `POST /v1/swaps/lightning-quote`, locking and recording nothing | [12-swaps.md](12-swaps.md#features), [Quoting an invoice](12-swaps.md#quoting-an-invoice) |
| `receive-exact` | Swap provider | The invoice of a receipt may ask an amount of the wallet's choosing and commit to a description's hash | [12-swaps.md](12-swaps.md#features), [The request to receive](12-swaps.md#the-request-to-receive) |
| `cosign` | Swap provider | It signs the other half of a MuSig2 key-path claim of a payout's coin, and claims a deposit's coin by its key path | [12-swaps.md](12-swaps.md#features), [13-swaps-onchain.md](13-swaps-onchain.md#cosigned-claims) |

## Problem codes

**Reference:** `crates/licash-api/src/lib.rs` (`Code`, `Code::status`), `apps/hub/src/lib.rs` (`Failure`), `apps/swaps/src/lib.rs`, `apps/bridge/src/lib.rs` (`Error::problem`)

The table lists every code a problem document carries. The status is that of `Code::status`: 400 `invalid`, 404 the four `unknown_*` codes and `not_issued`, 402 `unpaid`, 503 `unavailable`, 507 `full`, and 409 for every other code, `unknown` included.

| Code | HTTP status | Answered by | Chapter |
| --- | --- | --- | --- |
| `invalid` | 400 | Hub, swap provider, bridge | [04-hub-api.md](04-hub-api.md#problems), [12-swaps.md](12-swaps.md#codes-a-provider-answers), [19-bridge.md](19-bridge.md#transport-and-problems) |
| `unknown_keyset` | 404 | Hub | [04-hub-api.md](04-hub-api.md#problems) |
| `unknown_offer` | 404 | Hub | [04-hub-api.md](04-hub-api.md#problems) |
| `not_issued` | 404 | Nobody: defined by the protocol, the reference hub never answers it | [04-hub-api.md](04-hub-api.md#problems) |
| `unknown_lock` | 404 | Hub, swap provider (a swap, payout, payment, receipt or deposit it has no record of) | [04-hub-api.md](04-hub-api.md#problems), [12-swaps.md](12-swaps.md#codes-a-provider-answers), [13-swaps-onchain.md](13-swaps-onchain.md#deposits) |
| `unknown_object` | 404 | Hub | [04-hub-api.md](04-hub-api.md#problems), [17-backups.md](17-backups.md#reading-an-object) |
| `unpaid` | 402 | Hub | [04-hub-api.md](04-hub-api.md#problems), [17-backups.md](17-backups.md#writing-an-object) |
| `timed` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems) |
| `spent` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [05-payments.md](05-payments.md#checks-of-an-offer) |
| `reissued` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems) |
| `fee` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [Fees](04-hub-api.md#fees) |
| `not_a_lock` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [06-locks.md](06-locks.md#making-a-lock-post-v1lock) |
| `checkpoint` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [06-locks.md](06-locks.md#making-a-lock-post-v1lock) |
| `timing` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [06-locks.md](06-locks.md#acceptable-expiry-depth-and-start) |
| `preimage` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [06-locks.md](06-locks.md#post-v1settle) |
| `settled` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [06-locks.md](06-locks.md#settling-refunding-and-deciding) |
| `admitted` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [06-locks.md](06-locks.md#voiding-a-lock-request-post-v1lockvoid) |
| `lock_expired` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [06-locks.md](06-locks.md#post-v1settle) |
| `unexpired` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [06-locks.md](06-locks.md#post-v1refund) |
| `activated` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [06-locks.md](06-locks.md#post-v1refund) |
| `declined` | 409 | Swap provider, bridge; a hub never answers it | [04-hub-api.md](04-hub-api.md#problems), [12-swaps.md](12-swaps.md#codes-a-provider-answers), [19-bridge.md](19-bridge.md#transport-and-problems) |
| `taken` | 409 | Hub | [04-hub-api.md](04-hub-api.md#problems), [17-backups.md](17-backups.md#writing-an-object) |
| `full` | 507 | Hub | [04-hub-api.md](04-hub-api.md#problems), [17-backups.md](17-backups.md#writing-an-object) |
| `unavailable` | 503 | Hub, swap provider, bridge | [04-hub-api.md](04-hub-api.md#problems), [12-swaps.md](12-swaps.md#codes-a-provider-answers), [19-bridge.md](19-bridge.md#transport-and-problems) |
| `unknown` | 409 | No service: what a client reads a code it does not know as | [04-hub-api.md](04-hub-api.md#unknown-codes) |

## Versions

**Reference:** `crates/licash-api/src/lib.rs` (`PROTOCOL`, `INFO`), `crates/licash/src/base.rs` (`BASE_TAG`, `GRAPH_VERSION`), `crates/licash/src/recovery.rs` (`Format`), `crates/licash-contract/src/wire.rs` (`MAGIC`, `VERSION`, `VERSION_WOTS`, `VERSION_BLS12_381`, `version_of`), `apps/mobile/core/src/snapshot.rs` (`VERSION`, `KIND`, `FORMAT`), `crates/licash/src/note.rs`, `crates/licash/src/value.rs`, `crates/licash/src/spend.rs`, `crates/licash/src/authorization.rs`, `crates/licash/src/source.rs`, `crates/licash/src/chain.rs`, `crates/licash/src/release.rs`, `crates/licash-wallet/src/checkpoint.rs` (`FORMAT`, `MAGIC`), `crates/licash-wallet/src/imports.rs` (`FORMAT`, `FORMAT_LOCKS`), `crates/licash-wallet/src/bearer.rs` (`VERSION`), `crates/licash-wallet/src/bearer_drop.rs` (`VERSION`), `crates/licash-wallet/src/payment_note.rs` (`FORMAT`), `crates/licash-api/src/bridge.rs` (`Signed::digest`)

Three numbers of a contract are kept apart and never compared: the graph id, the recipe's `GRAPH_VERSION` and the opening's wire version. The graph id is the Base's `id`, any `u32`: it selects the rules of the contract (its transactions, its payouts, what the statement and the claim read), the reference builds 16 and above, and it is fixed for the life of the contract. The recipe's `GRAPH_VERSION` is the Base's `graph_version`, the version of Lichen's graph shape: exactly 3, the only value a reader accepts. The opening's wire version is the `u16` after the magic of every envelope of an opening: 3 below graph id 18, 4 from it and 6 on BLS12-381 (graph id 26), a function of the graph id, so that a message of the other version for that graph is refused ([07-contract.md](07-contract.md#three-numbers)). The Base's form byte, the last byte of its tag, is a fourth number and is 8.

| What is numbered | Value or values | Where it travels | Chapter |
| --- | --- | --- | --- |
| The API protocol version (`PROTOCOL`) | 2 | `protocol` of the hub's info document | [04-hub-api.md](04-hub-api.md#protocol-version) |
| The path prefix | `/v1` | The start of every route of a hub, a swap provider and a bridge | [04-hub-api.md](04-hub-api.md#routes) |
| The opening's wire version | 3, 4 from graph id 18, or 6 on graph id 26 (5 is none) | Two bytes after `LCOP` in every envelope of an opening | [08-opening.md](08-opening.md#the-envelope), [07-contract.md](07-contract.md#three-numbers) |
| The Base prefix | `LICASH-BASE\x08`, form byte 8 | The first 12 bytes of a Base | [07-contract.md](07-contract.md#bytes) |
| The recipe's graph version (`GRAPH_VERSION`) | 3 | `graph_version` of a Base | [07-contract.md](07-contract.md#recipe-chain-terms-limits-and-fees) |
| The graph id | Any `u32`; 16 and above are built; gates at 8 to 21 | `id` of a Base and of a quote | [07-contract.md](07-contract.md#graph-versions) |
| A note | `LICASH-NT\x07` | The first 10 bytes of a note | [02-notes.md](02-notes.md#the-note) |
| A note keyset | `LICASH-KS\x07` | The first 10 bytes of a note keyset | [02-notes.md](02-notes.md#the-note-keyset) |
| A value keyset id | Version byte `0x01`, range width `0x30` | The first two parts hashed into the id | [02-notes.md](02-notes.md#the-value-keyset) |
| A range proof | Version byte `0x01` | The first byte of a range proof | [03-note-proofs.md](03-note-proofs.md#the-range-proof) |
| A proposal | `LICASH-SP\x03` | The first 10 bytes of a proposal | [05-payments.md](05-payments.md#bytes) |
| A signed proposal | `LICASH-SS\x03` | The first 10 bytes of a signed proposal | [05-payments.md](05-payments.md#signed-proposal) |
| A grant | `LICASH-GR\x04` | The first 10 bytes of a grant | [05-payments.md](05-payments.md#the-grant) |
| A lock's source | `LICASH-SRC\x03` hash lock, `LICASH-SRC\x04` transaction lock, `LICASH-SRC\x05` point lock | The first 11 bytes of a lock's certificate | [06-locks.md](06-locks.md#bytes) |
| An activation | `LICASH-ACT\x01` | The magic of the activation output's script | [06-locks.md](06-locks.md#the-activation-output) |
| A release of a lock | `LICASH-RELEASE\x01` | The first 15 bytes of a release | [06-locks.md](06-locks.md#the-release) |
| A checkpoint | `LICASH-CP\x02` | The first 10 bytes of a checkpoint | [11-statement.md](11-statement.md#bytes) |
| A claim's publication and filing | Publication `LICASH-P\x02` (graph ids below 9), `\x03` (9 to 19), `\x04` (20 and above); filing `LICASH-F` with `\x01`, `\x02`, `\x03` (below 9), `\x11`, `\x12`, `\x13` (9 to 19), `\x21`, `\x22`, `\x23` (20 and above) | The first 9 bytes of what the holder publishes | [09-claim.md](09-claim.md#the-published-bytes) |
| A claim's digest | Body `v3`, or `v4` with a transaction root; items `v3`; source references `v2`; sources `v2`; activations `v2`; transaction records `v1`; hold set `v2`; the claim `v4` | The tags the digest $`E`$ is built with | [09-claim.md](09-claim.md#the-claim-digest) |
| The bridge's signed request | Tag `licash/bridge/request/v2` | The digest every management request is signed over | [19-bridge.md](19-bridge.md#the-digest) |
| A backup object | Magic `LCK1` | The first 4 bytes of an object's plaintext | [17-backups.md](17-backups.md#the-sealed-object) |
| A backup checkpoint | `format` 2 (the reference reader also reads 1) | The first item of the CBOR array | [17-backups.md](17-backups.md#what-is-backed-up) |
| A folder backup file | Magic `LCAB`, `version` 1, `kind` 1 for a snapshot and 2 for a blob | The first 6 bytes of a sealed file | [17-backups.md](17-backups.md#the-sealed-file) |
| A folder backup manifest | `kind` `licash-auto-backup`, `format` 1 | `kind` and `format` of `manifest.json` | [17-backups.md](17-backups.md#the-manifest) |
| A contract's backup records | Body kinds `0x01` (contract) and `0x02` (recovery, `format` 2), status version `0x01`, holder state `LCOC` with `format` 10 (11 with her own key; 13 and 14 on BLS12-381, 12 none) and derivation 2 | The first byte of a body and of a status; the header of the holder state | [17-backups.md](17-backups.md#the-contract-records) |
| A sealed export of the bridge | `0x03` notes alone, `0x04` with the refunds of locks | The first byte of the `export` message | [19-bridge.md](19-bridge.md#the-sealed-export) |
| A bearer note | Version `0x02` | The first byte of its bytes | [16-codes.md](16-codes.md#the-bytes-of-a-bearer-note) |
| A bearer drop | Version `0x01` | The first byte of its bytes | [16-codes.md](16-codes.md#the-bytes-of-a-drop) |
| A receipt offer or proof | `0x10` plus flags `0x01` (order) and `0x02` (id) | The first byte of its compact code's bytes | [16-codes.md](16-codes.md#the-compact-code) |
| A payment code | Version character `q` (the value 0) | The first data character after `licash1` or `tlicash1` | [16-codes.md](16-codes.md#the-text-of-a-code) |
| A payment note | `format` `0x01` | The first byte of the 512-byte plaintext | [15-delivery.md](15-delivery.md#the-plaintext) |
| The mailbox's encryption | NIP-44 version 2 | The seal's and the wrap's `content` | [15-delivery.md](15-delivery.md#the-mailbox-on-nostr) |

## Graph ids

**Reference:** `crates/licash/src/recovery.rs` (`COMPACT_FROM`, `LEAN_FROM`, `CHAINED_FROM`, `OWN_CLAIMS_FROM`, `BOUND_BASE_FROM`, `SIGNED_FROM`, `LEAF_FROM`, `PI1_ALONE_FROM`, `DISCLOSE_BY_FROM`, `SLIM_FROM`, `WIDE_FROM`, `TX_LOCK_FROM`, `POINT_LOCKS_FROM`, `supported`), `crates/licash-contract/src/graph.rs` (`RETURNING`), `crates/licash-contract/src/opening.rs` (`Trust::program_for`), `apps/contracts/src/lib.rs` (`SIGNET`, `SIGNET_GRAPH_20`, `SIGNET_GRAPH_19`)

Each gate is compared with $`\ge`$: a rule applies to its id and every higher one. The reference knows the curve of the ids up to 24, and 26, and refuses to garble for, open or build the graph of any other ([07-contract.md](07-contract.md#the-lowest-graph-and-unknown-ids)).

| Graph id | Constant | What changes from it | Chapter |
| --- | --- | --- | --- |
| 8 | `RETURNING` | `request_timeout` pays Returned: the hub only kept silent and keeps its reserve less the links' | [07-contract.md](07-contract.md#the-gates) |
| 9 | `COMPACT_FROM` | The claim is filed in the compact format | [07-contract.md](07-contract.md#the-gates), [09-claim.md](09-claim.md#the-published-bytes) |
| 10 | `LEAN_FROM` | The statement verifies only the items the hub cites as invalid; the disclosure has only its used slots | [07-contract.md](07-contract.md#the-gates), [10-recovery.md](10-recovery.md#the-bytes) |
| 11 | `CHAINED_FROM` | The statement reads Bitcoin's headers from a receipt of the hub's header chain | [07-contract.md](07-contract.md#the-gates), [11-statement.md](11-statement.md#the-chain-program) |
| 12 | `OWN_CLAIMS_FROM` | Another claim of the same contract is no evidence against a claim that holds the same notes | [07-contract.md](07-contract.md#the-gates) |
| 13 | `BOUND_BASE_FROM` | A naming change: no rule is selected | [07-contract.md](07-contract.md#the-gates) |
| 14 | `SIGNED_FROM` | A naming change: no rule is selected | [07-contract.md](07-contract.md#the-gates) |
| 15 | `LEAF_FROM` | The claim and the disclosure travel in a leaf script's envelope in a witness, not in `OP_RETURN` outputs | [07-contract.md](07-contract.md#the-gates), [09-claim.md](09-claim.md#the-leaf-carrier-graph-id-15-and-above) |
| 16 | `PI1_ALONE_FROM` | `assert` carries $`\pi_1`$ alone; a claim whose $`E`$ the holder signed twice is owed nothing. The lowest id the reference builds and opens (`supported`) | [07-contract.md](07-contract.md#the-gates) |
| 17 | `DISCLOSE_BY_FROM` | The statement counts the hub's disclosure only in a block at most $`k`$ above its response | [07-contract.md](07-contract.md#the-gates), [10-recovery.md](10-recovery.md#disclosure) |
| 18 | `SLIM_FROM` | The hub's key for $`\pi_1`$ is Winternitz; no `equiv_b` leaf; the holder has no reserve, no purse and no default close; the opening's messages are version 4 | [07-contract.md](07-contract.md#the-gates), [08-opening.md](08-opening.md#the-envelope) |
| 20 | `WIDE_FROM`, `TX_LOCK_FROM` | Spends of up to 64 outputs a branch (16 below) and transaction locks; the filing is the transaction-lock format | [07-contract.md](07-contract.md#the-gates), [09-claim.md](09-claim.md#the-published-bytes) |
| 21 | `POINT_LOCKS_FROM` | The statement reads point locks | [07-contract.md](07-contract.md#the-gates), [06-locks.md](06-locks.md) |
| 26 | `BLS12_381_GRAPH` (`crates/licash-contract/src/lib.rs`) | The contract is on BLS12-381 (experimental and not for production), with the rules and program of 24 | [07-contract.md](07-contract.md#the-gates) |
| 16 to 19 | `Trust::program_for` | The statement program `00bfbfeff03201b7ef6a3af651b73b58de7f138b6e9c3bbf4234e4bf1968bb5a` | [07-contract.md](07-contract.md#the-program-of-each-id), [11-statement.md](11-statement.md#programs) |
| 20 | `Trust::program_for` | The statement program `008569027fa35b1ef3e1153371b470b35df11ab9d0ec2073b48086c1e6234854` | [07-contract.md](07-contract.md#the-program-of-each-id), [11-statement.md](11-statement.md#programs) |
| 21 and above | `Trust::program_for` | The statement program `00a4c02f89eb761676603b3767ac50b7c65cd503b7c9c2077ad2a23f44828324` | [07-contract.md](07-contract.md#the-program-of-each-id), [11-statement.md](11-statement.md#programs) |

## Networks

**Reference:** `crates/licash/src/spend.rs` (`ChainProfile::tag`, `ChainProfile::name`)

The tag `0x02` is unassigned, and a reader refuses a tag or a name that is not in the table.

| Tag | Name |
| --- | --- |
| `0x00` | `bitcoin`: [01-primitives.md](01-primitives.md#networks) |
| `0x01` | `regtest`: [01-primitives.md](01-primitives.md#networks) |
| `0x03` | `signet`: [01-primitives.md](01-primitives.md#networks) |
| `0x04` | `mutinynet`: [01-primitives.md](01-primitives.md#networks) |

## Protocol constants

**Reference:** `crates/licash/src/value.rs`, `crates/licash/src/note.rs`, `crates/licash/src/spend.rs`, `crates/licash/src/authorization.rs`, `crates/licash/src/release.rs`, `crates/licash/src/chain.rs`, `crates/licash/src/base.rs` (`MAX_BASE_BYTES`), `crates/licash/src/recovery.rs` (`MAX_PUBLICATION_BYTES`, `MAX_CERTIFICATE_BYTES`, `MAX_EVIDENCE`), `crates/licash/src/claim.rs` (`MAX_ITEMS`), `crates/licash/src/inquiry.rs`, `crates/licash-contract/src/graph.rs`, `crates/licash-contract/src/dispute.rs`, `crates/licash-contract/src/lib.rs` (`MAX_INSTANCES`), `crates/licash-statement/src/lib.rs` (`SLOT_VOUT`, `CARRIER_BUDGET`, `CARRIER_PUSH`, `JOURNAL_LEN`), `crates/licash-api/src/lib.rs`, `crates/licash-api/src/inbox.rs`, `crates/licash-api/src/swaps.rs`, `crates/licash-api/src/bridge.rs`, `crates/licash-api/src/backups.rs`, `crates/licash-wallet/src/code.rs`, `crates/licash-wallet/src/bearer.rs`, `crates/licash-wallet/src/payment_note.rs`, `crates/licash-wallet/src/checkpoint.rs`, `apps/mobile/core/src/snapshot.rs` (`MOST`, `SEALED_MOST`, `MAX_FILES`), `apps/nostr/src/announce.rs`, `apps/nostr/src/mailbox/envelope.rs`, `apps/bridge/src/lnurl.rs`, `apps/bridge/src/nwc.rs`, `crates/licash-onchain/src/silent.rs` (`K_MAX`)

Values a chapter states as a reference default are left out. Sizes are in bytes unless the unit column says otherwise.

| Name | Value | Unit | What it bounds | Chapter |
| --- | --- | --- | --- | --- |
| Value keyset | 132 | bytes | $`X_0 \mathbin{\Vert} X_r \mathbin{\Vert} X_v \mathbin{\Vert} X_m`$ | [02-notes.md](02-notes.md#the-value-keyset) |
| Note keyset | 206 | bytes | `LICASH-KS\x07`, the id, the issuer key and the value keyset | [02-notes.md](02-notes.md#the-note-keyset) |
| Address | 99 | bytes | $`B_s \mathbin{\Vert} B_v \mathbin{\Vert} B_h`$ | [02-notes.md](02-notes.md#owner-keys-and-the-address) |
| Note | 313 with a plain issuance, 377 with an opened seal | bytes | A whole note, a 114-byte head and a compact note | [02-notes.md](02-notes.md#the-note) |
| Compact note | 199 with a plain issuance, 263 with an opened seal | bytes | $`\mathit{ctx} \mathbin{\Vert} \mathit{index} \mathbin{\Vert} \mathit{issued}`$ | [02-notes.md](02-notes.md#the-compact-note) |
| Derivation index of a refund output | $`2^{31}`$ | index | The high bit of an output's index marks the Refund branch | [02-notes.md](02-notes.md#paying-an-address) |
| Issuance proof | 96 | bytes | $`\pi_{\mathrm{is}}`$ | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Seal proof | 128 | bytes | $`\pi_{\mathrm{seal}}`$ | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Public amount proof | 96 | bytes | The proof of a public amount | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Show proof | 160 | bytes | $`\pi_{\mathrm{show}}`$ | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Balance proof | 96 | bytes | The proof that inputs equal outputs plus the fee | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Range proof | 6289 | bytes | $`1 + 96 + 48 \times 129`$ | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Plain issuance | 163 | bytes | `Issued` of kind `0x00` | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Opened seal | 227 | bytes | `Issued` of kind `0x01` | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Sealed answer | 194 | bytes | A packet of a grant | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Shown credential | 292 | bytes | $`U^* \mathbin{\Vert} C_V \mathbin{\Vert} C_v \mathbin{\Vert} D \mathbin{\Vert} \pi_{\mathrm{show}}`$ | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Range bits | 48 | bits | An amount is below $`2^{48}`$ msat | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Output position | below $`2^{31}`$ | position | The position of an output in a branch | [03-note-proofs.md](03-note-proofs.md#sizes-and-limits) |
| Inputs of a proposal | 1 to 64 | count | The notes a spend retires | [05-payments.md](05-payments.md#fee-and-limits) |
| Outputs of a branch | 1 to 64 | count | The notes a branch issues | [05-payments.md](05-payments.md#fee-and-limits) |
| Outputs a hub accepts | 16, or the `max_outputs` of its info up to 64 | count | A branch a hub takes; contracts before graph id 20 read 16 | [04-hub-api.md](04-hub-api.md#limits-the-info-states) |
| Public fee of a branch | below $`2^{48}`$ | msat | A branch's fee | [05-payments.md](05-payments.md#bytes) |
| Proposal | 92 + 64 per input + 41 per output | bytes | A plain spend | [05-payments.md](05-payments.md#bytes) |
| Grant | 111 + 194 per output | bytes | The hub's offer to issue | [05-payments.md](05-payments.md#the-grant) |
| Inquiry | 256 | notes | Notes named in one inquiry, of one keyset | [05-payments.md](05-payments.md#inquiries) |
| Inquiry time window | 600 | seconds | The difference allowed between `at` and the hub's clock, either way | [05-payments.md](05-payments.md#inquiries) |
| Year for interest | 52,560 | blocks | `year_blocks` of the contract terms, when absent | [04-hub-api.md](04-hub-api.md#the-info-document) |
| Relays read from a hub | 8 | count | The first entries of `relays` in an info | [04-hub-api.md](04-hub-api.md#limits-the-info-states) |
| Peer message kept | 512 | characters | A peer's message after cleaning | [04-hub-api.md](04-hub-api.md#showing-a-peers-message) |
| Keysets pinned by a provider | 64 | count | `keysets` of `pinned` | [12-swaps.md](12-swaps.md#hubs) |
| Lock terms | 73 hash, 77 transaction, 74 point | bytes | The terms of a lock | [06-locks.md](06-locks.md#terms) |
| Refund outputs of a lock | 1 to 64 | count | The Refund branch's outputs | [06-locks.md](06-locks.md#the-lock-proposal) |
| Lock certificate | $`216 + 64n`$ hash, $`220 + 64n`$ transaction, $`217 + 64n`$ point | bytes | A certificate over $`n`$ inputs | [06-locks.md](06-locks.md#bytes) |
| Activation script | 45 | bytes | `OP_RETURN`, a push of 43 bytes: `LICASH-ACT\x01` and the secret | [06-locks.md](06-locks.md#the-activation-output) |
| Release | 83 + 228 per entry | bytes | A release of a lock's Pay outputs | [06-locks.md](06-locks.md#the-release) |
| Releases in one refund | 64 | count | `releases` of `POST /v1/refund/released` | [06-locks.md](06-locks.md#post-v1refundreleased) |
| Base | 810 fixed, 128,000 at most | bytes | A Base, its keyset blob at most 4,096, a checkpoint blob at most 256, a payout script or close script at most 10,000 | [07-contract.md](07-contract.md#bytes) |
| Base dust | 330 | sat | `dust` of the Base, exactly | [07-contract.md](07-contract.md#what-a-reader-must-refuse) |
| Contract cap | 131,071 to 2,147,483,647, the rest above the largest $`2^b - 1`$ being 0 or at least 512 | sat | The cap of a contract (`is_cap`) | [08-opening.md](08-opening.md#the-request) |
| `max_transaction_bytes` | 60 to 4,000,000 | bytes | The most the statement reads of a transaction | [07-contract.md](07-contract.md#recipe-chain-terms-limits-and-fees) |
| `max_authorizations` | at least 128 | count | The authorizations the statement reads of a spend or a claim | [07-contract.md](07-contract.md#recipe-chain-terms-limits-and-fees) |
| Garbled instances | 128 at most | count | `instances` of a Base | [08-opening.md](08-opening.md#limits) |
| Funded outputs | 64 in an Open, 16 in a FundedAsk | count | The funded outputs of an opening | [08-opening.md](08-opening.md#limits) |
| Contract output | vout 0 | vout | `F`'s output that holds the contract (`FUNDING_VOUT`) | [07-contract.md](07-contract.md#the-table) |
| Anchor output | vout 1, 330 sat | vout | The anchor of a link (`ANCHOR_VOUT`) | [07-contract.md](07-contract.md#the-table) |
| Slot output | vout 2, 330 sat | vout | The slot of a request or response (`SLOT_VOUT`), where the filing is published | [07-contract.md](07-contract.md#the-table), [09-claim.md](09-claim.md#the-carrier-on-bitcoin) |
| Purse output | vout 3 | vout | The holder's purse of a request (`PURSE_VOUT`), before graph id 18 | [07-contract.md](07-contract.md#the-table) |
| Carrier push | 520 | bytes | A chunk of a filing in a script | [09-claim.md](09-claim.md#pushes) |
| Carrier budget | 100,000 | bytes | A writer refuses a filing of this size or more, and a script above it | [09-claim.md](09-claim.md#pushes) |
| Items of a claim | 1 to 64 | count | The items; also the sources, activation records, transaction records, transaction witnesses and funded outputs of a filing | [09-claim.md](09-claim.md#limits) |
| Filing | 64,000 | bytes | A publication, and any $`\mathrm{blob}`$ read from one | [09-claim.md](09-claim.md#limits) |
| Certificate | 8,192 | bytes | A certificate of a source | [09-claim.md](09-claim.md#limits) |
| Activation record | 104 | bytes | One record of a claim | [09-claim.md](09-claim.md#activation-records) |
| Transaction record | 101 | bytes | One record of a claim | [09-claim.md](09-claim.md#transaction-records) |
| Hold context | 104 | bytes | What a hold signature binds | [09-claim.md](09-claim.md#the-context) |
| Transaction reference | 68 | bytes | `height`, `block_hash`, `txid` | [11-statement.md](11-statement.md#transaction-inclusion-and-conflict) |
| Evidence list | 128 entries, 64,000 bytes a blob | count | `MAX_EVIDENCE`, twice the items of a claim | [10-recovery.md](10-recovery.md#the-list) |
| Disclosure | $`32 \times \mathit{used}`$, $`\mathit{used}`$ from 0 to 128 | bytes | The secrets of the sources, one slot each | [10-recovery.md](10-recovery.md#the-bytes) |
| Checkpoint | 104 to 148 | bytes | $`10 + 1 + 4 + 80 + 4 + 4 \times \mathit{count} + 1`$, plus 4 with a `period`; `count` 1 to 11 | [11-statement.md](11-statement.md#bytes) |
| Chain journal | 152 | bytes | The public values of the chain program | [11-statement.md](11-statement.md#the-chain-program) |
| Statement public values | 68 | bytes | What the statement commits, a function of the Base | [11-statement.md](11-statement.md#public-values) |
| Swap locks | 8 | count | The locks that pay one swap: the request's own and at most 7 `parts` | [12-swaps.md](12-swaps.md#swaps-paid-by-several-locks) |
| Names a provider registers | 100,000 | count | `MAX_NAMES` | [12-swaps.md](12-swaps.md#registering-a-name) |
| Forgetting a swap record | 2,592,000 | seconds | A canceled receipt or deposit with no lock is forgotten after 30 days | [12-swaps.md](12-swaps.md#how-the-wallet-claims), [13-swaps-onchain.md](13-swaps-onchain.md#timing) |
| Payout `timeout` | below 500,000,000 | height | A time would be refundable at once | [13-swaps-onchain.md](13-swaps-onchain.md#timing) |
| Announcement lifetime | 7,200 | seconds | `expiration` is $`\mathit{created\_at} + 7200`$ | [14-discovery.md](14-discovery.md#tags) |
| Announcement content | 8,192 | bytes | The JSON content of an event | [14-discovery.md](14-discovery.md#content) |
| Announced URLs | 1 to 4, each at most 256 | count, bytes | `urls` | [14-discovery.md](14-discovery.md#content) |
| Announced name | 64 | characters | A reader cuts `name` there | [14-discovery.md](14-discovery.md#content) |
| Announcement ahead of the clock | 900 | seconds | The most `created_at` may exceed the reader's time | [14-discovery.md](14-discovery.md#checks) |
| Inbox feed page | 1,000 | entries | `entries` of one answer | [15-delivery.md](15-delivery.md#the-feed) |
| Inbox request | 100 | objects | `payments` of a take, `acks` of an acknowledgement, `keys` of a question | [15-delivery.md](15-delivery.md#taking-a-payment), [Acknowledging](15-delivery.md#acknowledging) |
| Inbox tag | 4 | bytes | The `tag` of a kept payment | [15-delivery.md](15-delivery.md#the-receipt-secret) |
| Sealed payment note | 528 | bytes | The sealed note of a payment: 512 and a 16-byte tag | [15-delivery.md](15-delivery.md#the-plaintext) |
| Payment note text | 200 | bytes | The text of a payment note, in a 512-byte plaintext | [15-delivery.md](15-delivery.md#the-plaintext) |
| Payer's code in a note | 276 | bytes | `code` of a payment note | [15-delivery.md](15-delivery.md#the-plaintext) |
| Time a hub keeps a payment | 126,230,400 | seconds | `kept_for_secs` when absent | [15-delivery.md](15-delivery.md#terms) |
| Mailbox wrap content | 524,288 | bytes | A payee opens no wrap above it | [15-delivery.md](15-delivery.md#what-a-payee-checks-on-a-wrap) |
| Mailbox wrap expiry | 1,209,600 | seconds | 14 days after the wrap's `created_at` | [15-delivery.md](15-delivery.md#acknowledgements-and-limits) |
| Mailbox random time | 0 to 172,799 | seconds | How early a seal and a wrap are dated | [15-delivery.md](15-delivery.md#acknowledgements-and-limits) |
| Mailbox proof of work | 12 | bits | Leading zero bits of a wrap's id, written in `nonce` | [15-delivery.md](15-delivery.md#acknowledgements-and-limits) |
| Mailbox page | 500 | wraps | `limit` of a mail filter | [15-delivery.md](15-delivery.md#relay-filters) |
| NIP-44 plaintext | 65,535 | bytes | The most a sender should wrap, so that an implementation older than NIP-44's 6-byte length prefix reads it | [15-delivery.md](15-delivery.md#the-seal-and-the-gift-wrap) |
| Drops read at once | 16 | wraps | `limit` of a drop filter | [15-delivery.md](15-delivery.md#drops) |
| Drop kept | 12 | days | Relays keep a drop at least this long | [15-delivery.md](15-delivery.md#drops) |
| Payment code text | 1,023 | characters | The bech32m limit | [16-codes.md](16-codes.md#the-text-of-a-code) |
| Payment code hubs | 8 | count | Kind 2 records | [16-codes.md](16-codes.md#the-payload) |
| Payment code with locations | 260 | bytes | A writer adds a location only while the payload stays within it | [16-codes.md](16-codes.md#the-payload) |
| Payment code reference | 1 to 64 | bytes | A reference | [16-codes.md](16-codes.md#references-and-memos) |
| Payment code memo | 1 to 100 | characters | A memo | [16-codes.md](16-codes.md#references-and-memos) |
| Bearer note | 5,000 bytes, 8,192 characters | bytes, characters | Its binary form, and its text after `licash:` | [16-codes.md](16-codes.md#the-bytes-of-a-bearer-note), [The text of a bearer note](16-codes.md#the-text-of-a-bearer-note) |
| Receipt code | 1,108 bytes, 1,805 characters | bytes, characters | The bytes of a compact offer or proof, and its text with `licash:` | [16-codes.md](16-codes.md#the-compact-code) |
| Receipt code URL, description | 512, 160 | bytes | The hub's URL, and the description | [16-codes.md](16-codes.md#the-compact-code) |
| Bearer note QR | 600 | characters | The longest uppercase text shown as one QR code | [16-codes.md](16-codes.md#the-qr-form-of-a-bearer-note) |
| Bearer frames | 4,096 characters a part, 4,096 parts, 64 KiB a message | characters, count, bytes | What a reader of frames reads | [16-codes.md](16-codes.md#the-qr-form-of-a-bearer-note) |
| Backup object | 32,768 | bytes | Every object a hub keeps | [17-backups.md](17-backups.md#the-sealed-object) |
| Backup object parts | nonce 24, tag 16, plaintext 32,728, header 18, chunk 32,710 | bytes | The layout of an object | [17-backups.md](17-backups.md#the-sealed-object) |
| Backup parts | 16 for a checkpoint, 1 to 64 for a record | count | `parts` of a write | [17-backups.md](17-backups.md#the-sealed-object), [What is backed up](17-backups.md#what-is-backed-up) |
| Backup record status | 4,096 | bytes | `status` of a record | [17-backups.md](17-backups.md#what-is-backed-up) |
| Folder backup file | 26 header, 24 nonce, 16 tag, plaintext at most 67,108,864 | bytes | A sealed file; a file of more than 67,108,930 is none | [17-backups.md](17-backups.md#the-sealed-file) |
| Folder backup manifest | 4 MiB, at most 100,000 files | bytes, count | `manifest.json` and the files of an archive | [17-backups.md](17-backups.md#the-snapshot-archive) |
| Tweaks request | 144 | blocks | `count` of the tweaks route | [18-chain-data.md](18-chain-data.md#the-route) |
| Immutable depth | 144 | blocks | A tweaks answer is marked immutable only this far below the newest indexed block | [18-chain-data.md](18-chain-data.md#caching) |
| Silent payment outputs | 2323 | count | `K_MAX`, the most outputs to one receiver in one transaction | [18-chain-data.md](18-chain-data.md#finding-the-outputs-on-chain) |
| Bridge request window | 300 | seconds | `at` against the bridge's clock, either way | [19-bridge.md](19-bridge.md#checks-in-order) |
| Bridge NWC request window | 300 | seconds | `created_at` against the bridge's clock, either way | [19-bridge.md](19-bridge.md#requests) |
| Bridge invoice description | 1,024 | bytes | A `make_invoice` description | [19-bridge.md](19-bridge.md#replays-and-limits) |
| Bridge username | 1 to 64 | bytes | `a-z`, `0-9`, `-`, `_`, `.` | [19-bridge.md](19-bridge.md#the-address) |
| Lightning Address comment | 255 | characters | A comment is cut there | [19-bridge.md](19-bridge.md#the-callback) |
| Zap request age | 600 behind, 60 ahead | seconds | `created_at` of a zap request | [19-bridge.md](19-bridge.md#zap-requests) |
| Budget periods | 1, 7, 30 and 365 | days | `daily`, `weekly`, `monthly` and `yearly` | [19-bridge.md](19-bridge.md#budgets-and-permissions) |

## External specifications

**Reference:** `crates/licash/src/crypto.rs`, `apps/nostr/src/announce.rs`, `apps/nostr/src/mailbox/envelope.rs`, `apps/bridge/src/nwc.rs`, `apps/bridge/src/lnurl.rs`, `crates/licash-wallet/src/code.rs`, `crates/licash-wallet/src/bearer.rs`, `crates/licash-wallet/src/locks/receipts/code.rs`, `crates/licash-wallet/src/checkpoint.rs`, `crates/licash-onchain/src/silent.rs`, `crates/licash-onchain/src/cosign.rs`

A URL appears only where a chapter gives one for that document.

| Specification | Used for | Chapters |
| --- | --- | --- |
| [BIP32](https://github.com/bitcoin/bips/blob/master/bip-0032.mediawiki) | The seed's master key, from which the silent payment keys derive | [16-codes.md](16-codes.md#what-the-seed-derives), [18-chain-data.md](18-chain-data.md#from-a-tweak-to-candidate-output-scripts) |
| [BIP39](https://github.com/bitcoin/bips/blob/master/bip-0039.mediawiki) | The 24 words of the wallet seed | [16-codes.md](16-codes.md#the-words) |
| BIP68 | The relative timelocks of the contract's terminals | [10-recovery.md](10-recovery.md#overview), [07-contract.md](07-contract.md#the-table) |
| BIP125 | Replacing a transaction that races a deadline | [13-swaps-onchain.md](13-swaps-onchain.md#fee-rates-against-a-deadline) |
| BIP157 | The phone's light client; the reference's hub, desktop and web readers do not check filters against it | [18-chain-data.md](18-chain-data.md#overview) |
| [BIP158](https://github.com/bitcoin/bips/blob/master/bip-0158.mediawiki) | The block filters a party matches scripts against | [13-swaps-onchain.md](13-swaps-onchain.md#reading-bitcoin), [18-chain-data.md](18-chain-data.md#block-filters-and-headers-from-block-dn) |
| [BIP173](https://github.com/bitcoin/bips/blob/master/bip-0173.mediawiki) | The bech32 of an LNURL | [16-codes.md](16-codes.md#the-lnurl) |
| [BIP321](https://github.com/bitcoin/bips/blob/master/bip-0321.mediawiki) | The URI of a code to pay on Bitcoin | [16-codes.md](16-codes.md#codes-to-pay-on-bitcoin) |
| BIP327 | MuSig2: the contract output's key, the fold, and the key-path claims of coins | [07-contract.md](07-contract.md), [08-opening.md](08-opening.md#signing-and-funding), [13-swaps-onchain.md](13-swaps-onchain.md#cosigned-claims) |
| [BIP340](https://github.com/bitcoin/bips/blob/master/bip-0340.mediawiki) | Schnorr signatures and x-only keys, and the tagged hash $`\mathrm{TH340}`$ | [01-primitives.md](01-primitives.md#signatures), and every chapter that signs |
| BIP341 | Taproot: key-path sighash, script paths and the tweak of the contract output | [08-opening.md](08-opening.md#closing-together), [11-statement.md](11-statement.md#carried-bytes), [13-swaps-onchain.md](13-swaps-onchain.md#the-coins), [18-chain-data.md](18-chain-data.md) |
| [BIP350](https://github.com/bitcoin/bips/blob/master/bip-0350.mediawiki) | The bech32m of payment codes, bearer notes and Bitcoin addresses | [16-codes.md](16-codes.md#the-text-of-a-code), [13-swaps-onchain.md](13-swaps-onchain.md#tree-output-key-and-address) |
| [BIP352](https://github.com/bitcoin/bips/blob/master/bip-0352.mediawiki) | Silent payments: payouts, tweaks and their scan | [13-swaps-onchain.md](13-swaps-onchain.md#payouts-to-silent-payment-addresses), [16-codes.md](16-codes.md#codes-to-pay-on-bitcoin), [18-chain-data.md](18-chain-data.md#finding-silent-payments-with-tweaks) |
| NIP-01 | Events, ids, signatures, filters and the relay's `OK` | [14-discovery.md](14-discovery.md), [15-delivery.md](15-delivery.md#which-nips-apply), [19-bridge.md](19-bridge.md#nostr-wallet-connect) |
| [NIP-04](https://github.com/nostr-protocol/nips/blob/master/04.md) | The encryption of an NWC request that does not ask for NIP-44 | [19-bridge.md](19-bridge.md#requests) |
| NIP-13 | The proof of work of a gift wrap | [15-delivery.md](15-delivery.md#the-seal-and-the-gift-wrap) |
| NIP-17 | Named only to say the mailbox is not it: no kind 14 or 15, no kind 10050 | [15-delivery.md](15-delivery.md#which-nips-apply) |
| NIP-40 | The `expiration` tag of announcements, gift wraps and NWC requests | [14-discovery.md](14-discovery.md#tags), [15-delivery.md](15-delivery.md#which-nips-apply), [19-bridge.md](19-bridge.md#requests) |
| NIP-42 | A relay's authentication, used by the mailbox only | [14-discovery.md](14-discovery.md#relays), [15-delivery.md](15-delivery.md#sending) |
| [NIP-44](https://github.com/nostr-protocol/nips/blob/master/44.md) | Version 2: the encryption of a seal, a wrap and an NWC message | [15-delivery.md](15-delivery.md#the-seal-and-the-gift-wrap), [19-bridge.md](19-bridge.md#requests) |
| [NIP-47](https://github.com/nostr-protocol/nips/blob/master/47.md) | Nostr Wallet Connect | [19-bridge.md](19-bridge.md#nostr-wallet-connect) |
| [NIP-57](https://github.com/nostr-protocol/nips/blob/master/57.md) | Zaps | [19-bridge.md](19-bridge.md#zap-requests), [The zap receipt](19-bridge.md#the-zap-receipt) |
| NIP-59 | The rumor, the seal and the gift wrap | [15-delivery.md](15-delivery.md#which-nips-apply) |
| LUD-01 | The bech32 LNURL named in a zap request's `lnurl` tag | [19-bridge.md](19-bridge.md#zap-requests) |
| [LUD-06](https://github.com/lnurl/luds/blob/luds/06.md) | LNURL-pay: the pay request and its callback | [12-swaps.md](12-swaps.md#donations-and-lightning-addresses), [16-codes.md](16-codes.md#donation-codes), [19-bridge.md](19-bridge.md#lightning-addresses-and-zaps) |
| LUD-12 | The comment of a payment | [19-bridge.md](19-bridge.md#the-callback) |
| [LUD-16](https://github.com/lnurl/luds/blob/luds/16.md) | Lightning Addresses | [12-swaps.md](12-swaps.md#lightning-addresses), [16-codes.md](16-codes.md#the-lightning-address), [19-bridge.md](19-bridge.md#the-address) |
| [LUD-17](https://github.com/lnurl/luds/blob/luds/17.md) | The `lnurlp://` scheme a reader accepts | [16-codes.md](16-codes.md#reading-an-lnurl-or-a-lightning-address) |
| LUD-21 | Payment verification | [19-bridge.md](19-bridge.md#verification) |
| BOLT11 | The Lightning invoices a provider pays and makes | [12-swaps.md](12-swaps.md#paying-a-lightning-invoice), [19-bridge.md](19-bridge.md#pay_invoice) |
| [RFC 2119](https://www.rfc-editor.org/rfc/rfc2119) and [RFC 8174](https://www.rfc-editor.org/rfc/rfc8174) | The key words MUST, SHOULD and MAY | [README.md](README.md#conventions) |
| RFC 8439 | ChaCha20-Poly1305: the sealed payment note and the bridge's sealed export | [15-delivery.md](15-delivery.md#sealing), [19-bridge.md](19-bridge.md#the-sealed-export) |
| [RFC 8949](https://www.rfc-editor.org/rfc/rfc8949) | CBOR: a backup's checkpoint | [17-backups.md](17-backups.md#what-is-backed-up) |
| [RFC 9380](https://www.rfc-editor.org/rfc/rfc9380) | `hash_to_curve`: the second generator $`H`$ | [01-primitives.md](01-primitives.md#the-second-generator-h) |
| draft-irtf-cfrg-xchacha | XChaCha20-Poly1305: the sealed backup object | [17-backups.md](17-backups.md#the-sealed-object) |
| [Blockchain Commons UR](https://github.com/BlockchainCommons/Research/blob/master/papers/bcr-2020-005-ur.md) (BCR-2020-005) | The animated QR code of a bearer note | [16-codes.md](16-codes.md#the-qr-form-of-a-bearer-note) |
| [Blockchain Commons multipart UR](https://github.com/BlockchainCommons/Research/blob/master/papers/bcr-2024-001-multipart-ur.md) (BCR-2024-001) | The frames of that code | [16-codes.md](16-codes.md#the-qr-form-of-a-bearer-note) |
| Blockchain Commons bytewords (BCR-2020-012) | The text of each frame | [16-codes.md](16-codes.md#the-qr-form-of-a-bearer-note) |
| WHATWG URL Standard | Parsing the announced URLs, and `application/x-www-form-urlencoded` for URIs | [14-discovery.md](14-discovery.md#urls), [16-codes.md](16-codes.md#the-licash-uri) |
| [Lichen](https://github.com/lichenbtc-org/lichen) | The construction of the contract's transactions below Licash's own | [07-contract.md](07-contract.md#what-is-lichens) |
