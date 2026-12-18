# Hub backups

This chapter specifies the routes a hub serves to keep backups for wallets, and the format of the sealed objects the reference wallet stores there, so that another hub can serve them and another wallet can write backups the reference wallet restores and restore those it wrote. Read [01-primitives.md](01-primitives.md) for the notation and [04-hub-api.md](04-hub-api.md) for the transport, the problem document and the info document first. The spend that pays for a write is [05-payments.md](05-payments.md)'s. Test vectors for this chapter are in [vectors/17-backups.json](vectors/17-backups.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash-api/src/backups.rs` (module documentation), `apps/hub/src/backups.rs` (`Backups`), `crates/licash-wallet/src/checkpoint.rs` (module documentation)

A hub that keeps backups holds sealed objects for wallets. Every object is exactly 32768 bytes whatever it holds, is written once under an identifier of the wallet's making, is paid for by a spend, and is kept for a time. A hub reads no object: it cannot open one, and it cannot tell one wallet's objects from another's.

What the hub learns from a write: that a spend paid, the object's identifier, the object's bytes (which look random and have one size) and when the write came. The hub records which spends paid and which objects it keeps in separate tables and does not record which spend paid for which object, and a spend carries no account. A hub SHOULD NOT keep a record that links a spend to the object it paid for. No wallet can observe this.

**Reference default:** the reference hub keeps two tables that nothing joins. One holds, for each object kept, its id, its bytes and the time it is forgotten. The other holds, for each spend that paid, the 32-byte id of its proposal, for good: a repeated write is answered from the two (see [Writing an object](#writing-an-object)). It records no link between a spend and an object. The time it forgets an object (the time of the write plus `kept_for_secs`) and the time the ledger records for the spend's release ([05-payments.md](05-payments.md)) both carry the time of the write.

The chapter has two layers. The routes ([Writing an object](#writing-an-object), [Reading an object](#reading-an-object), [Keeping](#keeping)) are the protocol between a hub and any wallet. The object format ([The sealed object](#the-sealed-object) to [Restoring](#restoring)) is a convention of wallets: a hub does not depend on it, and an implementation needs it only to restore a backup another implementation wrote, or to write one the reference wallet restores.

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

The spend is one at this hub, offered and signed as [05-payments.md](05-payments.md) says: the hub releases only a spend it offered. The wallet forms it as a spend of its own notes there paid to itself: one output (the change), the fee being the hub's fee for a spend with one output plus the price, so that the proposal's public fee exceeds what the hub asks for the spend itself by exactly the price. The spend has no lock. The same spend MUST NOT be offered for two objects: the hub accepts each spend once.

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
| 9 | The hub releases the spend ([05-payments.md](05-payments.md)). It refuses the release, or the spend is not one it offered. | 400 `invalid` |
| 10 | The hub cannot serve now (a failure of its own at any step, or a release that failed for a reason of its own). | 503 `unavailable` |

The refusal is a problem document ([04-hub-api.md](04-hub-api.md)): its `code` is the name in the table and its HTTP status is the one in the table. A hub MUST release the spend only once the object is certain to be kept (after steps 6 to 8), and a refused write MUST NOT use the spend: the wallet may offer it again.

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
