# Delivering payments

This chapter specifies how a payment reaches its payee after the hub released it: the hub's inbox, the mailbox on Nostr, the payment note that travels with a payment, and the lock notice feed that tells a payee of a receipt lock it is to accept. A reader needs [01-primitives.md](01-primitives.md) for the notation, [02-notes.md](02-notes.md) for the receipt secret, [04-hub-api.md](04-hub-api.md) for transport and problems, and [05-payments.md](05-payments.md) for the `Payment` object, which this chapter carries and does not define again. It knows Nostr events as NIP-01 defines them, and gift wraps as NIP-59 does. Test vectors for this chapter are in [vectors/15-delivery.json](vectors/15-delivery.json), [vectors/15-delivery-wallet.json](vectors/15-delivery-wallet.json) and [vectors/15-delivery-note.json](vectors/15-delivery-note.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash-api/src/inbox.rs`, `apps/nostr/src/mailbox.rs`, `crates/licash-wallet/src/delivery.rs`, `crates/licash-wallet/src/payment_note.rs`

After the release ([05-payments.md](05-payments.md)) the payer holds a `Payment`. The payee may be offline, and the payer must not learn where the payee is, so the payer cannot hand it over directly. Two channels carry it, and a third (the payer hands the `Payment` over by any means it shares with the payee) needs no specification: the `Payment` is safe to send in the clear, since only an output's owner opens it.

| Channel | Where the payment waits | What the payee needs to find it | What tells the payer it arrived |
| --- | --- | --- | --- |
| Hub inbox | At the hub that released it, for the time the hub states. | The hub's URL. The payee scans the hub's public feed. | The payee acknowledges, and the payer asks the hub for the acknowledgement. |
| Mailbox | On Nostr relays, as a gift wrap, for 12 to 14 days. | The mailbox key and the relays the payee's hubs name. | Nothing: the payer learns only that a relay accepted the wrap. |

The payer asks the hub to keep the payment in the same request that releases it, so that the first channel costs no extra round trip. Which channel carries a payment follows from what the hub answers and what the payee acknowledges:

1. The payer asks the hub to keep the payment (the `keep` field of the release). If the hub answers `kept` true, the payer waits for the payee's acknowledgement.
2. If the hub does not keep the payment, or the payee has not acknowledged it after a wait, the payer mails it to the payee's mailbox, provided the payee's payment code names a mailbox key ([16-codes.md](16-codes.md)) and the hub names relays.
3. If neither is possible, or both failed, the payer hands the `Payment` over.

**Reference default:** the payer waits 3600 seconds for an acknowledgement before it mails a payment the hub keeps, and mails at once a payment the hub did not keep.

What each intermediary learns:

| Party | Learns | Does not learn |
| --- | --- | --- |
| Hub | The spend it released (it knows that already), the `tag`, `key` and `commitment` of `keep`, the sealed note's 528 bytes, the ephemeral key $`A`$ of each kept payment, when a payee takes and acknowledges a payment, the `key` a take uses, and the `ack` a payee sends. | The receipt secret, whose address is paid, the content of a note, and which entries of the public feed belong to one payee. It cannot make an acknowledgement. |
| Relay | That a gift wrap is addressed to a mailbox key, when it arrives (the wrap's own time is up to two days early), its size, the mailbox key of whoever subscribes, and the network addresses of whoever subscribes or sends. | The sender (a one-off key signs each wrap), the content, and the payment's hub. |

## The receipt secret

**Reference:** `crates/licash/src/address.rs` (`Ephemeral::shared`, `ScanKey::shared`), `crates/licash-api/src/inbox.rs` (`tag`, `key`, `ack`, `commitment`), `crates/licash-wallet/src/payment_note.rs` (`key`)

The receipt secret $`\mathit{shared}`$ is the 32-byte value $`\mathrm{TH}(\texttt{"licash/ecdh"}, x(a \cdot B_v))`$ of [02-notes.md](02-notes.md): the payer computes it from the proposal's ephemeral scalar $`a`$ and the payee's scan key $`B_v`$ (`Ephemeral::shared`), and the payee computes the same value as $`x(b_v \cdot A)`$ from its scan secret and the proposal's `eph` field $`A`$ (`ScanKey::shared`). The hub sees $`A`$ and cannot compute $`\mathit{shared}`$. A payee reads $`A`$ from a payment's signed proposal, or from the `ephemeral` of a feed entry.

Every other value of this chapter derives from $`\mathit{shared}`$. Parts are 32 bytes each, so $`\mathrm{TH}`$ is unambiguous here ([01-primitives.md](01-primitives.md)). $`\mathit{id}`$ is the 32-byte proposal id of the payment ([05-payments.md](05-payments.md)).

| Value | Size | Formula | Used for |
| --- | --- | --- | --- |
| `tag` | 4 | The first 4 bytes of $`\mathrm{TH}(\texttt{"licash/inbox/tag"}, \mathit{shared})`$ | How the payee recognizes a feed entry as possibly its own. |
| `key` | 32 | $`\mathrm{TH}(\texttt{"licash/inbox/key"}, \mathit{shared})`$ | What the payee shows the hub to take the payment. |
| `ack` | 32 | $`\mathrm{TH}(\texttt{"licash/inbox/ack"}, \mathit{shared}, \mathit{id})`$ | What the payee tells the hub, and the hub tells the payer, once the payee holds the payment. |
| `commitment` | 32 | $`\mathrm{TH}(\texttt{"licash/inbox/commitment"}, \mathit{ack})`$ | What the hub holds of the `ack`, to check it. |
| note key | 32 | $`\mathrm{TH}(\texttt{"licash/note/key"}, \mathit{shared}, \mathit{id})`$ | The key a payment note is sealed with ([The payment note](#the-payment-note)). |

`tag` and `key` do not depend on $`\mathit{id}`$: a payer MUST use a fresh ephemeral key for each proposal ([02-notes.md](02-notes.md)), which makes them differ between payments. `ack` depends on $`\mathit{id}`$, so an acknowledgement is of one payment.

## The hub inbox

**Reference:** `crates/licash-api/src/inbox.rs` (`Terms`, `Keep`, `Release`, `Released`, `Query`, `Feed`, `Entry`, `Take`, `Kept`, `Taken`, `Receipt`, `Acknowledge`, `Acknowledgment`, `Acknowledged`, `AskAcks`, `Acks`, `MAX_ENTRIES`, `MAX_ASKED`, `NOTE_SEALED`, `FEATURE_NOTE`, `DEFAULT_KEPT_FOR`), `apps/hub/src/inbox.rs` (`Inbox`), `apps/hub/src/lib.rs` (`release`, `inbox_feed`, `inbox_take`, `inbox_ack`, `inbox_acks`, `info`)

A hub that keeps payments serves four routes besides the release, plus two more if it advertises `inbox-batches`. A hub that does not keep payments serves none of them. It answers 404 (the reference wallet takes a 404 without a problem on the original feed as "this hub keeps no payments") and ignores `keep` in a release.

| Route | Body or query | Answer |
| --- | --- | --- |
| `POST /v1/release` | The release of [05-payments.md](05-payments.md) with `keep` | `unlock`, and `kept` |
| `GET /v1/inbox?after={seq}` | Query | `entries`, `more` |
| `GET /v1/inbox/head` | None | Recent entries in binary (`inbox-batches`) |
| `GET /v1/inbox/batches/{number}` | None | A numbered batch in binary (`inbox-batches`) |
| `POST /v1/inbox/take` | `payments` | `payments` |
| `POST /v1/inbox/ack` | `acks` | `acked` |
| `POST /v1/inbox/acks` | `keys` | `acks` |

The inbox routes are public and need no authentication. The keys of [The receipt secret](#the-receipt-secret) authorize taking and acknowledging.

### Terms

A hub that keeps payments says so in its info ([04-hub-api.md](04-hub-api.md)): it lists the feature `note` in `features`, and its `keeping` object holds its terms.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `min_fee_msat` | `u64` | yes | The least public fee `fee` of the spend ([05-payments.md](05-payments.md)) for which the hub keeps its payment. |
| `kept_for_secs` | `i64` | no | How long the hub keeps a payment, from its release. When absent: 126230400 (`DEFAULT_KEPT_FOR`, four years and a day). |

A payer that sees no `keeping` reads `min_fee_msat` as 0 and MAY still ask the hub to keep a payment, as a hub older than the field keeps any payment asked. The feature `note` says that the hub keeps the sealed note of `keep.note` with the payment; a hub that does not list it drops the note.

A payer that wants the hub to keep a payment MUST make the spend's public fee at least `min_fee_msat`: a floor on the fee in all, flat part included, not an amount added to it. A hub keeps no payment whose fee is lower ([Keeping a payment at release](#keeping-a-payment-at-release)). **Reference default:** the reference payer raises the fee of a payment to a payment code to at least `min_fee_msat`, unless its user chose to skip keeping; it then pays only what the hub's fees owe, the hub does not keep the payment, and the payer mails it at once or hands it over.

### Keeping a payment at release

The release of [05-payments.md](05-payments.md) carries an optional field `keep`, an object:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `tag` | `hex(4)` | yes | The `tag` of [The receipt secret](#the-receipt-secret). |
| `key` | `hex(32)` | yes | The `key`. |
| `commitment` | `hex(32)` | yes | The `commitment` of the payment's `ack`. |
| `note` | `hex(528)` | no | The sealed payment note ([The payment note](#the-payment-note)). Sent only to a hub that lists the feature `note`. |

The hub cannot check that `tag`, `key` and `commitment` derive from the receipt secret: it does not know it. It keeps what the payer sent. A hub that keeps payments does this:

1. It decodes the release ([05-payments.md](05-payments.md), checks 1 to 4 of the release), then `keep`. A `keep` that does not decode, whose `tag`, `key` or `commitment` has another width, or whose `note` has another length than 528 bytes, answers `invalid`, and the spend is not released. The payer corrects `keep` and repeats.
2. It releases the spend as [05-payments.md](05-payments.md) says, whatever `keep` holds. A refusal of the release is the answer.
3. It keeps the payment if the spend's public fee is at least `min_fee_msat` and its inbox works. It records the payment's `keyset`, `signed` and `unlock`, its `note` if any, the proposal's ephemeral key $`A`$, and the three fields of `keep`. The answer is then `kept` true.

The unlock is answered whether or not the hub keeps the payment: a fee below `min_fee_msat`, a failure of the hub's inbox, or a hub with no inbox answer the unlock and leave `kept` out. The answer is the one of [05-payments.md](05-payments.md) with the added field:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `kept` | boolean | no | `true` if the hub keeps the payment as asked. Left out when `false`. |

A repeated release of the same proposal answers the same unlock and keeps the payment once: while the hub still holds the payment, the first `keep` stands and a later one with other fields changes nothing, and the answer says `kept` true on the same conditions as for a first release (the fee and the inbox of step 3). A hub that forgot the payment ([How long payments are kept](#how-long-payments-are-kept)) keeps it again on a repeated release, under a new `seq` and with a new retention period, with the `keep` of that release, as long as it still answers that release with the unlock ([05-payments.md](05-payments.md)). A payer retrying a release SHOULD send the same `keep`, note included.

### The feed

`GET /v1/inbox?after={seq}` answers the payments kept after `seq`. `after` is a `u64` and is required; a query that lacks it or does not read answers `invalid`. The answer:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `entries` | array | yes | At most 1000 entries, in increasing `seq`, each with `seq` greater than `after`. |
| `more` | boolean | yes | `true` if the hub keeps more entries after the last one answered. |

Each entry:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `seq` | `u64` | yes | The entry's sequence number. |
| `ephemeral` | `hex(33)` | yes | The proposal's ephemeral key $`A`$, a point. |
| `tag` | `hex(4)` | yes | The `tag` of `keep`. |

The feed is public and asked identically by every payee: it does not tell whom a payment pays. Sequence numbers only grow: a hub MUST give a number above every number it ever gave, also after it forgot payments or lost its storage, so that a payee holding a cursor never misses a payment given an old number again. They need not be consecutive. **Reference default:** a hub starts its numbers, each time it opens its inbox, at the time of day in microseconds or above the highest number it holds, whichever is higher.

A payee reads the feed from its cursor (0 at first) and, per page:

1. It refuses a page that has more than 1000 entries, that has `more` true with no entry, or whose entries do not rise strictly from above `after`. It does not move its cursor then.
2. For each entry it decodes `ephemeral` (a valid non-identity point) and `tag`; an entry that does not decode is passed. It computes `shared = ScanKey::shared(ephemeral)` and `tag` of it; the entry is possibly its own only if the tag is equal.
3. For each such entry it takes the payment ([Taking a payment](#taking-a-payment)).
4. It moves its cursor to the last `seq` of the page, once the takes of the page are done. A take that fails because of the hub (it could not be reached, or answered wrongly) or because the wallet could not store the payment leaves the cursor where it was. An entry whose payment is not the payee's, or does not open, is passed, so that no payer can stall a payee's inbox with one.
5. It asks for the next page while `more` is true. **Reference default:** at most 16 pages in one look.

The tag is 32 bits, so an entry that is not the payee's matches with probability $`2^{-32}`$: the payment's own checks decide ([What a payee does](#what-a-payee-does)).

### Shared inbox batches

**Reference:** `crates/licash-api/src/inbox/batches.rs`, `apps/hub/src/inbox.rs`, `crates/licash-wallet/src/delivery.rs`

A hub naming `inbox-batches` serves two views of the same entries as the feed above. Successful responses have type `application/octet-stream`. Integers are unsigned and big-endian. A reader MUST check the stated length exactly, the count limit, and strictly increasing sequence numbers in `1` through `2^63 - 1`. Invalid responses fail the read. The wallet keeps its place and never retries a failed batch by disclosing its cursor.

| Route | Header in order | Records in increasing sequence order |
| --- | --- | --- |
| `head` | `previous` (8 bytes), `count` (2) | The newest 8 entries or all if fewer. Each is `seq` (8), `ephemeral` (33), `tag` (4). |
| `batches/{number}` | `number` (8), `next` (8), `count` (2) | Up to 1000 entries. Each is `offset` (2), `ephemeral` (33), `tag` (4). |

`previous` is the sequence of the entry immediately preceding the head, or zero when the head contains every retained entry. A nonzero `previous` requires eight entries, all above it. The hub reads the predecessor and the entries in one snapshot.

`number` is decimal in the URL, from 0 through `floor((2^63 - 1) / 1000)`. An invalid number answers `invalid` (400). The returned number MUST equal the requested one. The batch holds every retained entry with `floor(seq / 1000) = number`. Each `offset` is in 0 through 999 and `seq = 1000 * number + offset`. Even for an empty batch, `next` gives the next greater nonempty batch number, or zero if none follows. A reader MUST check the range and strict increase of a nonzero `next`. Gaps can be very large after restarts.

The reference wallet reads the head on each look. If its local cursor is at least `previous`, it can use the head alone. Otherwise it starts with the batch containing the cursor and follows `next` until it reaches the head or the end. It skips records at or below its cursor locally. Matching, taking, acknowledging and saving progress follow the same rules as the original feed. Each look processes at most 16 pages after fetching the head, counting empty batches too. The hub marks the head and the last batch `no-store`. It permits public caching of batches with a successor for an hour. A cached entry that has expired may already be unavailable to take. Extra codes can share closed batches during one collection. Each reads a fresh head so the main wallet sees payments forwarded by extra codes.

An application with exclusive access to a newly generated seed may start the first supporting hub at the head read before the address or seed is exposed. It saves that sequence in the ordinary inbox cursor, which backups already carry. If the read fails, history remains available. A missing cursor, an imported seed, or opening an existing file never establishes that the address is new.

Routine head requests disclose no cursor. Historical reads reveal a range, which may contain very few entries on a quiet hub. Anyone can still measure volume, and the hub sees request timing, network addresses and which payments are taken. Every new entry still costs one ECDH per scan key. A filter of the existing tags alone would require this same work because each tag depends on its entry's ephemeral key.

### Taking a payment

`POST /v1/inbox/take` with:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `payments` | array | yes | At most 100 objects of the next table, in the order the payee wants the answers. |

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `seq` | `u64` | yes | An entry's `seq`. |
| `key` | `hex(32)` | yes | The `key` of the payee's $`\mathit{shared}`$. |

The hub answers, for each object in order, the payment kept at `seq` if its stored `key` is exactly the one given, and `null` otherwise (no payment at `seq`, or another key, or a payment forgotten): the answer does not tell which. The answer is `{"payments": [receipt or null, ...]}` with one element for each object asked. A receipt:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `keyset` | `hex(32)` | yes | As in the `Payment`. |
| `signed` | `hex` | yes | As in the `Payment`. |
| `unlock` | `hex(32)` | yes | As in the `Payment`. |
| `note` | `hex(528)` | no | The sealed note, if the payer sent one. |

The payee forms the `Payment` of [05-payments.md](05-payments.md) from a receipt and the URL it took it at: the receipt has no `hub` field. A payee MUST check that the answer has one element for each asked. The hub does not delete a payment that was taken: it stays until it is forgotten, and anyone who holds the `key` can take it again. Taking is therefore safe to repeat.

| Refusal | Problem |
| --- | --- |
| The body does not decode, a `key` is not 32 bytes, or more than 100 objects | `invalid` |
| The inbox cannot answer now | `unavailable` |

**Reference default:** the reference payee takes each payment in a request of its own, on a connection of its own, up to 4 at a time, so that the hub cannot link the payments of one payee by their requests.

### Acknowledging

A payee tells the payer that it holds a payment by giving the hub the payment's `ack` under the payment's `key`. `POST /v1/inbox/ack`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `acks` | array | yes | At most 100 objects of `key` (`hex(32)`) and `ack` (`hex(32)`). |

For each object in order, the hub looks for the payments kept under `key` whose stored `commitment` equals $`\mathrm{TH}(\texttt{"licash/inbox/commitment"}, \mathit{ack})`$. If there is one, it stores the `ack` with it and the answer for the object is `true`; otherwise `false`. The answer is `{"acked": [bool, ...]}`, one boolean for each object, in order. Repeating an acknowledgement stores the same value and answers `true` again. The hub cannot make an `ack`, and learns one only when a payee sends it.

| Refusal | Problem |
| --- | --- |
| The body does not decode, a `key` or `ack` is not 32 bytes, or more than 100 objects | `invalid` |
| The inbox cannot answer now | `unavailable` |

A payee MUST acknowledge a payment only after it holds it: its checks passed and it recorded the notes, or it recorded them before ([What a payee does](#what-a-payee-does)). It computes the `ack` from the payment's own proposal: $`\mathit{shared}`$ of the proposal's `eph` and the proposal id, and not from the feed entry it found it by. It sends the `key` of the entry it took the payment by. A payment that the payee passes (it pays less than the payee collects, or does not open) is not acknowledged.

### Asking for acknowledgements

A payer asks `POST /v1/inbox/acks` with `{"keys": [hex(32), ...]}`, at most 100 `key`s, each the `key` of a payment it asked the hub to keep. The answer is `{"acks": [hex(32) or null, ...]}`: for each `key` in order, the `ack` of the lowest-numbered payment kept under that `key` that has been acknowledged, or `null` if none. The refusals are those of acknowledging (`invalid`, `unavailable`).

The payer MUST compare the `ack` it receives with the one it derived, and counts the payment delivered only if they are equal; a different `ack` is not an acknowledgement. It MUST check that the answer has one element for each `key`. **Reference default:** the reference payer asks for one payment at a time, each in a request of its own, so that the hub cannot link a payer's payments.

### How long payments are kept

A hub keeps a payment for at least `kept_for_secs` from the release that kept it. A payee finds a payment in the feed until the hub forgets it, and the hub may keep it longer. **Reference default:** a hub forgets the payments older than `kept_for_secs` at the moment it keeps another one, and serves older ones until then; its operator sets `kept_for_secs`.

A payer whose payment was neither acknowledged nor mailed within `kept_for_secs` of its release stops waiting. **Reference default:** the reference payer then gives the payment up as undelivered and leaves the `Payment` to be handed over. The payment itself is not lost: the notes are issued, and the payer can mail the `Payment`, hand it over, or repeat the release with `keep` ([Keeping a payment at release](#keeping-a-payment-at-release)).

### Problems

| Code | Status | Where |
| --- | --- | --- |
| `invalid` | 400 | A `keep` or a body of an inbox route that does not decode or has a field of the wrong width, more than 100 objects in a take, an acknowledgement or a question of acknowledgements, a feed query without `after`, a `note` of another size than 528 bytes. |
| `unavailable` | 503 | The hub's inbox failed, or the hub is too busy ([04-hub-api.md](04-hub-api.md)). At the release, a failure of the inbox leaves `kept` out and the release is answered. |

Every other problem of a release is [05-payments.md](05-payments.md)'s. The inbox routes answer no other code: a `seq` or `key` that matches nothing is a `null` in the answer, not a problem.

## The mailbox on Nostr

**Reference:** `apps/nostr/src/mailbox.rs`, `apps/nostr/src/mailbox/envelope.rs` (`wrap`, `open`, `filter`, `upcoming`, `Paging`, `PAYMENT`, `DROP`, `KEEP`, `POW`, `MAX_WRAP`, `MAX_MAIL`, `MAX_PAGES`, `LOOKED_BACK`), `apps/nostr/src/mailbox/relays.rs` (`send`, `Mailbox`), `apps/nostr/src/relays.rs` (`client`), `apps/nostr/src/wallet.rs` (`mail`, `collect`, `take`, `hub_relays`), `crates/licash-api/src/lib.rs` (`Info::relays`, `Info::mailbox_relays`, `MAX_RELAYS`), `crates/licash-api/src/host.rs` (`remote_relay`), `crates/licash-wallet/src/code.rs` (`CodeKeys::from_seed`, `LicashCode`)

The mailbox is a Nostr key of the payee. A payer sends the `Payment` to it as a gift wrap: a rumor of kind 8338 holding the payment, sealed (kind 13) by a one-off key of the payer's and gift wrapped (kind 1059) to the mailbox key, with NIP-44 version 2 for the encryption of both layers. A relay sees that something is addressed to the mailbox key and nothing else about it.

### Which NIPs apply

An implementer follows these and no other.

- NIP-01 for events (the id, the BIP340 signature), filters and the `OK` answer of a relay.
- NIP-44 version 2 for both encryptions, with both forms of its length prefix ([The seal and the gift wrap](#the-seal-and-the-gift-wrap)).
- NIP-59 for the rumor, the seal and the gift wrap, as the next sections fix them: the rumor is unsigned and carries the true time, the seal (kind 13, no tags) is signed by the sender's key, the wrap (kind 1059) by a fresh key, the times of both are early by a random time, and the wrap has a `p` tag. Where NIP-59 leaves a choice open, this chapter makes it: the rumor kinds 8338 and 8339, an empty `tags` for the rumor, and the `expiration` and `nonce` tags of the wrap.
- NIP-40 for the `expiration` tag, NIP-13 for the `nonce` tag, and NIP-42 for authenticating to a relay that asks.
- Not NIP-17: no kind 14 or 15 rumor, no kind 10050 list of relays (the relays come from the hubs' info, [The mailbox key and the relays](#the-mailbox-key-and-the-relays)), and no `p` or `subject` tag on the rumor. A NIP-17 client does not read these wraps, and a Licash mailbox reads nothing a NIP-17 client sends.

### The mailbox key and the relays

The mailbox key is a Nostr x-only public key, the BIP340 public key of a 32-byte secret that only the payee holds. **Reference default:** the reference wallet's secret is $`\mathrm{TH}(\texttt{"licash/mailbox"}, \mathit{seed})`$, with $`\mathit{seed}`$ the wallet's 32-byte seed ([02-notes.md](02-notes.md)); a wallet MAY use any secret, as only its public key is observable. A payer learns the key from the payee's payment code, which carries it as the mailbox record ([16-codes.md](16-codes.md)). The reference wallet writes the record only when at least one of the code's hubs names relays it may reach, since no payer could mail otherwise.

The relays are not in the code: they are those the hubs name. A hub lists them in `relays` of its info ([04-hub-api.md](04-hub-api.md)). A wallet reads at most the first 8 URLs of a hub's list (`MAX_RELAYS`) and of these only the ones it may reach, which `remote_relay` decides:

| URL | Reached |
| --- | --- |
| `wss://` of a public host | yes |
| `wss://` or `ws://` of an onion service (a host ending in `.onion`) | yes |
| `ws://` of any other host, or any other scheme | no |
| A URL with a user name or a password | no |
| A host that is not public (an address of this machine or of a private network, `localhost`, or a name that only a local network resolves) | no |

On regtest a wallet reaches any relay the hub names. A wallet that has neither Tor nor a SOCKS5 proxy cannot reach the relays that are onion services: the reference wallet skips them, and fails to send or to look if none is left.

- The payer sends to the relays of the hub the payment was made at.
- The payee looks at the relays of every hub it trusts, each once, in the order of its hubs.

A payee therefore receives a mailed payment only if the hub the payer used names a relay that the payee's own hubs name too, which is the case when the payer pays at a hub named in the payee's code.

### The rumor

The rumor is a Nostr event without a signature (NIP-59): `id`, `pubkey`, `created_at`, `kind`, `tags` and `content`.

| Field | Value |
| --- | --- |
| `pubkey` | The public key of the sealer: a fresh random key of the payer, used for this one payment and no other. |
| `created_at` | The payer's clock when it wraps the payment, in seconds. This is the true send time, hidden from relays. |
| `kind` | 8338 (`PAYMENT`). |
| `tags` | The empty array. |
| `content` | The JSON text of the `Payment` ([05-payments.md](05-payments.md)): the object with `hub`, `keyset`, `signed`, `unlock` and, if the payer has one, `note`. It is a string, not a nested object. |
| `id` | The NIP-01 id of the event, as a signed event has it. |

A reader takes the rumor's `created_at` as the time the payer says it sent the payment, and uses it only to order what it reads, oldest first, with the wrap's id as the tie.

### The seal and the gift wrap

The seal is a signed event:

| Field | Value |
| --- | --- |
| `pubkey` | The sealer's public key. |
| `kind` | 13. |
| `tags` | The empty array. |
| `created_at` | The clock of the payer's Nostr library, minus a random number of seconds, uniform from 0 to 172799. |
| `content` | The NIP-44 version 2 encryption (its base64 text) of the rumor's JSON (an event object with `id`, `pubkey`, `created_at`, `kind`, `tags` and `content`, and no `sig`), from the sealer's secret to the mailbox key. |
| `id`, `sig` | NIP-01 and BIP340, by the sealer's key. |

The gift wrap is a signed event:

| Field | Value |
| --- | --- |
| `pubkey` | A fresh random key, not the sealer's. It is never used again. |
| `kind` | 1059. |
| `created_at` | The payer's clock minus a random number of seconds from 0 to 172799 (the random 64-bit number modulo 172800). |
| `tags` | In this order: `["p", mailbox key in hex]`, `["expiration", created_at + 1209600 in decimal]` (NIP-40, 14 days after the wrap's own `created_at`), and `["nonce", n in decimal, "12"]` (NIP-13). |
| `content` | The NIP-44 version 2 encryption (its base64 text) of the seal's JSON, from the wrap key's secret to the mailbox key. |
| `id`, `sig` | NIP-01 and BIP340, by the wrap key. |

The proof of work (NIP-13) is over the wrap's `id`: the SHA-256 NIP-01 gives of the whole event, `pubkey`, `created_at`, `kind`, `tags` (the nonce tag included) and `content`, so the nonce tag, with the target `"12"` in its third element, is committed to by the `id`. The payer fixes everything else, then tries $`n = 1, 2, 3`$ and so on in the nonce tag until the `id`, read as 32 bytes, has at least 12 leading zero bits (`POW`), then signs. Relays MAY ask for it to price junk; a payee does not check it.

Because the wrap's time is up to two days early, a wrap expires 12 to 14 days after the payer sent it. A payee that did not look in that time may have lost the payment.

NIP-44 version 2 takes a plaintext of 1 to $`2^{32} - 1`$ bytes. It writes the length of a plaintext below 65536 bytes as a 2-byte big-endian prefix, and that of a plaintext of 65536 bytes or more as a 6-byte prefix: the bytes `0x00 0x00`, then the length as a 4-byte big-endian integer. The longer form was added to NIP-44 after it was first published, and an implementation written before that refuses a plaintext of 65536 bytes or more. A wrap has two plaintexts: the rumor's JSON (the plaintext of the seal) and the seal's JSON (the plaintext of the wrap), the second being the larger. A reader MUST read both forms of the prefix, in a wrap of any size it takes. A sender SHOULD keep both plaintexts at most 65535 bytes, so that an older implementation reads the wrap too. The seal's JSON is 343 bytes of fields (with a `created_at` of 10 digits) and the base64 text of the NIP-44 payload of the rumor, whose bytes are 67 more than the padded rumor, so it is at most 65535 bytes exactly when the rumor's JSON is at most 40960 bytes (NIP-44 pads a plaintext of 32769 to 65536 bytes up to a multiple of 8192). **Reference default:** the reference payer wraps a payment of any size, in the 6-byte form where it is that long. Relays commonly take events of at most 64 KiB of JSON (`COMMON_MAX_EVENT`): a payer that wraps a larger payment sends it all the same, and tells its user that it is too large to mail if no relay took it.

### Sending

A payer sends the wrap to each relay it reaches, and succeeds when at least one relay accepts it (an `OK` true). It authenticates to a relay that asks (NIP-42) with the sealer's key. It fails when none accepts, and the reference then tries again later: **Reference default:** after 1 minute, then doubling, at most 1 hour between tries.

A payer MAY send a payment again: it wraps the same `Payment` anew, with new keys, times and nonce, and a payee takes a payment once, by its proposal id. The reference payer stops once a relay accepted the wrap, as it cannot know more.

### Relay filters

A payee subscribes to each relay with NIP-01 filters, authenticating with the mailbox key where a relay asks (NIP-42), as relays may serve gift wraps to their addressee only:

| Purpose | Filter |
| --- | --- |
| All mail, newest first | `{"kinds": [1059], "#p": [mailbox key in hex], "limit": 500}` |
| Older mail | The same with `"until": t` added, $`t`$ the `created_at` of the oldest wrap of the page before (the second included, as several wraps may share it), or one second less if the payee had read every wrap of that page already. |
| New mail pushed from now on | `{"kinds": [1059], "#p": [mailbox key in hex], "limit": 0}`, kept subscribed. |

No `since` is used, as wrap times are random.

**Reference default:** a look pages back through a relay while it answers full pages (500 wraps), until a short page, until the wraps are older than 16 days (14 days of expiry and the 2 days of random time), or until 64 pages or half the time given to the relay have passed. A page of which no wrap is new steps to the second before its oldest, and the relay is then counted as not read through. A look takes at most 64 MiB of wraps from all its relays together and 500 pushed between looks, and asks the relays for all mail again every 30 seconds. A payee does not reopen a wrap it dealt with.

### What a payee checks on a wrap

A payee opens a wrap with these checks, in this order; the first that fails drops the wrap, and nothing is answered to anyone:

1. The event's `kind` is 1059.
2. Its `content` is at most 524288 bytes (`MAX_WRAP`). A client library MAY drop larger events as they arrive from a relay.
3. It is not expired: it has no `expiration` tag, or the tag's time is not before now.
4. The `id` is the NIP-01 id of the event and the signature verifies under `pubkey`.
5. The `content` decrypts with the mailbox secret and the wrap's `pubkey` (NIP-44) to the JSON of an event.
6. That event is of kind 13, has no tags, and its `id` and signature verify.
7. Its `content` decrypts with the mailbox secret and the seal's `pubkey` to the JSON of a rumor, whose `id`, when present, is its NIP-01 id.
8. The rumor's `pubkey` equals the seal's `pubkey`.
9. The rumor's `kind` is 8338.
10. The rumor's `content` reads as a `Payment` ([05-payments.md](05-payments.md)). A wrap whose content does not is passed as "not a payment" and not read again.

The payee does not check the wrap's proof of work, its `p` tag, any `created_at`, or who the sealer is: the payment proves itself ([What a payee does](#what-a-payee-does)).

### Acknowledgements and limits

The mailbox has no acknowledgement. A payee that took a mailed payment tells nobody, and the hub's inbox is not told either: only a payment taken from the inbox is acknowledged. A payee that takes at the inbox a payment it already took from the mailbox acknowledges it all the same ([What a payee does](#what-a-payee-does)).

| Limit | Value |
| --- | --- |
| A wrap's `content`, to be opened | 524288 bytes |
| Wraps asked of a relay at once | 500 |
| Gift wrap proof of work | 12 leading zero bits |
| Expiry | 14 days after the wrap's `created_at` |
| Random time of a wrap or a seal | 0 to 172799 seconds before the real time |

### Drops

A bearer note can be left for whoever holds a one-off key, in the same envelope: the rumor has kind 8339 (`DROP`) and the bearer note's text as `content` ([16-codes.md](16-codes.md)), the wrap is addressed to the one-off key's public key, and a reader opens only kind 8339 as a drop and only kind 8338 as a payment. The seal, the wrap, the tags, the proof of work and the expiry are the same. A drop is read with `{"kinds": [1059], "#p": [key in hex], "limit": 16}` and never paged. Relays keep a drop at least 12 days (`DROP_KEPT`): a drop not found after that has expired.

## The lock notice feed

**Reference:** `crates/licash-api/src/notices.rs` (`Notice`, `Entry`, `Page`, `Query`, `Posted`, `PATH`, `SEALED`, `MAX_ENTRIES`, `feed`), `crates/licash-hub/src/notices.rs` (`Hub::post_notice`, `Hub::lock_notices`), `apps/hub/src/lib.rs` (`notice_post`, `notice_feed`), `crates/licash-wallet/src/locks/receipts/delivery.rs` (`seal_receipt`, `mail_receipt`, `collect_receipts`, `open`), `crates/licash-wallet/src/locks/receipts/app.rs` (`Offer`)

A point lock or a signature lock of a signed receipt ([06-locks.md](06-locks.md#signed-receipts)) is not a payment the payee can take: the lock holds a point or a key and a commitment that hide the order, the payer has nothing to release, and the inbox of this chapter carries only released payments. The payee needs the order, the offer of [16-codes.md](16-codes.md#signed-receipts), and the id of the lock. The payer can hand both over by any means. A hub that admits such locks also keeps a public feed of notices, so that the payer's wallet delivers them to a payee that it cannot reach and the hub cannot tell who the payee is.

| Route | Body or query | Answer |
| --- | --- | --- |
| `POST /v1/lock/notices` | A notice | `{}` |
| `GET /v1/lock/notices?after={seq}` | Query | `entries` |

Both routes are public and need no authentication, like the inbox's. A hub keeps a notice only of a point lock or a signature lock it admitted, so that a hub that admits neither has an empty feed. A payee that was offline while a lock was settled or expired may find no notice of it: it needs none, for the lock is no more payable.

### The notice

A notice is a JSON object:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `id` | `hex(32)` | yes | The proposal id of the lock it is of. |
| `ephemeral` | `hex(33)` | yes | A fresh compressed point $`E`$, used for this notice only. |
| `sealed` | `hex(1536)` | yes | The sealed message ([Sealing](#sealing-a-notice)). |
| `signature` | `hex(64)` | yes | The payer's BIP340 signature, by the owner key of the lock's first input, over the digest below. |

The digest is $`\mathrm{TH}(\texttt{"licash/lock-notice/v1"}, \mathrm{BE64}(32), \mathit{id}, E, \mathrm{BE64}(1536), \mathit{sealed})`$, with $`E`$ as 33 bytes and the two lengths the byte lengths of the two fields they come before. A notice names no recipient: only its lock, a fresh key and a message of one size.

### What the hub checks

The hub makes these checks, in this order, and answers a problem ([04-hub-api.md](04-hub-api.md#problems)) of the code shown:

| # | Check | Code |
| --- | --- | --- |
| 1 | The body decodes, `id` is 32 bytes and `sealed` is exactly 1536 bytes. | `invalid` |
| 2 | `ephemeral` has the prefix `0x02` or `0x03` and is a point of the curve (so not the identity). | `invalid` |
| 3 | The id is a lock of the hub's. | `unknown_lock` (404) |
| 4 | The lock is a point lock or a signature lock. | `invalid` |
| 5 | `ephemeral` is not the lock's proposal's own ephemeral key. | `invalid` |
| 6 | `signature` verifies under the owner key $`P`$ of the first input of the lock's proposal over the digest. | `invalid` |
| 7 | If the lock has a notice already: the same `ephemeral` and `sealed` is answered `{}` and keeps nothing; any other is refused. | none, `taken` |
| 8 | The lock is not settled. | `settled` |
| 9 | The hub's tip is below the lock's expiry height. | `lock_expired` |
| 10 | No other notice of the feed has this `ephemeral`. | `invalid` |

The hub keeps the notice under the next sequence number. A kept notice is never changed, and a lock has at most one while its notice is kept. Each time the hub keeps a notice it deletes the notices of at most 64 locks that are settled, on either branch, or expired at depth (the tip is at or above the lock's expiry height plus its depth), the oldest first. The notice of such a lock is deleted whatever the sequence number it was kept under, and a later notice of the same lock is refused by checks 8 and 9. The hub reads nothing of `sealed` and keeps no recipient, key or address of one.

### The feed

`GET /v1/lock/notices?after={seq}`: `after` is a `u64` and is required, and a query that lacks it or does not read answers `invalid`. The answer is `{"entries": [...]}`, the notices kept after `seq` in the order kept, at most 32 (`MAX_ENTRIES`), each `{"seq": u64, "notice": notice}`. The sequence numbers only grow and are never reused, so a deleted notice leaves a gap and a cursor on it reads on. A page of fewer than 32 holds the last notice kept; the next page is read from the last `seq`. An `after` that is not a number the hub keeps (above $`2^{63} - 1`$) answers no entries. The path does not collide with a lock's state, `GET /v1/lock/{id}`: an id is 64 hexadecimal digits.

### Sealing a notice

The payer seals the offer text ([16-codes.md](16-codes.md#signed-receipts), at most 1,518 bytes) for the order's recipient. Let $`a`$ be a fresh ephemeral scalar, $`E`$ its public key, $`B_v`$ the scan key of the recipient, and $`\mathit{shared} = \mathrm{TH}(\texttt{"licash/ecdh"}, x(a \cdot B_v))`$ the receipt secret as [The receipt secret](#the-receipt-secret) computes it, with this $`E`$ and not the lock's. The sealed bytes are the ChaCha20-Poly1305 AEAD (RFC 8439) of 1,520 bytes of plaintext:

| Parameter | Value |
| --- | --- |
| Key | $`\mathrm{TH}(\texttt{"licash/receipt-notice/v1"}, \mathit{shared}, \mathit{id}, E)`$, 32 bytes. |
| Nonce | 12 zero bytes. The key depends on $`E`$, which a notice uses once. |
| Associated data | None. |

| Plaintext field | Size | Value |
| --- | --- | --- |
| `length` | 2 | `u16` big-endian: the text's length in bytes. |
| `text` | `length` | The offer's text, UTF-8. |
| padding | $`1518 - \mathit{length}`$ | Zero bytes. |

The ciphertext is 1,520 bytes and the Poly1305 tag 16: 1,536 (`SEALED`). The size is fixed for good: a hub refuses another, so that none tells by its size what it says, and an offer whose text is above 1,518 bytes is not sent as a notice. A payer MUST NOT post a notice for another lock than the offer's (the offer's `id` is the notice's), nor any for a lock with no order to deliver.

### What a payer does

**Reference default:** the payer's wallet records the notice with the lock before it sends the lock, so that a lost answer loses neither. It posts the notice when the lock is sent, and again, until the hub answers, each time it follows the lock while it is still locked. A payer that cannot post one, or whose payee finds none, hands the offer's text over itself: the lock is still paid if the payee accepts it, and refunded when it expires if not.

### What a payee does

The payee reads the feed of each hub it trusts, from a cursor it keeps for the hub (the last `seq` it read, 0 at first). **Reference default:** it reads at most four pages a time. It MUST refuse a page of more than 32 entries, and an entry whose `seq` is not above the cursor or above $`2^{63} - 1`$: a hub that does that is unavailable, and the cursor stays. For each entry it opens the notice, which succeeds only for a payee whose scan key the payer sealed to:

1. $`\mathit{shared} = \mathrm{TH}(\texttt{"licash/ecdh"}, x(b_v \cdot E))`$ from its scan secret, $`E`$ the notice's `ephemeral`.
2. The AEAD opens under the key above, with the notice's `id` and $`E`$.
3. `length` is at most 1,518, and `text` is UTF-8 and an offer ([16-codes.md](16-codes.md#signed-receipts)) whose `id` is the notice's.
4. The offer is of the hub whose feed it read, and the order's recipient is the payee's own address. The hub is the one the payee knows at the offer's `url`, at any URL it knows it by, or, where it knows none at that `url`, the one of the order's keyset: the payer may know the hub by another URL. The payee asks only the hub it trusts, at its own URL, and never the offer's. Before it passes an entry whose keyset it does not know, it asks the hub for its keysets again; if that fails the cursor stays.

An entry that fails a step is not for the payee and is passed: it is no error and the payee tells nothing of it. A kept offer is the payee's to inspect and to accept ([06-locks.md](06-locks.md#signed-receipts)). The cursor moves past every entry read, whether or not it opened, and is stored with the offers in one step.

### What it shows and what it does not

| Party | Learns | Does not learn |
| --- | --- | --- |
| Hub | That the payer of a lock (the owner of its first input, whom it knows) posted a notice for it, and when. The `ephemeral` key and the 1,536 bytes. The address and time of whoever reads the feed, and the cursor they ask from. | Whom the notice is for: no key or address of the payee is in it, the feed answers every reader the same, and the `ephemeral` is unrelated to the lock's own (check 5). The order or the offer, which are sealed. Whether the notice says anything more than another does: they are of one size. |
| Reader of the feed | Every notice of the hub, and so which locks have one. | The same as the hub does not learn, and which payee opens which. |
| Payee | The offer, its payer's order, its lock's id. | Who paid: the payer is not named (the owner key of the first input signs the notice, and is no address). |
| Relay | Nothing: the feed is the hub's alone. | |

What the feed does not hide:

- A notice is kept until its lock is settled or expired at depth and a later notice is kept, so a scan key that leaks later opens every notice sealed to it that is still kept: there is no forward secrecy, and the exposure ends only when the hub deletes the notice.
- A hub that withholds, delays or refuses to keep a notice cannot read it or stop an offer handed over by hand, but it can make a payee miss a notice before the lock expires. Every reader of the feed learns which locks have a notice, and so which payments carry an offer: not whom for.
- A reader of the feed pays one trial decryption of every notice, an ECDH and an AEAD. It cannot ask the hub for only its own notices without telling the hub which they are: the feed is read whole, and the cursor a payee asks from tells when it last read.
- The time a notice is posted tells the hub when the payer sent the payment, and a reader that reads right after tells it when the payee looked. The sizes tell nothing, and the signature of the notice shows only the payer's one-time owner key.
- The offer sealed in a notice carries the order in the clear for the payee: its recipient's address, amount, expiry and a description of at most 160 bytes. Whoever the payee shows it to reads them. A signature the payee reveals later, on Bitcoin or at a hub ([06-locks.md](06-locks.md#signed-receipts)), is of no use to a party that holds no order: it ties to nothing.

## The payment note

**Reference:** `crates/licash-wallet/src/payment_note.rs` (`PaymentNote`, `note_text`, `seal`, `open`, `proof`, `MAX_NOTE`, `PLAIN`, `MAX_CODE`), `crates/licash-api/src/inbox.rs` (`NOTE_SEALED`, `Keep::note`, `FEATURE_NOTE`), `crates/licash-wallet/src/delivery.rs` (`keep`), `crates/licash-wallet/src/lib.rs` (`send_once`, `Wallet::payment`)

A payment note is a short text from the payer to the payee, and may carry the payer's own payment code so that the payee knows who paid and may pay back. It is sealed under the receipt secret, so that the hub and the relays read nothing of it, and every note is sealed to the same size, so that they cannot tell whether it says anything: a payer sends a sealed note, an empty one too, with each payment to a payment code.

### The plaintext

A note is a fixed 512 bytes before sealing:

| Field | Offset | Size | Value |
| --- | --- | --- | --- |
| `format` | 0 | 1 | `0x01`. A reader treats another value as a note that says nothing. |
| `text_len` | 1 | 1 | `u8`, the text's length in bytes, from 0 to 200. |
| `text` | 2 | 200 | The text in UTF-8, then zero bytes. |
| `code_len` | 202 | 2 | `u16`, big-endian: the length of the payer's code in bytes, 0 for none. |
| `code` | 204 | 276 | The payer's code ([16-codes.md](16-codes.md)): the bytes of a Licash code before bech32 (the network's tag byte, the 99-byte address and the records), then zero bytes. At most 276 bytes: a payer MUST refuse to seal a longer code rather than cut it. |
| `proof` | 480 | 32 | The tag proving the code, or 32 zero bytes when there is no code. |

Total: 512 bytes. A writer MUST fill every unused byte with zero.

The text of a note is its words, one space apart. The rule of the text, the same on writing and on reading, is this function of a text: split it at its white space (Unicode `White_Space`), join the pieces with one `0x20`, and accept the result only if it is 1 to 200 bytes of UTF-8 and has no control character (Unicode `Cc`) and none of U+061C, U+200E, U+200F, U+202A to U+202E and U+2066 to U+2069, which reorder the text around them. No other character is refused, the zero-width ones included.

- A payer writes the result, and refuses a text that is not accepted rather than cutting it. A text of only white space is no text, and a payer MAY send a note without text.
- A payee reads the result of the same function for the bytes of `text`, and keeps it as the text. A text that is not accepted (empty, past 200 bytes, not UTF-8, or holding a refused character) is dropped whole, not cleaned. Runs of white space in a text it reads are collapsed, not refused.

A payment code that carries a reference sets the note's text to it ([16-codes.md](16-codes.md)).

### The proof of the payer's code

A code in a note is proved the payer's by a tag that only the wallets of the code's address and of the payee can make. Let $`P`$ be the address of the code (the payer's), $`Q`$ the payee's address (99 bytes each, $`B_s \mathbin{\Vert} B_v \mathbin{\Vert} B_h`$), $`b_P`$ the scan secret of $`P`$, $`B_Q`$ the scan key of $`Q`$, and $`\mathit{plain}`$ the 512 bytes with the proof left out. Then:

| Value | Formula |
| --- | --- |
| `dh` | $`\mathrm{TH}(\texttt{"licash/ecdh"}, x(b_P \cdot B_Q))`$, as in [02-notes.md](02-notes.md): the payee computes the same value from its own scan secret and the code's scan key. |
| `secret` | $`\mathrm{TH}(\texttt{"licash/note/dh"}, \mathit{dh}, P, Q)`$ |
| `proof` | $`\mathrm{TH}(\texttt{"licash/note/from"}, \mathit{secret}, \mathit{id}, \mathit{plain}[0..480])`$ |

$`\mathit{id}`$ is the 32-byte proposal id. The payee could make the proof itself, so it convinces no one else that the payer paid. The payer MUST put in a note only a code of its own wallet.

### Sealing

The sealed bytes are the ChaCha20-Poly1305 AEAD (RFC 8439) of the 512 plaintext bytes:

| Parameter | Value |
| --- | --- |
| Key | The note key of [The receipt secret](#the-receipt-secret): $`\mathrm{TH}(\texttt{"licash/note/key"}, \mathit{shared}, \mathit{id})`$, 32 bytes. |
| Nonce | 12 zero bytes. The key is used for one note only, as it depends on the proposal id. |
| Associated data | The proposal id, 32 bytes. |

| Field | Size | Value |
| --- | --- | --- |
| `ciphertext` | 512 | The encryption of the plaintext. |
| `tag` | 16 | The Poly1305 tag. |

Total: 528 bytes (`NOTE_SEALED`). The size is fixed for good: a hub refuses another size ([Keeping a payment at release](#keeping-a-payment-at-release)), and a payer retrying sends the same bytes.

### Where it travels

A sealed note is the `note` field of the `Payment` ([05-payments.md](05-payments.md)), `hex(528)`, and so it travels wherever the `Payment` goes: in the mailbox (the rumor's `content` holds it), and when the payer hands the `Payment` over. In addition, a payer sends it as `keep.note` of the release, only to a hub that lists the feature `note`, and the hub gives it back as the `note` of the receipt it answers to a take. A payer that asks a hub without the feature to keep a payment leaves the note out of `keep`, and the payee gets it by the mailbox or by hand; the reference payer refuses to pay at all, before anything is paid, with a note that says something at a hub that lists no `note`, since the payee could take the payment there without it.

### What a payee checks and shows

A payee opens a note with the receipt secret of the payment, in this order, and ignores a note that fails a step (the payment stands without it, and the note is never an error):

1. The sealed note is 528 bytes.
2. It decrypts and authenticates under the key and the associated data above.
3. The plaintext is 512 bytes and `format` is `0x01`.
4. The text: `text_len` is at most 200, the bytes are valid UTF-8 and not empty, and the rule of the text above accepts them (the text kept is that function's result); a text that fails is left out, and the code is still read. The bytes after the text and after the code are not checked to be zero.
5. The code: `code_len` is from 1 to 276, the bytes read as a code ([16-codes.md](16-codes.md)) of the payee's network, and the proof equals the one the payee computes, compared over the 32 bytes without stopping at the first difference. A code that fails is left out, and the text is still kept.

A note with neither a text nor a proven code says nothing, and is not kept. A payee keeps what a note says once, for the payment's id, even if it takes the same payment again.

A note's text is a peer's text. The rule of the text refuses the control characters and the characters that reorder text, but not U+200B to U+200D, U+2060 to U+2064 and U+FEFF, which [04-hub-api.md](04-hub-api.md#showing-a-peers-message) also has a client replace. A payee SHOULD show the text as that section says to show a peer's message, which replaces those characters when it is shown, and a payer MAY write them.

## What a payee does

**Reference:** `crates/licash-wallet/src/lib.rs` (`Wallet::collect`, `Wallet::receive`, `Wallet::keep`, `open_payment`), `crates/licash-wallet/src/delivery.rs` (`Wallet::collect_inbox`, `Wallet::due`, `Wallet::mailed`, `Delivery`, `ACK_WITHIN`), `apps/nostr/src/wallet.rs` (`take`)

A payee that holds a `Payment`, from the inbox, the mailbox or by hand, makes the checks of [05-payments.md](05-payments.md) ("What the payee checks") and keeps the notes it is paid. How the outcomes sort for a payee looking at a channel:

| Outcome | A payment from the inbox | A payment from the mailbox |
| --- | --- | --- |
| Taken | The payee acknowledges it. | Done: the wrap is not opened again. |
| Already taken (its proposal id is known) | The payee acknowledges it again. | Done. |
| Not the payee's, or does not open | Passed, and the cursor moves past the entry. | A payment whose `hub` is a hub the payee trusts but whose keyset is not known to the payee: done and not read again. Any other failure (a hub not trusted, a payment that pays the payee nothing, one that does not open): not done, so looked at again at the next look, and reported once. |
| Pays less than the payee collects | Passed, neither taken nor acknowledged. | Passed, done. |

The payee finds the hub of a payment by its `keyset` among the hubs it trusts ([05-payments.md](05-payments.md)); a mailed payment's `hub` field only decides which failure is reported when the keyset is unknown. **Reference default:** the least payment a payee collects is a number the user sets (0 until then). For a payment from the inbox whose keyset the payee does not know, the payee reads the hub's info once more (once for the takes of a page) before it decides; for a mailed payment it does not, so a mailed payment under a keyset added by a hub since the payee last read its info is done and not read again.

When each side considers a payment delivered:

| Side | Delivered when |
| --- | --- |
| Payee | The notes of the payment are recorded in its store, after the checks of [05-payments.md](05-payments.md). |
| Payer, by the inbox | The hub's answer to the question of acknowledgements holds the `ack` the payer derived. |
| Payer, by the mailbox | At least one relay accepted the wrap. This is the reference payer's end of mailing: it is weaker than the first, since nothing shows that the payee read the wrap. |
| Payer, by hand | Never known to the protocol. |

The reference payer follows each payment through these states:

| State | Meaning |
| --- | --- |
| Kept | The hub keeps the payment and the payee has not acknowledged it yet. The payer waits (3600 seconds, **Reference default**), then mails. |
| Collected | The payee acknowledged it. Final. |
| Mailing | The payment is to be mailed: the hub did not keep it, or the wait ended with no acknowledgement. A failure to mail, including a hub that names no relays the payer reaches, is recorded and retried as above. |
| Mailed | A relay accepted the wrap. Final. |
| Hand over | The payment is not collected and the code names no mailbox: the payer hands the `Payment` over. |
| Given up | Neither collected nor mailed in the time the hub keeps payments. The payer stops, and the `Payment` can still be handed over. |

A payer that mails a payment it also has kept at the hub leaves both copies in place: the payee takes whichever it finds first, and the second is taken as already taken. Resending is always safe for the payee, and a payer SHOULD resend, or hand the payment over, when it has no acknowledgement and its user needs one.
