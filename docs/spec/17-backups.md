# Hub backups

This chapter specifies the routes a hub serves to keep backups for wallets, and the format of the sealed objects the reference wallet stores there, so that another hub can serve them and another wallet can write backups the reference wallet restores and restore those it wrote. Read [01-primitives.md](01-primitives.md) for the notation and [04-hub-api.md](04-hub-api.md) for the transport, the problem document and the info document first. The spend that pays for a write is [05-payments.md](05-payments.md)'s. Test vectors for this chapter are in [vectors/17-backups.json](vectors/17-backups.json) and, for [The folder backup](#the-folder-backup), in [vectors/17-backups-folder.json](vectors/17-backups-folder.json) and, for [The contract records](#the-contract-records), in [vectors/17-backups-contracts.json](vectors/17-backups-contracts.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash-api/src/backups.rs` (module documentation), `apps/hub/src/backups.rs` (`Backups`), `crates/licash-wallet/src/checkpoint.rs` (module documentation)

A hub that keeps backups holds sealed objects for wallets. Every object is exactly 32768 bytes whatever it holds, is written once under an identifier of the wallet's making, is paid for by a spend, and is kept for a time. A hub reads no object: it cannot open one, and it cannot tell one wallet's objects from another's.

What the hub learns from a write: that a spend paid, the object's identifier, the object's bytes (which look random and have one size) and when the write came. The hub records which spends paid and which objects it keeps in separate tables and does not record which spend paid for which object, and a spend carries no account. A hub SHOULD NOT keep a record that links a spend to the object it paid for. No wallet can observe this.

**Reference default:** the reference hub keeps two tables that nothing joins. One holds, for each object kept, its id, its bytes and the time it is forgotten. The other holds, for each spend that paid, the 32-byte id of its proposal, for good: a repeated write is answered from the two (see [Writing an object](#writing-an-object)). It records no link between a spend and an object. The time it forgets an object (the time of the write plus `kept_for_secs`) and the time the ledger records for the spend's release ([05-payments.md](05-payments.md)) both carry the time of the write.

The chapter has two layers. The routes ([Writing an object](#writing-an-object), [Reading an object](#reading-an-object), [Keeping](#keeping)) are the protocol between a hub and any wallet. The object format ([The sealed object](#the-sealed-object) to [Restoring](#restoring)) is a convention of wallets: a hub does not depend on it, and an implementation needs it only to restore a backup another implementation wrote, or to write one the reference wallet restores. The reference wallet also backs up its funded contracts and their recoveries as records of this layer, and [The contract records](#the-contract-records) specifies their bytes. A third part, [The folder backup](#the-folder-backup), is not about a hub: it specifies the sealed files the reference phone wallet writes into a folder its user chose.

## Terms

**Reference:** `crates/licash-api/src/lib.rs` (`Info`, `backups` field), `crates/licash-api/src/backups.rs` (`Terms`, `DEFAULT_PRICE`, `DEFAULT_KEPT_FOR`), `crates/licash-wallet/src/checkpoint.rs` (`MOST_PRICE`, `BALANCE_PER_PRICE`, `Wallet::backup_hubs`)

A hub that keeps backups tells its terms in the `backups` field of its info document ([04-hub-api.md](04-hub-api.md)):

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `price_msat` | integer (`u64`) | yes | What a write pays the hub, in msat, beyond the fee the spend itself owes. |
| `kept_for_secs` | integer (`i64`) | yes | How long the hub keeps an object, in seconds, from its write or renewal. |

The `backups` field is left out of the info document of a hub that keeps no backups and of hubs older than the field. It is not part of the hub's identity ([04-hub-api.md](04-hub-api.md)): adding or changing it does not change the identity. A hub that tells no terms serves neither route of this chapter, and a wallet MUST NOT write to it or look for backups there.

**Reference default:** a hub asks 2 sat (`"price_msat": 2000`) and keeps an object for 90 days (`"kept_for_secs": 7776000`). A hub operator may choose others, and may keep none.

**Reference default:** the reference wallet writes backups to a hub only when the hub is trusted, is not frozen (the wallet has not exported its notes there to another wallet, which freezes the hub), tells terms, and its fees are within the ceilings the wallet agreed to. It passes over a hub that asks more than 5 sat an object, and a hub where its available balance is below 1000 times the price. Writes are on for a wallet whose file stores its seed, and off for one that does not until its owner turns them on. It writes the same checkpoint to each such hub, so each holds a whole copy, and the checkpoint lists every hub the wallet trusts and every hub of a note it lists, frozen or not ([What is backed up](#what-is-backed-up)).

## Writing an object

**Reference:** `crates/licash-api/src/backups.rs` (`Put`, `Payment`, `Kept`, `OBJECT`), `apps/hub/src/lib.rs` (`backup_write`, `priced`, `release_paid`, `payment_refused`), `apps/hub/src/backups.rs` (`Backups::put`), `crates/licash-wallet/src/reshape.rs` (`Wallet::pay_hub`), `crates/licash-hub/src/lib.rs` (`Hub::paid_beyond_fee`)

The route is `POST /v1/backups/{id}`, where `{id}` is the object's identifier, 32 bytes as 64 hexadecimal digits (written lowercase, read in either case). The body is JSON:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `payment` | object | yes | How the write is paid. Externally tagged: an object with exactly one key, `spend`, whose value is a release (below). |
| `object` | `hex` | yes | The object, exactly 32768 bytes (65536 hexadecimal digits). |

The release under `spend` has the three fields of a release in [05-payments.md](05-payments.md):

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `keyset` | `hex` | yes | The keyset the spend names. |
| `signed` | `hex` | yes | The signed proposal. |
| `witness` | `hex` | yes | The proposal's witness. |

The spend is one at this hub, offered and signed as [05-payments.md](05-payments.md) says: the hub releases only a spend it offered. The wallet forms it as a spend of its own notes there paid to itself: one output (the change), the fee being the hub's fee for a spend with one output plus the price, so that the proposal's public fee exceeds what the hub asks for the spend itself by exactly the price. The spend has no lock. The same spend MUST NOT be offered for two objects, nor as the payment of another service of the hub: the hub accepts each spend once, for one service. A hub MUST refuse a spend as payment for a service once it was taken as payment for another, at the release (step 9), whatever the checks before it passed. A spend released before the hub kept this is taken once by either service.

The hub counts what the spend pays beyond its fee as the proposal's public fee minus the hub's spending fee for the proposal's number of outputs (zero if the fee is below it), and zero for a proposal with a lock. The write is paid if that count is at least `price_msat`.

The hub makes these checks, in this order, and answers the first that fails:

| Step | Check | Refusal |
| --- | --- | --- |
| 1 | The body is JSON of the shape above (`payment` has the one key `spend`, the hex fields decode). | 400 `invalid` |
| 2 | `{id}` is hexadecimal of exactly 32 bytes. | 400 `invalid` |
| 3 | `object` is exactly 32768 bytes. | 400 `invalid` |
| 4 | The release decodes ([05-payments.md](05-payments.md)), and its keyset is one the hub knows (an unknown keyset is `invalid` here, not `unknown_keyset`). | 400 `invalid` |
| 5 | The spend pays at least `price_msat` beyond its fee. | 402 `unpaid` |
| 6 | Objects past their time are forgotten. The id holds a different object that is still kept. | 409 `taken` |
| 7 | The spend has paid for an object already, and the id holds no object (the spend paid for another id, or the object it paid for was forgotten). | 409 `taken` |
| 8 | The id is new and the hub already keeps the most objects it will. | 507 `full` |
| 9 | The hub releases the spend ([05-payments.md](05-payments.md)). It refuses the release, or the spend is not one it offered. The spend was taken as payment for another service of the hub already (a setup's check, [08-opening.md](08-opening.md)): nothing is released. | 400 `invalid`; 409 `taken` |
| 10 | The hub cannot serve now (a failure of its own at any step, or a release that failed for a reason of its own). | 503 `unavailable` |

The refusal is a problem document ([04-hub-api.md](04-hub-api.md)): its `code` is the name in the table and its HTTP status is the one in the table. A hub MUST release the spend only once steps 1 to 8 passed and the object and the spend are written, ready to be kept together, and a write refused at steps 1 to 8 MUST NOT use the spend: the wallet may offer it again. If the hub fails after releasing the spend (step 10), the wallet writing the same object with the same spend again has it kept without a new payment, as the release is idempotent.

When the checks pass the hub releases the spend, records that the spend paid, keeps the object (or, if the id holds the same object, renews it) and answers 200 with:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `kept_until` | integer (`i64`) | yes | When the hub forgets the object, in unix seconds: the time of the write plus `kept_for_secs`. |

Writing the same id again:

- With a spend that has paid already and the same object, while the object is kept: the hub answers 200 with the `kept_until` it answered before, renews nothing and releases nothing. Steps 1 to 5 are made first, so the repeat is refused 402 `unpaid` if the hub's fees have since risen above what the spend pays beyond its fee. A wallet that lost an answer sends the same body and the same release again, and MUST send the same object bytes: a sealed object carries a random nonce, so sealing again gives other bytes, which the hub refuses as another object (409 `taken`).
- With a fresh spend and the same object bytes while the object is kept: the hub renews the object, releasing the spend and answering a new `kept_until` of the time of the write plus `kept_for_secs`. This does not change the id's count towards the hub's limit.
- With any spend and other object bytes while the object is kept: 409 `taken`.
- After the object was forgotten: the id is free, and a write is a new one.

**Reference default:** the reference wallet does not renew an object by writing its id again. It writes a new set of objects under new ids on a later day and lets the old ones expire. It posts again the same body with the same release only when it lost the answer.

## Reading an object

**Reference:** `crates/licash-api/src/backups.rs` (`Stored`), `apps/hub/src/lib.rs` (`backup_read`), `apps/hub/src/backups.rs` (`Backups::get`), `crates/licash-wallet/src/checkpoint/restore.rs` (`Reader::read`)

The route is `GET /v1/backups/{id}`, with the id as above, no body and no payment: anyone with the id may read the object, which only its owner can open. The hub answers 200 with:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `object` | `hex` | yes | The object exactly as it was written, 32768 bytes. |
| `kept_until` | integer (`i64`) | yes | When the hub forgets it, in unix seconds. |

The refusals are:

| Status | `code` | When |
| --- | --- | --- |
| 400 | `invalid` | `{id}` is not hexadecimal of exactly 32 bytes. |
| 404 | `unknown_object` | The hub keeps no object under the id, or the one it kept is past its time. |
| 503 | `unavailable` | The hub cannot serve now. |

A hub MUST answer the bytes it was given and nothing else, and MUST NOT answer an object past its `kept_until`. A read does not renew an object. The reference hub sets no caching header on this route.

**Reference default:** the reference wallet checks that a hub still keeps what it wrote by reading back one object a day, at a time of the day of its own, and comparing it with the bytes it sealed. If the object is gone or differs it writes again.

## Keeping

**Reference:** `apps/hub/src/backups.rs` (`Backups::put`, `Backups::get`), `apps/hub/src/main.rs` (`PolicyArgs::backups`), `crates/licash-api/src/backups.rs` (`DEFAULT_KEPT_FOR`)

A hub keeps an object until `kept_until` and MUST answer reads of it until then. A hub that tells `kept_for_secs` in its terms MUST keep every object at least that long from its write or renewal, because a restoring wallet looks back that many days ([Restoring](#restoring)). A hub forgets an object once the current time is at or past `kept_until`: from then on it answers 404 `unknown_object`, and its id is free for another object, paid for by a new spend.

A hub MAY limit how many objects it keeps at once. At the limit it refuses a write under a new id (507 `full`) and still accepts a write that renews an object it keeps. It does not drop kept objects to make room. A hub MUST remember every spend that paid for good, including after the object it paid for was forgotten, because a forgotten spend would pay again.

**Reference default:** the hub counts a limit of 10 GiB of objects, that is 327680 objects of 32768 bytes, and the operator may set another or keep none. Forgotten objects are removed at the next write.

## The sealed object

**Reference:** `crates/licash-wallet/src/checkpoint.rs` (`seal`, `open`, `MAGIC`, `NONCE`, `TAG`, `PLAIN`, `HEADER`, `CHUNK`, `Keys::cipher`)

An object, as the hub stores it, is 32768 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `nonce` | 24 | 24 random bytes, new for each object. |
| `ciphertext` | 32728 | The plaintext below, encrypted. |
| `tag` | 16 | The Poly1305 tag of the AEAD. |

The cipher is XChaCha20-Poly1305 (draft-irtf-cfrg-xchacha: a 24-byte nonce, a 32-byte key, a 16-byte tag) with the tag following the ciphertext. The key is the seal key ([Keys and identifiers](#keys-and-identifiers)). The associated data is the 32 bytes of the object's identifier, as it is in the path, and nothing else. Binding the identifier means a hub cannot hand an object back under another id.

The plaintext is 32728 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `magic` | 4 | The ASCII bytes `LCK1`. |
| `made_at` | 8 | `u64` big-endian, when the write was made, in unix seconds. |
| `part` | 1 | `u8`, the index of this object's part, from 0. |
| `parts` | 1 | `u8`, how many parts the write has. |
| `length` | 4 | `u32` big-endian, the number of bytes of `chunk`. At most 32710. |
| `chunk` | `length` | The part's bytes of the backup. |
| `padding` | 32710 - `length` | Zero bytes. |

The header is 18 bytes, so a chunk holds at most 32728 - 18 = 32710 bytes. A writer MUST write the padding as zeros and MUST give the same `made_at` and `parts` to every object of a write. `parts` is at most 16 for the objects of a checkpoint ([What is backed up](#what-is-backed-up)). A part may have a `length` of 0.

A reader opens an object with these checks, in order, and any failure means the object is not this wallet's at this id (it is treated as absent, not as an error of the hub):

1. The object is exactly 32768 bytes.
2. The AEAD opens under the seal key, with the nonce in the first 24 bytes and the id as the associated data.
3. The plaintext is 32728 bytes and starts with `LCK1`.
4. `length` is at most 32710.

A reader does not check the padding, and does not check `made_at`, `part` or `parts` when it opens an object: the checks on those are in [Restoring](#restoring).

## Keys and identifiers

**Reference:** `crates/licash-wallet/src/checkpoint.rs` (`Keys::new`, `Keys::object`, `Keys::record`, `day_of`), `crates/licash-wallet/src/code.rs` (`HubId::of`), `crates/licash/src/crypto.rs` (`tagged_hash`), `crates/licash/src/spend.rs` (`ChainProfile::name`)

The inputs are:

| Name | Encoding |
| --- | --- |
| `seed` | The wallet's seed, 32 bytes ([the wallet seed](16-codes.md#the-wallet-seed)). |
| `network` | The name of the network as ASCII bytes with no length: `bitcoin`, `regtest`, `signet` or `mutinynet`. |
| `hub` | The hub's 16-byte identifier: the first 16 bytes of $`\mathrm{TH}(\texttt{"licash/code/hub"}, \mathit{address})`$, where $`\mathit{address}`$ is the 99 bytes of the `address` in the hub's info document ([02-notes.md](02-notes.md)). It is the hub's identity, not its URL, and [16-codes.md](16-codes.md) defines it for payment codes too. |
| `day` | $`\mathrm{BE32}(\lfloor \text{unix seconds} / 86400 \rfloor)`$, the day of the write (`u32`, saturating at 4294967295). |
| `slot` | 1 byte, `u8`: which write of that day, from 0. |
| `part` | 1 byte, `u8`: the part's index, from 0. |

The keys and identifiers are:

| Value | Formula |
| --- | --- |
| seal key | $`\mathrm{TH}(\texttt{"licash/checkpoint/key"}, \mathit{seed}, \mathit{network})`$ |
| id key | $`\mathrm{TH}(\texttt{"licash/checkpoint/id"}, \mathit{seed}, \mathit{network})`$ |
| checkpoint object id | $`\mathrm{TH}(\texttt{"licash/checkpoint/object"}, \mathit{id\_key}, \mathit{hub}, \mathit{day}, \mathit{slot}, \mathit{part})`$ |
| record object id | $`\mathrm{TH}(\texttt{"licash/checkpoint/record"}, \mathit{id\_key}, \mathit{hub}, \mathit{day}, \mathit{slot}, \mathit{part})`$ |

The hashed input of an object id is 32 + 16 + 4 + 1 + 1 = 54 bytes after the tag. The hub is in the id so that a wallet's objects at two hubs share nothing, and the day and slot make each write's ids new, so that no id is written twice.

The reference wallet uses other `licash/checkpoint/` tags (`content`, `payment`, `sealed`, `time`, `audit`, `owners`) only inside itself, for its own bookkeeping and scheduling. No other implementation needs them to write or restore a backup.

## What is backed up

**Reference:** `crates/licash-wallet/src/checkpoint.rs` (`Checkpoint`, `Checkpoint::write`, `Checkpoint::read`, `Checkpoint::decode`, `Checkpoint::parts`, `RecordState`, `FORMAT`, `MOST_PARTS`, `MOST_RECORD_PARTS`, `MOST_STATUS`, `digest_of`)

A backup, called a checkpoint, is a CBOR document ([RFC 8949](https://www.rfc-editor.org/rfc/rfc8949)). It is not compressed. A writer MUST use definite-length arrays, byte strings and text strings, and the reference writer uses the shortest encoding of every integer. A reader MUST refuse bytes after the document. The document is cut into chunks of 32710 bytes (the last one shorter, and every one in order of `part`), one chunk to an object. A checkpoint of 0 bytes is one object with an empty chunk. A checkpoint is at most 16 objects, so at most 16 x 32710 = 523360 bytes.

The checkpoint is a CBOR array of 9 items, `format` 2:

| Item | CBOR | Meaning |
| --- | --- | --- |
| `format` | unsigned integer | 2. |
| `network` | text | The network's name, as in [Keys and identifiers](#keys-and-identifiers). |
| `made_at` | unsigned integer | When the checkpoint was made, in unix seconds. The reference wallet writes the same value as the objects' `made_at`. |
| `hubs` | array of hub | The hubs the checkpoint names. |
| `keysets` | array of keyset | The keysets the notes are of. |
| `notes` | array of note | The notes the wallet holds. |
| `owners_next` | unsigned integer (`u32`) | The index the next one-time owner key takes. |
| `codes` | array of code | The labels of the extra payment codes. |
| `records` | array of record | The records the app keeps backed up. |

A hub is an array of 5:

| Item | CBOR | Meaning |
| --- | --- | --- |
| `urls` | array of text | The hub's URLs, most preferred first. |
| `address` | byte string | The 99 bytes of the hub's address ([02-notes.md](02-notes.md)). |
| `trusted` | boolean | Whether the wallet trusted the hub. |
| `inbox_after` | unsigned integer or null | Where the wallet had read the hub's inbox ([15-delivery.md](15-delivery.md)). |
| `deposit_next` | unsigned integer or null | The number the next deposit at the hub takes. |

A keyset is an array of 2: `hub` (unsigned integer `u32`, an index into `hubs`) and `bytes` (byte string, the keyset as [02-notes.md](02-notes.md) writes it).

A note is an array of 12:

| Item | CBOR | Meaning |
| --- | --- | --- |
| `keyset` | unsigned integer (`u32`) | An index into `keysets`. |
| `id` | byte string | 64 bytes, the note's identity $`P \mathbin{\Vert} Q`$ ([02-notes.md](02-notes.md#the-note-identity)). |
| `amount` | unsigned integer | The amount, in msat. |
| `blinding` | byte string | 32 bytes, the scalar $`s`$ ([02-notes.md](02-notes.md)). |
| `issuance` | byte string | The compact note, $`\mathit{ctx} \mathbin{\Vert} \mathit{index} \mathbin{\Vert} \mathit{issued}`$ ([02-notes.md](02-notes.md#the-compact-note)): with `id`, `amount` and `blinding` it is the note, which the restoring wallet verifies under the keyset. |
| `proposal` | byte string | 32 bytes, the id of the proposal that made the note ([05-payments.md](05-payments.md)). |
| `ephemeral` | byte string | 33 bytes, the proposal's ephemeral key $`A`$ ([02-notes.md](02-notes.md#paying-an-address)). |
| `branch` | unsigned integer (`u8`) | The branch of the proposal the note is an output of: 0 for the pay branch, any other value (the reference writes 1) the refund branch. |
| `position` | unsigned integer (`u32`) | The position $`k`$ of the note's output in that branch of the proposal, from which the output's derivation index is $`j = k`$ (pay branch) or $`2^{31} + k`$ (refund branch) ([02-notes.md](02-notes.md#paying-an-address)). With `ephemeral` and `amount` it derives the note's keys, so a wallet cannot spend the note without it. |
| `known_to_hub` | boolean | The wallet's flag that the hub knows the note's amount. |
| `owner` | unsigned integer (`u32`) or null | Which owner keys the note was received under. Null is the wallet's main owner, whose roots derive from the seed ([02-notes.md](02-notes.md)). A number $`n`$ is the one-time owner $`n`$, whose keys derive from the seed as the main owner's do from $`\mathrm{TH}(\texttt{"licash/receive/owner"}, \mathrm{TH}(\texttt{"licash/receive/seed"}, \mathit{seed}), \mathrm{BE32}(n))`$ in place of the seed. A wallet that restores a note with an `owner` MUST derive its keys from that owner, not the main one. |
| `claim` | byte string or null | The 32-byte id of the contract whose recovery claimed the note, or null. |

The notes listed are those the wallet can spend, those reserved by a payment under way (listed as unspent: the hub says which it spent), and those a contract's recovery claimed (with `claim` set). A hub listed is each hub the wallet trusts and each hub of a listed keyset, including a frozen hub. A code is an array of 2: an unsigned integer (`u32`), the number of an extra payment code of the wallet, from 1 ([16-codes.md](16-codes.md)), and a text label. A note whose `claim` is set was taken from the wallet by a contract's recovery: the restoring wallet records it as claimed by that contract, not as spendable.

A record is an array of 6:

| Item | CBOR | Meaning |
| --- | --- | --- |
| `key` | byte string | 32 bytes, the app's key for the record. |
| `digest` | byte string | 32 bytes, $`\mathrm{TH}(\texttt{"licash/checkpoint/body"}, \mathit{body})`$. |
| `len` | unsigned integer | The body's length in bytes. |
| `parts` | unsigned integer (`u8`) | The number of objects the body is in: 1 to 64. |
| `status` | byte string | At most 4096 bytes, the app's own. |
| `locations` | array of location | Where the body is kept. |

A location is an array of 4: `address` (byte string, the hub's 99-byte address), `day` (unsigned integer `u32`), `slot` (unsigned integer `u8`) and `kept_until` (integer, unix seconds). A record's body is bytes the app gave the wallet and the wallet does not read. It is cut into chunks of 32710 bytes and sealed like a checkpoint, one object to a chunk, under record object ids at the `day` and `slot` of each location, parts 0 to `parts` - 1, and each object's `parts` is the record's `parts`.

A reader MUST refuse a checkpoint that is not a definite-length array of 9 items of `format` 2 with the types above (a `u32` or `u8` item above its range, a record `key` or `digest` or a note's `claim` that is not 32 bytes, an `owner` above `u32`, an indefinite-length array), bytes after the document, a note whose `keyset` is not an index into `keysets`, a keyset whose `hub` is not an index into `hubs`, a record with `parts` 0 or above 64 or a `status` above 4096 bytes. The reference reader also reads a checkpoint of `format` 1, which no writer produces now: an array whose header says 7 although it holds the items of format 2 without `records`, notes of 11 items (no `claim`), and no records.

## Restoring

**Reference:** `crates/licash-wallet/src/checkpoint/restore.rs` (`Wallet::restore_from_hubs`, `scan_hub`, `assembled`, `Reader::read`, `read_parts`, `take_hub`, `MOST_READS`, `MOST_SLOTS`), `crates/licash-wallet/src/checkpoint.rs` (`reassemble`, `joined`, `Checkpoint::decode`)

A wallet restores from its seed, its network and the URLs of hubs it is given: the reference restore finds hubs no other way, so a restoring implementation needs the URLs of the hubs the wallet may have written to (any hub it trusted that kept backups, [Terms](#terms)). Each hub the wallet wrote to holds a whole copy of the checkpoint, which itself lists all the wallet's hubs with their URLs, so one reachable hub holding a copy is enough to learn the rest. For each URL it reads the hub's info document and requires that it proves the hub's identity on the network ([04-hub-api.md](04-hub-api.md)). It computes `hub` from the info's address, skips a hub it already reached under another URL, and skips a hub that tells no `backups` terms.

At each hub the wallet looks for the newest whole checkpoint:

1. Let $`\mathit{today}`$ be the current day ($`\lfloor \text{unix seconds} / 86400 \rfloor`$) and $`\mathit{back}`$ the number of whole days in `kept_for_secs`, rounded up, at most 128. The days asked are $`\mathit{today}`$ down to $`\mathit{today} - \mathit{back}`$, newest first.
2. For a day, ask slot 0, then slot 1, and so on, for part 0 of each (the object id of [Keys and identifiers](#keys-and-identifiers)), up to 32 slots (0 to 31). The first slot whose part 0 the hub does not keep (404 `unknown_object`) ends the day, so a writer MUST use slots from 0 without a gap. An object the hub keeps that does not open as this wallet's (the checks of [The sealed object](#the-sealed-object)) is a slot taken that holds nothing readable: the wallet goes on to the next slot.
3. If the day holds a slot whose part 0 opened, take those slots from the last to the first and try to assemble each. The first that assembles is the hub's checkpoint, and the search at this hub stops. If none assembles, go to the next older day.
4. To assemble a slot: the part 0's `parts` MUST be from 1 to 16. Ask parts 1 to `parts` - 1 under the same day and slot. Every one MUST be kept and open. Sort the opened parts by `part`: they MUST be `parts` in number, with `part` equal to their index, and every `made_at` and `parts` MUST equal the first's. Join the chunks in order, and decode the result as a checkpoint ([What is backed up](#what-is-backed-up)). Its `network` MUST be the wallet's network. A slot that fails any of this is not whole and is passed over.
5. A hub is asked at most 128 objects. A restore that would ask more ends the search at that hub with an error and takes no checkpoint from it. Any answer to a read other than 200 or 404 `unknown_object` ends the search at that hub the same way.

The wallet then takes, of the checkpoints found at all the hubs, the one with the greatest `made_at` (the document's, not the object's; the first one found if equal). It adds each hub the checkpoint names, at the first of its URLs (then the URLs the wallet was given) whose info document shows the checkpoint's `address`; the hub is trusted if the checkpoint says so, and visited only if not. It keeps a note only if its keyset's bytes equal a keyset the hub shows, and if the note rebuilds from its fields to a valid note of that keyset. It records each note's `owner` with the note, so that its keys derive from that owner ([What is backed up](#what-is-backed-up)). It raises its counters to the checkpoint's (`owners_next`, so that no one-time owner number a note was received under is taken again, and each `deposit_next`) and never lowers one it holds, sets a hub's inbox cursor from `inbox_after` only if it has none, and then checks the notes against their hubs and looks through the inboxes from the cursors. A note the hubs show spent is dropped.

For each record the wallet reads the body from its locations, at the hubs it knows by `address`: part 0 of the location's `day` and `slot`, whose `parts` MUST equal the record's `parts`, then the other parts. It joins the chunks, and takes the body only if its length equals `len` and $`\mathrm{TH}(\texttt{"licash/checkpoint/body"}, \mathit{body})`$ equals `digest`. The first location that holds a whole body gives it.

**Reference default:** after a restore the wallet records the slots of today it found taken at each hub, so that its next write there takes a later slot and no payment is wasted on an id that is taken. A wallet that writes a checkpoint and gets 409 `taken` retires that slot and writes to the next slot of the day, with at most 3 slots tried in one attempt, and then fails the attempt (the next round tries again).

**Reference default:** the reference wallet writes a checkpoint to a hub at most once a day at a random time of the day of its own, when the checkpoint has changed since its last write there, when the newest write expires within 30 days, or when its audit found the object gone. It pays every part of a write before it seals the checkpoint, so that the checkpoint holds the change from the payments, and it records the write before paying.

## The contract records

**Reference:** `apps/contracts/src/holder/backup.rs` (`publish`, `backup_records`, `import_restored`, `import_records`, `import_contract`, `import_recovery`, `key_of`, `recovery_key_of`, `Body`, `Status`, `RecoveryBody`, `Status::urgent`, `CONTRACT_BODY`, `RECOVERY_BODY`, `STATUS_VERSION`, `STATUS_MAX`), `crates/licash-contract/src/opening/state.rs` (`Holder::to_compact_bytes`, `Holder::load_compact`, `COMPACT`, `FORMAT`, `OWN_KEY`), `crates/licash-contract/src/wire.rs` (`Writer`, `Reader`, `Open`, `Terms`, `Commit`, `Choose`, `Offer`, `Consent`), `apps/contracts/src/holder/recovery.rs` (`exported`, `State`, `Stage::as_str`, `FORMAT`), `crates/licash-api/src/lib.rs` (`Fees`), `crates/licash-wallet/src/checkpoint.rs` (`Wallet::set_backup_records`)

[What is backed up](#what-is-backed-up) says that a record's body is bytes the wallet does not read. This section is what the reference wallet's contract layer puts in those bytes, so that another wallet can restore the contracts of a phone from a backup, and can write records the reference restores. A wallet restored from its seed alone has no contract: the signed graph and the hub's signatures on it cannot be rebuilt from the seed, and a contract is of no use to a wallet without them. A contract's record keeps them.

A wallet that holds contracts ([07-contract.md](07-contract.md) to [10-recovery.md](10-recovery.md)) hands the backup layer one record for each contract that is funded and not over, and a second record for its recovery once the recovery is past giving up. The set is the current one every time: the layer below replaces the last set with it. A record has a `key` ([The record keys](#the-record-keys)), a body that is written once ([The contract body](#the-contract-body), [The recovery body](#the-recovery-body)), a status that changes and is small ([The status](#the-status)), and an `urgent` flag that is not backed up but tells the layer below to write a change of the record at once. Integers are big-endian, a signed one in two's complement, and $`\mathrm{blob}(b)`$ is $`\mathrm{BE32}(\mathrm{len}(b)) \mathbin{\Vert} b`$ as in [01-primitives.md](01-primitives.md).

**Reference default:** the reference writes a record for each contract whose phase is Funded and which is not over: not given up, its `F` not dead, the chain's tip below its `close_height`, and its recovery, if any, at neither stage `done` nor `lost`. A contract whose snapshot cannot be read is left out, and so is a recovery whose state cannot be read (its contract's status tells there is one). A wallet without contracts writes no record and makes no contracts store. The reference makes a contract's body once for a process and writes the same bytes each time, because the layer below writes a body again, and pays for it again, when its bytes change. A writer SHOULD give the same body bytes for the same contract each time.

### The record keys

The key of the record of a contract with id $`\mathit{id}`$ (the 32 bytes of the Base's `nonce`, [08-opening.md](08-opening.md#the-envelope)) and of the record of its recovery are

```math
\begin{aligned}
\mathit{key} &= \mathrm{TH}(\texttt{"licash/contract-backup/v1"}, \mathit{id}) \\
\mathit{key}_{\mathrm{recovery}} &= \mathrm{TH}(\texttt{"licash/contract-backup/recovery/v1"}, \mathit{id})
\end{aligned}
```

A key names no contract to anyone who does not know the id. A reader MUST check on import that a record's key is the one its contract's id gives: the id is the `id` of the compact state of a contract's body (the 32 bytes after its 9-byte header) and of a recovery's body.

### The contract body

A contract's record has this body. The `compact` is the contract's snapshot ([The compact holder state](#the-compact-holder-state)), which is most of its size: about 140 KB in the reference's test contract.

| Field | Size | Value |
| --- | --- | --- |
| `kind` | 1 | `0x01`. |
| `hub` | 4 + n | `blob` of the hub's URL, UTF-8 text. |
| `mock` | 1 | `0x00`, or `0x01` for a contract opened under the mock authority ([08-opening.md](08-opening.md#open)). |
| `deposit` | 36 | Her deposit coin's outpoint in Bitcoin consensus bytes: the txid in internal byte order, then the index as $`\mathrm{LE32}`$. |
| `value` | 8 | `u64`, the value of the deposit coin in sat. |
| `price` | 8 | `u64`, what opening cost her from the deposit in sat: her reserve and the hub's fee. |
| `cap` | 4 | `u32`, the most the contract protects, in sat. |
| `assert_height` | 4 | `u32`, the Base's `request_height`: the last block a recovery can assert in. |
| `close_height` | 4 | `u32`, the Base's `close_height`. |
| `since` | 4 | `u32`, the chain's height when she began opening the contract. |
| `created_at` | 8 | `i64`, unix seconds when the wallet recorded the contract. |
| `compact` | 4 + n | `blob` of the compact holder state. |

A reader MUST refuse a body whose `kind` is not 1, whose `hub` is not UTF-8, whose `mock` is neither 0 nor 1, that is cut short, whose length of `hub` or `compact` goes past the bytes, or that continues past `compact`. The reader of the body checks nothing more: a `hub` may be empty and a `compact` too, and [Restoring a contract](#restoring-a-contract) says what the wallet checks after reading.

### The status

The status of a contract's record is what changes after the contract is funded and matters to safety. It is at most 4096 bytes ([What is backed up](#what-is-backed-up)), and a writer MUST NOT write a longer one. The reference writes at most 222 bytes (57 and the text of its ceilings).

| Field | Size | Value |
| --- | --- | --- |
| `version` | 1 | `0x01`. |
| `funded` | 1 | `0x00` if the wallet did not fund part of the contract itself (no `amount`, no `received`), else `0x01`. |
| `amount` | 8 | Only if `funded` is 1. `u64`, the sat she funded herself ([08-opening.md](08-opening.md#funded-notes)), at most $`2^{63} - 1`$. |
| `received` | 1 | Only if `funded` is 1. `0x01` if her wallet received the notes the hub issued for it, else `0x00` (no `received_at`). |
| `received_at` | 8 | Only if `received` is 1. `i64`, unix seconds when it received them. |
| `fold` | 1 | `0x01` if she signed a closing transaction of the contract together with the hub ([08-opening.md](08-opening.md#closing-together)), else `0x00`. |
| `fold_txid` | 32 | Only if `fold` is 1. The closing transaction's txid in Bitcoin consensus bytes, which is the internal byte order, not the usual reversed text. |
| `fees` | 4 + n | `blob` of the JSON of the fee ceilings below. |
| `recovery` | 1 | `0x01` if her recovery is past giving up and a record of its own keeps it ([The recovery body](#the-recovery-body)), else `0x00`. |

The `fees` are the fees ([04-hub-api.md](04-hub-api.md#fees)) that her owner agreed to for this contract's hub: the most a hub may charge for a spend, a lock's pay branch, its refund branch and each output ([04-hub-api.md](04-hub-api.md#fees-that-rise)). The text is a JSON object with the members `spend`, `lock` and `refund`, each `{"base_msat": u64}`, and `output_msat` (`u64`) left out when 0. A reader MUST read a member that is absent as 0, as for a hub's info, so that `{}` is the ceilings of 0, and MUST refuse text that is not JSON of this form. **Reference default:** the reference writes the members in that order with no white space, for example `{"spend":{"base_msat":3000},"lock":{"base_msat":1000},"refund":{"base_msat":2500}}`.

A reader MUST refuse a status of more than 4096 bytes, whose `version` is not 1, whose flags are not 0 or 1, whose `fees` is not read as above, that is cut short or whose `fees` goes past the bytes, or that continues past `recovery`.

**Reference default:** a record is urgent, which the layer below writes at once and not at the wallet's time of the day, when it holds what no later copy of the wallet can know: its status has a `fold`, or `recovery` is 1, or `funded` is 1 and `received` is 0. A recovery's record is always urgent.

### The compact holder state

The `compact` of a contract's body is the holder's snapshot of the opening as it stands once she funded it, without the dealing, which her seed regenerates. It is the state a holder stores to resume an opening ([08-opening.md](08-opening.md#storing-resuming-and-abandoning)), written as the reference holder writes it, with the magic `LCOC`. The whole snapshot of the same fields, which also keeps the dealing and starts with `LCOS`, is the wallet's own store and never travels in a record: a reader of a compact state MUST refuse `LCOS`, and the reference reader of a whole state refuses `LCOC`.

| Field | Size | Value |
| --- | --- | --- |
| `magic` | 4 | `LCOC`. |
| `format` | 2 | `u16`: 10, or 11 exactly when the Open carries the holder's own Groth16 key (`setup`, [08-opening.md](08-opening.md#open)). For a contract on BLS12-381 (graph id 26, experimental and not for production, [07-contract.md](07-contract.md)) 13 and 14 take their places. 12 is no format. |
| `derivation` | 1 | 2: the version of the holder's key derivation ([07-contract.md](07-contract.md#derivation)). |
| `side` | 1 | 0, the holder. |
| `phase` | 1 | The holder's phase: 0 started, 1 committed, 2 chosen, 3 consented, 4 signing, 5 funded. A contract record is written at phase 5. |
| `id` | 32 | The opening's id. |
| `quote` | 422 + L | The Quote the holder holds: the fields of [The Offer](08-opening.md#the-offer) before `lock`, where $`L`$ is the length of the checkpoint inside it. |
| `checkpoint` | 4 + L | `blob` of the checkpoint of the header chain her opening runs on (`LICASH-CP\x02`, [11-statement.md](11-statement.md#bytes)). |
| `open` | 4 + n | `blob` of the body of her Open ([Open](08-opening.md#open), without its envelope). |
| `terms` | 1 or 5 + n | A flag byte, then if it is 1 a `blob` of the body of the hub's Terms ([Terms](08-opening.md#terms)). |
| `commit` | 1 or 5 + n | A flag byte, then if it is 1 a `blob` of her Commit without its dealing: `b_key`, `e_key`, `commitment count` and `commitments` ([Commit](08-opening.md#commit)), and nothing after. |
| `hmsg` | 4 + 32 each | `u32` count, then one 32-byte hash for each instance, instance 1 first. |
| `kept` | 1 or 5 + n | A flag byte, then if it is 1 a `blob` of the body of the hub's Choose ([Choose](08-opening.md#choose)). |
| `offer` | 1 or 5 + n | A flag byte, then if it is 1 a `blob` of the body of the hub's Offer ([Offer](08-opening.md#offer)). |
| `consent` | 1 or 5 + n | A flag byte, then if it is 1 a `blob` of the body of her Consent ([Consent](08-opening.md#consent)). |
| `signed` | 1 or 5 + n | A flag byte, then if it is 1 a `blob` of `F` in Bitcoin consensus bytes with the hub's inputs signed and hers not (the body of a [Signed](08-opening.md#signed)). A hub of this version never sends the Signed that it comes from. |
| `funded` | 1 or 5 + n | A flag byte, then if it is 1 a `blob` of `F` in Bitcoin consensus bytes: whole, or with her deposit input's witness alone if she signed first (the body of a [Funded](08-opening.md#funded) when whole). |
| `signed_at` | 1 or 9 | A flag byte, then if it is 1 a `blob` of 4 bytes: a `u32`, the chain's height when she signed her deposit input first. |
| `checksum` | 32 | $`\mathrm{SHA256}`$ of every byte before it. |

Every flag is 0 or 1. In a state of phase 5 the sections `terms`, `commit`, `kept`, `offer`, `consent` and `funded` are all present, and `signed` and `signed_at` may be. The sections are the messages of the opening, in the bytes those messages have; the three sections that are not a specified message are these:

- `hmsg` holds, for each of the Base's `instances`, the 32-byte hashlock of the garbled instance as the holder computed it when she garbled ([Instance](08-opening.md#instance)), which she compiles the graph with for the kept instances (the entry $`i - 1`$ for each kept instance number $`i`$). It is Lichen's `Instance::hmsg`: this specification does not say how it is computed.
- The `commit` section is a Commit of [Commit](08-opening.md#commit) cut after `commitments`: the first two fields are her one-time keys $`b`$ (212 bytes) and $`E`$ (1,352 bytes), the third the count of instances, and the commitments each 32 bytes. Its `dealing`, a Lichen `vsss::Dealing` of 254 digits (381 on BLS12-381), is not written: the reference regenerates it from her garbler's seed (the child `garbler` of the root of [Derivation](07-contract.md#derivation)), the Base's `instances` and `kept`, the graph's kind and the Base's journal, by Lichen's `Garbler::new` and `Garbler::dealing`, and refuses the state if the dealing it makes is another's. Nothing in this specification lets a wallet that does not run Lichen's garbler regenerate the dealing: such a wallet can keep the state and write it again, not load it.
- `signed_at` is set when she signed her deposit input before the hub signed its own: the chain's height then. The reference refuses a `funded` that is not wholly signed unless `signed_at` is present.

A reader MUST refuse a state of fewer than 41 bytes, one whose `checksum` is not that of the bytes before it, one whose `magic` is not `LCOC`, whose `format` is not 10, 11, 13 or 14 (the reference names the formats 0 to 6, 7, 8 and 9 as of an earlier release's contracts, played to their end by that release, and 15 and above as of a later one), whose `format` is not of the curve of its quote's graph, whose `derivation` is not 2, whose `side` is not 0, whose `phase` is above 5, that is cut short in a section, or that continues after `signed_at`.

**Reference default:** the reference reader does not stop at the framing. It decodes each section as the message it is, requires that the Open's `setup` is present exactly when `format` is 11 or 14, that her keys (the Open's three keys, `claim_key` and the commit's one-time keys) are those her seed and the id derive ([07-contract.md](07-contract.md#derivation)), that the sections present are those of the phase (`terms` and `commit` from phase 1, `kept` from 2, `offer` and `consent` from 3, `signed` only from 4, `funded` exactly at 5, `signed_at` only from 5) and say the phase the header gives, that `commitments` and `hmsg` have as many entries as the Base's `instances`, and that the terms, the choice, the hub's signatures and presignatures, her own signatures and `F` pass the checks of [Offer](08-opening.md#offer) and [Signing and funding](08-opening.md#signing-and-funding) again.

### The recovery body

A contract whose recovery is past giving up has a second record, whose key is $`\mathit{key}_{\mathrm{recovery}}`$, whose `status` is empty and which is urgent. The body is the recovery as the reference holder keeps it: her claim's filing and the progress of her recovery ([10-recovery.md](10-recovery.md)), tens of KB, so that a wallet restored from the backup that recovers again files the same claim. A recovery that her owner can still revoke is not a record: it goes on, or is given up, with the wallet that has it.

| Field | Size | Value |
| --- | --- | --- |
| `kind` | 1 | `0x02`. |
| `id` | 32 | The contract's id. |
| `format` | 8 | `i64`: 2. |
| `stage` | 4 + n | `blob` of the stage's name, ASCII text. |
| `created_at` | 8 | `i64`, unix seconds when the recovery began. |
| `state` | 4 + n | `blob` of the recovery's state: UTF-8 JSON of one object. |

The stages are, in the reference's order: `claiming`, `claimed`, `irrevocable`, `signing`, `published`, `requested`, `timing-out`, `timed-out`, `sweeping`, `done`, `answered`, `lost`, `giving-up`, `asserted`, `succeeding`, `challenging`, `challenged`, `paid`, `folding`, `contesting` and `contested`. The `state` is the reference holder's own, `State` of `apps/contracts/src/holder/recovery.rs` (about 40 members, which this specification does not list): a wallet that does not run the reference's recovery keeps the bytes and writes them again unchanged. The reference writes it as `recovery::exported` leaves it: without `from`, the cursor of her scans of the chain that every step moves, and without `next_at` while an assertion is not yet checked, so that a step that only watches the chain leaves the bytes as they were and the body is not written again at every hub.

A reader MUST refuse a body whose `kind` is not 2, whose `stage` is not UTF-8, whose length of `stage` or `state` goes past the bytes, that is cut short or that continues past `state`. After reading it MUST also refuse a `format` other than 2, a `stage` that is not one of the names above and a `state` that is not the JSON of the reference's `State` (which refuses a member it does not know): the reference does so before it keeps the recovery.

### Restoring a contract

The restore of [Restoring](#restoring) gives the wallet each record's key, status and body, a body none where no hub holds it whole. A record without a body is told to the owner and not imported. The reference imports the contract records before the recovery records whatever the order they come in, and a record that is refused does not stop the others. For a contract's record it:

1. Reads the body ([The contract body](#the-contract-body)) and the status ([The status](#the-status)).
2. Loads the `compact` with the wallet's contract seed ([16-codes.md](16-codes.md#what-the-seed-derives)), as [The compact holder state](#the-compact-holder-state) says, which refuses a snapshot of another seed.
3. Requires that the record's `key` is the key of the id in the state, that the state's phase is at least 5 (a contract short of Funded has nothing signed and is refused), and that the body's `mock` is the wallet's own trust (`mock` 1 only on a regtest wallet).
4. Requires that the body's `deposit`, `cap`, `assert_height` and `close_height` are those of the signed Base: the deposit outpoint, `cap`, `request_height` and `close_height`.
5. Keeps the contract unless the wallet already holds one of that id, which is left as it is: from the body's fields `hub`, `mock`, `deposit`, `value`, `price`, `cap`, `assert_height`, `close_height`, `since` and `created_at`, from the state `F`'s txid and the whole snapshot it rebuilt (the dealing regenerated), and from the status the funded amount and whether it was received, the `fold` and the fee ceilings. Its fate is open, to be found again from the chain.

The restored contract is held as a restored copy is: the wallet makes no new request of it, and so no recovery, until its owner confirms that no other copy of the wallet began one. Her consent to exit is not restored. Importing the same records again changes nothing.

For a recovery's record the reference reads the body, requires that the record's `key` is the recovery key of the body's `id`, that the status is empty and that the body is a recovery as [The recovery body](#the-recovery-body) says, and keeps it only for a contract the wallet holds (imported now or before) that has no recovery. Keeping it pins the contract's request and lifts the hold above. A contract whose recovery record is missing or refused stays held.

A wallet that does not run the reference's holder can still read bodies and statuses, read the id from the compact state, check the key, and write the records again unchanged; it cannot load the state.

## The folder backup

**Reference:** `apps/mobile/core/src/snapshot.rs` (module documentation, `Keys`, `pack`, `unpack`), `apps/mobile/core/src/wallet/autobackup.rs` (module documentation), `apps/web/core/src/backups.rs`

A second kind of backup keeps no hub and pays nothing: the reference phone wallet (and its browser build, which shares the format) writes sealed files into a folder the user chose, which the device or a sync tool keeps and shares between the user's devices. A file is sealed under a key of the wallet's seed and network, so a folder reveals no more than the sizes and the dates of its files. The files hold the wallet's own files (its database, its contacts and the app's settings) and not a checkpoint: a restore from them yields what the writing wallet held.

Two things are protocol here and bind another implementation: the keys, the names a reader looks files up by and the layout of a sealed file, so that another wallet can open a backup the reference wrote and write one the reference opens; and the checks a reader makes before it trusts a snapshot. The rest is the reference wallet's own and is marked **Reference default**: when a backup is made, the clock its generations use, how many are kept, and what the files inside are.

What another wallet can do with this section: find a wallet's backup files in a folder, open and authenticate a snapshot, check its manifest and digests, list and extract its files, and write a snapshot the reference restores. What it cannot do from this chapter: read `wallet.sqlite`, which is the reference wallet's SQLite database, whose tables and columns this specification does not give, or `app.json` and `contacts.json`, which are the app's own JSON. The reference database holds the wallet's seed (the browser build writes it in before sealing), so a snapshot is as secret as the seed, and the seal is what protects it. A backup of notes that another wallet restores is the checkpoint of [What is backed up](#what-is-backed-up), not this.

### Folder keys and names

**Reference:** `apps/mobile/core/src/snapshot.rs` (`Keys::of`, `Keys::folder`, `Keys::blob_name`, `snapshot_name`, `parse_snapshot`, `MOST_GENERATION`, `tagged`), `apps/mobile/core/src/wallet/autobackup.rs` (`backup_folder_name`)

The inputs are the wallet's `seed` and `network` of [Keys and identifiers](#keys-and-identifiers). The hash is $`\mathrm{TH340}`$, the tagged hash of BIP340 ([01-primitives.md](01-primitives.md#hashes)), not the $`\mathrm{TH}`$ of the hub backups' keys, and its tags are not those of the checkpoint's:

| Value | Formula |
| --- | --- |
| seal key | $`\mathrm{TH340}(\texttt{"licash/backup/key"}, \mathit{seed}, \mathit{network})`$ |
| folder id | The first 8 bytes of $`\mathrm{TH340}(\texttt{"licash/backup/folder"}, \mathit{seed}, \mathit{network})`$ |
| folder name | `Licash-` followed by the folder id as 16 lowercase hexadecimal digits |
| blob name | `b-`, then the first 16 bytes of $`\mathrm{TH340}(\texttt{"licash/backup/blob"}, \mathit{seal\_key}, \mathrm{SHA256}(\mathit{state}))`$ as 32 lowercase hexadecimal digits, then `.lcb` |
| snapshot name | `s-`, the generation as 20 decimal digits (zero padded), `-`, the writer (4 bytes) as 8 lowercase hexadecimal digits, then `.lcb` |

A wallet MUST use the seal key and the folder id as above, because the seal key opens every file and the folder id is in every header. A wallet MUST name a blob as above, because a reader looks a blob up by the name its digest gives, in the same folder as the snapshot that lists it. A wallet that wants the reference app to find its files MUST write them in a folder named as above, inside the folder the user chose.

A snapshot's name is not what restoring goes by: a reader finds snapshots by their headers ([Restoring a folder backup](#restoring-a-folder-backup)), whatever their names. The name tells installs apart and what an install may delete, and the generation in it is how a writer learns the highest generation a folder holds. A writer SHOULD name its snapshots as above. A reader reads a name as a snapshot's if it starts with `s-` and ends with `.lcb`, the text between them is a generation, a decimal `u64` of any number of digits, at most $`2^{53}`$, followed by `-` and exactly 8 more bytes (the writer, which the reference does not check to be hexadecimal), and as nothing else otherwise.

**Reference default:** the reference draws the writer once for an install, 4 random bytes, and keeps it. A generation is the clock's milliseconds, raised to one more than the install's last and one more than the highest in the names present, so that no install ever writes a generation twice and a later snapshot has a higher one. The $`2^{53}`$ limit exists because names are anyone's who can write to the folder: one beyond it is no snapshot's.

### The sealed file

**Reference:** `apps/mobile/core/src/snapshot.rs` (`Keys::header`, `Keys::seal_with`, `Keys::peek`, `Keys::open`, `MAGIC`, `VERSION`, `SNAPSHOT`, `BLOB`, `HEADER`, `NONCE`, `TAG`, `MOST`, `SEALED_MOST`)

A file of a folder backup, a snapshot or a blob, is:

| Offset | Size | Field | Value |
| --- | --- | --- | --- |
| 0 | 4 | `magic` | The ASCII bytes `LCAB`. |
| 4 | 1 | `version` | 1. A file of another version is refused. |
| 5 | 1 | `kind` | 1 for a snapshot, 2 for a blob. |
| 6 | 8 | `folder` | The folder id. |
| 14 | 8 | `generation` | `u64` big-endian: the snapshot's generation, 0 for a blob. |
| 22 | 4 | `writer` | The install that wrote the snapshot, zeros for a blob. |
| 26 | 24 | `nonce` | 24 random bytes, new for each file. |
| 50 | $`n`$ | `ciphertext` | The plaintext, encrypted. |
| 50 + $`n`$ | 16 | `tag` | The Poly1305 tag of the AEAD. |

The cipher is XChaCha20-Poly1305 as for [the sealed object](#the-sealed-object), under the seal key, with the 24 bytes of `nonce` and the tag following the ciphertext. The associated data is the first 26 bytes, the `magic` to the `writer`, so that a file's kind, generation and writer cannot be changed. A file is 66 + $`n`$ bytes. A writer MUST NOT seal a plaintext of more than $`2^{26}`$ = 67108864 bytes, and a reader MUST refuse a file of more than 67108930 bytes (that plus 66) without reading the rest. A writer MUST use a nonce that is never used twice under a key; the reference draws 24 random bytes.

A reader reads a file as a backup of its wallet in these steps, and any failure means the file is not one (the reference passes over it):

1. The file is at least 66 bytes, starts with `LCAB`, and its `folder` is the wallet's folder id. These are decided from the first 66 bytes alone, which is how a reader lists a folder without reading its files whole.
2. The `version` is 1.
3. The AEAD opens under the seal key with the file's `nonce` and its first 26 bytes as the associated data.
4. The `kind` is the one expected: 1 for a snapshot, 2 for a blob. Opening does not check it.

The reference reader does not check the `generation` or the `writer` of a blob. A reader MUST check that a snapshot's `generation` is the manifest's ([The manifest](#the-manifest)).

### The snapshot archive

**Reference:** `apps/mobile/core/src/snapshot.rs` (`pack`, `append`, `allowed`, `unpack`, `MAX_FILES`), `apps/mobile/core/src/wallet/backup.rs` (`unpack`, `collect_contracts`), `apps/mobile/core/src/wallet/autobackup.rs` (`Snapshot::take`, `Snapshot::archive`)

The plaintext of a snapshot is a gzip stream ([RFC 1952](https://www.rfc-editor.org/rfc/rfc1952)) of a tar archive. Every entry is a regular file: a reader MUST refuse a link, a directory or anything else. The reference writes GNU tar entries with mode 0600, owner 0 and modification time 0, in the order of the table below with `manifest.json` last, compresses at the zlib default level, and reads one gzip stream of any compressor and tar entries in the GNU or ustar form, with GNU long names. A reader MUST accept the entries in any order, and a writer MAY use any compressor.

| Name | Meaning |
| --- | --- |
| `wallet.sqlite` | The reference wallet's SQLite database, vacuumed. Required. |
| `app.json` | The app's own settings, JSON. Optional. |
| `contacts.json` | The wallet's contacts, JSON. Optional. |
| `contracts-change` | A file of contract state that older releases of the reference kept outside the database. Optional. |
| `contracts/<id>/<file>` | A file of contract state that older releases of the reference kept outside the database. Optional, any number. `<id>` is 64 hexadecimal digits (either case), `<file>` at most 128 bytes and not ending in `.new`. |
| `manifest.json` | The manifest ([The manifest](#the-manifest)). Required, exactly once. |

A reader MUST refuse an entry whose path is none of these, whose path has a component that is not a plain name (an absolute path, `.`, `..`), or that repeats another, and MUST refuse an archive that holds more than 100000 files besides the manifest. A reader MUST bound what it decompresses and what it unpacks in all, and refuse an archive past the bound; the bound is the reader's own. A reader MUST refuse an `app.json` or a `contacts.json` that is not JSON.

**Reference default:** the bound of the unpacked bytes is 16 GiB on the phone and 512 MiB in the browser, and the phone also refuses a `contracts/` file of more than 128 MiB. The database file is a copy of the wallet's, with the large contract states set apart ([Detached states and blobs](#detached-states-and-blobs)), and the other files are copies of the wallet's files of the same names.

### The manifest

**Reference:** `apps/mobile/core/src/snapshot.rs` (`Manifest`, `Entry`, `Detached`, `KIND`, `FORMAT`, `pack`, `unpack`)

`manifest.json` is a JSON object, written as compact JSON in the order below, at most 4 MiB:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `kind` | string | yes | `licash-auto-backup`. |
| `format` | integer | yes | 1. |
| `network` | string | yes | The wallet's network, as in [Keys and identifiers](#keys-and-identifiers). |
| `generation` | integer (`u64`) | yes | The snapshot's generation, the header's. |
| `made_at` | integer (`u64`) | yes | When the snapshot was made, in unix seconds. |
| `files` | object | yes | Each file of the archive but `manifest.json`: its name, to the object below. |
| `detached` | array | yes | The contract states set apart, each an object of [Detached states and blobs](#detached-states-and-blobs). Empty if none. |

An entry of `files` is:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `bytes` | integer (`u64`) | yes | The file's length. |
| `sha256` | string | yes | $`\mathrm{SHA256}`$ of the file, as 64 lowercase hexadecimal digits. |

Unlike every other body of this specification, a reader MUST refuse a manifest, an entry of `files` or a `detached` entry with a field not listed here, and one with a field of another type (a number as a string). A writer MUST NOT add fields: the reference refuses the file. `made_at` is not checked.

**Reference default:** the reference orders `files` by name.

### Detached states and blobs

**Reference:** `apps/mobile/core/src/snapshot.rs` (`Detached`, `Keys::blob_name`, `BLOB`), `apps/mobile/core/src/wallet/autobackup.rs` (`Snapshot::take`, `unpacked`, `DETACH_AT`, `DETACHABLE`, `prepare`), `apps/web/core/src/backups.rs` (`reattached`)

A state is a column of a row of the reference database (the `state` of a row of `contracts` or of `contract_recoveries`, by the row's `id`). A state that is large is set apart from the database: the snapshot's copy of the row has an empty `state`, and the state is a file of its own, a blob: kind 2, generation 0 and writer zeros, its plaintext the raw bytes of the state and its name the blob name of $`\mathrm{SHA256}`$ of those bytes. The same state is the same name in every snapshot and from every install, so a folder keeps it once. The manifest lists it as an object of `detached`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `table` | string | yes | `contracts` or `contract_recoveries`. |
| `id` | string | yes | The row's `id`, in hexadecimal. |
| `sha256` | string | yes | $`\mathrm{SHA256}`$ of the state, as 64 hexadecimal digits. |
| `bytes` | integer (`u64`) | yes | The state's length. |

A reader that puts a state back MUST refuse the snapshot unless the blob named by `sha256` is in the same folder, opens ([The sealed file](#the-sealed-file)), is of kind 2, is `bytes` long and its plaintext hashes to `sha256`, and MUST refuse a `table` other than the two. The reference then sets the `state` of the row of that `id` in that table, and refuses the snapshot if the update does not change exactly one row. A reader that does not run the reference's database can still check the blobs, and cannot put them back.

**Reference default:** a state of 64 KiB (65536 bytes) or more is set apart, and one of more than 64 MiB makes the backup fail, as no file takes more. A blob is written before the snapshot that lists it, so that a snapshot seen in the folder has its blobs unless the sync tool has not delivered them yet, and is not written again if the folder already holds a file of that name and the right length.

### Restoring a folder backup

**Reference:** `apps/mobile/core/src/wallet/autobackup.rs` (`find_backup`, `Wallet::from_backup`, `snapshots`, `unpacked`, `named_blobs`, `read_most`, `Wallet::prepare`, `Record`, `KEEP`, `REFRESH_SECS`), `apps/mobile/core/src/snapshot.rs` (`unpack`), `apps/web/core/src/backups.rs` (`find`, `checked`)

A wallet restores from its seed, its network and a copy of the files of its folder. It lists the regular files of the folder ([Folder keys and names](#folder-keys-and-names)), reads the first 66 bytes of each and keeps those that read as a snapshot of its wallet by step 1 of [The sealed file](#the-sealed-file) with kind 1, as (generation, name, writer). It sorts them newest first by generation, then by name, then by writer, both descending. A file of another wallet, another kind, or of fewer than 66 bytes is ignored. The count of distinct writers is what the reference tells the user, because the newest snapshot need not be the fullest.

It takes the snapshots in that order and the first that passes all of these is the backup. A reader MUST NOT use a part of a snapshot that fails one:

1. The file is at most 67108930 bytes, opens as in [The sealed file](#the-sealed-file), and is of kind 1.
2. The gzip stream and the tar archive read, within the reader's bound, as [The snapshot archive](#the-snapshot-archive) says.
3. The manifest reads as [The manifest](#the-manifest) says, its `kind` is `licash-auto-backup` and its `format` is 1 (a manifest of another is of a newer version of the app), its `network` is the wallet's, and its `generation` is the header's.
4. The files of the archive but the manifest are exactly those `files` lists, with the lengths and digests it gives, and `wallet.sqlite` is among them.
5. Every state of `detached` is in its blob, as [Detached states and blobs](#detached-states-and-blobs) says.

A snapshot that fails is passed over for the next older one, and the reference counts those it passed and tells the user before it restores an older one: a failure may be a file the sync tool has not yet finished delivering, or a backup of a newer version. The reference installs the unpacked files as a new wallet directory, and never over a wallet that exists there. The user is warned against keeping two live copies of a wallet, because both would spend the same notes.

**Reference default:** the reference makes a snapshot when the wallet's rows changed (not the rows it can find again by scanning Bitcoin) or the last one is a day old, writes the blobs it needs and then the snapshot, and keeps its 3 newest snapshots in the folder, deleting an older one of its own after a newer one is complete. It deletes no snapshot of another writer and no blob that a snapshot it keeps, or one of another writer it has read, names, and a blob only if it wrote it. It writes the same files, for the system's own backup, to a directory of its own that holds only its own newest.
