# Swap providers

This chapter specifies the HTTP API of a swap provider: what differs from a hub's transport and problems, the info document, features, fees, the table of every route, and the swaps of notes between hubs (one lock, several locks, and giving a lock up). The Lightning sections are in this chapter too, and everything on Bitcoin is in [13-swaps-onchain.md](13-swaps-onchain.md). A reader needs the notation of the [README](README.md), [01-primitives.md](01-primitives.md), the hub API of [04-hub-api.md](04-hub-api.md) and the locks of [06-locks.md](06-locks.md). Test vectors for this chapter are in [vectors/12-swaps.json](vectors/12-swaps.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash-api/src/swaps.rs` (module summary), `crates/licash-swaps/src/lib.rs` (module summary, `Provider::take`), `crates/licash-wallet/src/swaps.rs` (module summary)

A swap provider is an independent service with an HTTP API of its own, reached at its own base URL. It holds notes at several hubs through a wallet of its own, and moves value between those hubs, and to and from Lightning and Bitcoin, by making locks at the hubs ([06-locks.md](06-locks.md)) so that no swap is taken by the party in the middle. A client reaches a provider as it reaches a hub, with no authentication: each request carries what authorizes it.

Hubs are named in a provider's API by their addresses (the 99 bytes of `address` in the hub's info, [04-hub-api.md](04-hub-api.md)), never by URL, since client and provider may reach one hub at different URLs.

| Kind of swap | Moves | Specified in |
| --- | --- | --- |
| Notes between hubs | Notes at hub `from` into notes at hub `to`, under point locks. | [Swapping notes between hubs](#swapping-notes-between-hubs), [Swaps paid by several locks](#swaps-paid-by-several-locks) |
| Giving a lock up | A lock the provider will not use is released so that its payer is refunded at once. | [Giving up a lock](#giving-up-a-lock) |
| Notes to a Lightning invoice | The provider pays an invoice from its node under the invoice's hash. | [Paying a Lightning invoice](#paying-a-lightning-invoice), [Quoting an invoice](#quoting-an-invoice) |
| Lightning into notes | The provider issues an invoice and locks notes to the payee. | [Receiving over Lightning](#receiving-over-lightning) |
| Donations | LNURL-pay and Lightning Addresses paid into a wallet's notes. | [Donations and Lightning Addresses](#donations-and-lightning-addresses) |
| Notes to Bitcoin | The provider funds a coin on Bitcoin for a lock at a hub. | [13-swaps-onchain.md](13-swaps-onchain.md) |
| Bitcoin into notes | The provider takes a deposit on Bitcoin and locks notes to the payee. | [13-swaps-onchain.md](13-swaps-onchain.md) |

### Who can lose what

A provider is not trusted with a client's funds. In a swap of notes the client's lock pays the provider only when the provider learns a secret that the client reveals only by claiming the provider's lock.

| Step | Who has funds at risk | What it can lose |
| --- | --- | --- |
| The client locks $`\mathit{amount} + \mathit{fee}`$ to the provider at `from`. | The client. | Nothing but time: the lock is refunded once expired, or at once if the provider releases it. |
| The provider checks the lock and locks $`\mathit{amount}`$ to the client at `to`. | The provider. | Its lock at `to` is refunded once expired if the client never claims. |
| The client claims the lock at `to`. | Nobody on the client's side. | The client holds its notes. It can lose nothing more. |
| The provider reads the secret at hub `to` and claims the client's lock at `from`. | The provider. | The amount of its lock at `to`, if hub `to` withholds the secret it saw or the provider claims after the client's lock expires. |

- A provider that never locks, or declines, costs the client the time its lock is locked: at most the margin and the window it chose ([The client's lock](#the-clients-lock)).
- A provider can link the two locks of a swap, and sees the amount, the timing and the one-time address its lock pays. Neither hub sees a link: the two locks are under unrelated points.
- The hubs are trusted as 06 says: a hub that issues no note for a lock it certified is the risk of that lock's payee.
- A hash serves one thing at a provider: one Lightning payment, receipt, donation or deposit, whichever the provider records first, and a swap of notes is under a tagged hash of its point instead, so its point never meets a payment hash. The provider asks no proof that a client knows the preimage of a hash it records a request under. Whoever learns a payment hash before its payer pays through a provider can therefore make that provider decline the payer ("a swap under this hash was taken before", as in check 21 of [Checks of the provider](#checks-of-the-provider)) by having it record a request under that hash first, at the cost of the lock of its own that stays held until it expires. The payer loses no notes. A client that is declined for this reason SHOULD pay through another provider, or ask the payee for another invoice.

## Transport and problems

**Reference:** `apps/swaps/src/lib.rs` (`router`, `paths`, `BODY_LIMIT`, `MAX_SERVING`, `HEALTH`, `Failure`), `apps/serve/src/shed.rs` (`shed`, `BODY_TIME`, `ARRIVING_PER_SERVED`), `apps/serve/src/cors.rs` (`for_browsers`), `crates/licash-api/src/lib.rs` (`Problem`, `Code`, `lock_id`, `hash_of`)

A provider's HTTP API is a hub's in everything [04-hub-api.md](04-hub-api.md) specifies (base URLs, requests and answers, JSON conventions, cross-origin reads, retries, the source of a request, showing a peer's message), except what follows.

- **Paths.** Every route is under `/v1/swaps`, except the donation routes ([Routes](#routes)) and `GET /health`. A path the provider does not serve answers 404 with no problem, and a path it serves asked with another method answers 405 with no problem.
- **Methods.** A route is a GET without a body or a POST of a JSON body. A body that is not JSON, lacks a field, holds a field of another type or comes without a JSON content type is refused as `invalid` (400) with the parser's text as message.
- **Path identifiers.** `{id}` of a swap, a Lightning payment or a payout is the id of the client's lock, 32 bytes in hexadecimal, written lowercase and read in either case. `{hash}` of a receipt or deposit is a 32-byte hash in hexadecimal. Other lengths, or characters, answer `invalid` (400).
- **Body limit.** A body is at most 65536 bytes, far more than a swap request needs. A longer body is refused as `invalid` (400) with the message "the request's body is past its length limit, 65536 bytes". A body that does not arrive within 60 seconds of its request's head is refused as `invalid` (400) with the message "the request's body came too slowly", and one that breaks off is refused as `invalid` too. This is a hub's rule with a smaller limit, so a provider has no route that takes a larger body.
- **Shedding.** **Reference default:** at most 256 requests are served at once, once their bodies arrived, and at most 1024 bodies arrive at once, in at most 16 MiB of bytes between them. A request past any of these is answered `unavailable` (503) at once with the message "the provider is too busy now". `GET /health` answers 200 with the text `ok` and is never shed.
- **Cross-origin reads.** Every answer carries `Access-Control-Allow-Origin: *`, and preflights allow GET and POST with `Content-Type` only, for 86400 seconds and never credentials, as for a hub. The donation routes answer to any origin too.
- **Source.** **Reference default:** the provider counts the receipts, donations and quotes that one source has asked and not paid, at most 8 for each source, so that one source cannot take all it will serve. [04-hub-api.md](04-hub-api.md#source-of-a-request) says how a service acting for clients names them.

### Codes a provider answers

The problem body is a hub's: `{"code": ..., "message": ...}` ([04-hub-api.md](04-hub-api.md#problems)). A client decides by the code. The routes of the sections on notes answer these:

| Code | Status | Meaning here |
| --- | --- | --- |
| `invalid` | 400 | The request does not decode: JSON, a field of the wrong type or width, a lock id or tweak that is not what it should be, a part past the limit, an address that is a hub's. |
| `unknown_lock` | 404 | `GET /v1/swaps/{id}` of a lock with no swap of notes at this provider. |
| `declined` | 409 | The provider takes no such swap, or no such release: the request decodes but is outside its limits, its hubs, its terms, or what it holds, or its lock is not what the swap needs. Nothing was locked by the provider. The message says why. |
| `unavailable` | 503 | The provider cannot serve now: too busy, a failure of its own, a hub it needs does not answer, or the same lock is being taken by another request at this moment. A client repeats the same request later. |

`declined` is a provider's code: a hub never answers it. A client MUST NOT retry a `declined` request unchanged for the same lock as if it were `unavailable`, but it MAY ask again later, since what a provider holds and its hubs' state change. The provider answers a refusal of one of its hubs as `declined` with the message "hub {hub} refused: {message}". A message is for people; a client shows it as [04-hub-api.md](04-hub-api.md#showing-a-peers-message) says.

A failure of the provider's own (its storage) on a route that reads its records answers `unavailable` with the message "the provider cannot serve now".

## The info document

**Reference:** `crates/licash-api/src/swaps.rs` (`Info`, `Hub`, `Chain`, `Lightning`, `Notes`, `Donations`, `Receives`, `Deposits`), `crates/licash-api/src/lib.rs` (`Fee`, `Pinned`, `MAX_PINNED`), `crates/licash-swaps/src/lib.rs` (`Provider::info`, `Provider::stock`, `Provider::lead`), `crates/licash-swaps/src/invoices.rs` (`Provider::lightning_now`), `apps/swaps/src/lib.rs` (`info`)

`GET /v1/swaps/info` answers a JSON object, read afresh on each request: what a provider holds, its hubs' state and its fees change over time. It is served without conditions: it answers `unavailable` only on a failure of the provider's own.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `address` | `hex(99)` | yes | The provider's owner address $`B_s \mathbin{\Vert} B_v \mathbin{\Vert} B_h`$ ([02-notes.md](02-notes.md)): the payee of a client's lock. A client MUST refuse a provider whose address is that of a hub of the swap: a lock to a hub's own address is the hub's to settle. |
| `fee` | object | yes | The provider's fee on a swap of notes ([Fees](#fees)). |
| `min_msat` | `u64` | yes | The least amount of a swap of notes, in msat. |
| `max_msat` | `u64` | yes | The most amount of a swap of notes, in msat. |
| `margin` | `u32` | yes | Blocks its lock expires before the client's, at least, at every hub: the most of the `margin` of the hubs that state one, or the provider's own margin when none does. A client that reads no hub's `margin` uses this. |
| `hubs` | array of object | yes | The hubs it swaps at (below). |
| `nostr` | string | no | The x-only key, in hex, the provider announces itself under on Nostr ([14-discovery.md](14-discovery.md)). Absent when it does not announce. |
| `chain` | object | no | What it pays out on Bitcoin ([`chain`](#chain)). |
| `lightning` | object | no | What it pays over Lightning ([`lightning`](#lightning)). |
| `donations` | object | no | The donations it takes ([`donations`](#donations)). |
| `receive` | object | no | The payments over Lightning it takes for wallets ([`receive`](#receive)). |
| `deposits` | object | no | The deposits on Bitcoin it takes for wallets ([`deposits`](#deposits)). |
| `features` | array of string | no | What it takes beyond this version of the protocol, by name ([Features](#features)). Left out when empty, as by a provider before features. |

A client MUST read an absent optional field as unknown, and MUST ignore a field and a feature it does not know. A client SHOULD bound the bytes it reads of a provider's info. **Reference default:** the reference wallet reads at most 131072 bytes (128 KiB) and treats a longer answer as no answer.

The reference provider leaves `chain` and `deposits` out while it has no chain source to serve them with, and states `lightning` only up to what its node's channels can pay now: its `max_msat` is lowered to that, and its `notes` are those it pays in notes now. `nostr` is what the operator configured.

### `hubs`

Each entry:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `address` | `hex(99)` | yes | The hub's address, as in the `address` of its info. |
| `max_msat` | `u64` | yes | The most the provider locks to a client at this hub now, in msat. 0 when it will not lock there. **Reference default:** the notes it holds there, less what its accepted swaps, receipts and deposits will lock and the hub's fee for a lock of 2 outputs, at most the `max_msat` of the document. |
| `margin` | `u32` | no | Blocks its lock at this hub expires before the client's, at least. When absent, the `margin` of the document applies. It covers the hub's response window: a provider that is not the hub learns a secret from it only by forcing it out on Bitcoin ([06-locks.md](06-locks.md#timing-across-hubs)). The reference provider leaves it out for a hub it will not lock at (`max_msat` 0). |
| `takes_msat` | `u64` | no | The most of this hub's notes it takes in now (for swaps out of the hub, payouts and invoices paid from it). Absent means it does not say, or takes them without limit: unknown is not zero. |
| `pinned` | object | no | The hub's keysets as the provider keeps them, with the hub's proof (below). Absent from a provider that does not tell it, or that has no proof of the hub. |

The reference provider lists a hub only while the hub follows a chain (its info has `locks`): a swap needs both its hubs listed.

`pinned`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `keysets` | array of `hex(32)` | yes | The identifiers of the hub's keysets, in the hub's order. At most 64, each of 32 bytes: parsing the info document accepts any list, and the list is checked when it is read (the reference's `Pinned::ids`, which `Pinned::verify` calls first): a reader MUST refuse more than 64 identifiers, and an identifier that is not 32 bytes, as `invalid`. |
| `nostr` | string | no | The hub's Nostr key as the hub said it. |
| `proof` | `hex(64)` | yes | The hub's `proof` of its identity ([04-hub-api.md](04-hub-api.md#the-hub-identity)). |

A reader verifies `pinned` as it verifies the hub's own info: it computes the hub's identity from the network, the hub's `address`, `nostr` and the `keysets`, and verifies `proof` against it with the first point of the address. A list that verifies under the hub's proof is the hub's own word, whoever relays it.

### `chain`

The terms of payouts on Bitcoin, specified in [13-swaps-onchain.md](13-swaps-onchain.md).

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `fee` | object | yes | Its fee on a coin's value. |
| `miner` | `u64` | yes | What the client's lock pays on top for the miners of the coin, in satoshis. |
| `rate` | `u64` | yes | The fee rate it judges a claim confirms at soon, in satoshis per 1000 virtual bytes: a hint for the budget of the client's claim. |
| `min` | `u64` | yes | The least a coin it locks is worth, in satoshis. |
| `max` | `u64` | yes | The most a coin it locks is worth, in satoshis. |
| `margin` | `u32` | yes | The coin's timeout is at least this many blocks before the client's lock expires. |

### `lightning`

The terms of paying invoices, specified in the section [Paying a Lightning invoice](#paying-a-lightning-invoice).

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `node` | string | yes | Its node's public key, in hex. |
| `fee` | object | yes | Its fee on an invoice's amount, routing fees included. |
| `max_msat` | `u64` | yes | The most an invoice it pays may ask, in msat. |
| `slack` | `u32` | yes | The client's lock expires at least this many blocks, plus the invoice's final CLTV delta and 3, above the tip. |
| `notes` | array of object | no | The nodes whose invoices it pays in notes, with no Lightning hop. Left out when empty. |

Each of `notes`: `node` (string, the node's public key in hex), `fee` (object, on the invoice's amount, to the msat), `blocks` (`u32`, the blocks the client's lock outlives the tip by, at least, and 3), and `hubs` (array of `hex(99)`, optional, left out when empty: the hubs of the payees it pays in notes).

### `donations`

The terms of donations, specified in the section [Donations and Lightning Addresses](#donations-and-lightning-addresses).

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `url` | string | yes | Where payers reach it, which may differ from where wallets do. |
| `fee` | object | yes | Its fee on each donation, taken from it. |
| `min_msat` | `u64` | yes | The least donated at once, in msat. |
| `max_msat` | `u64` | yes | The most donated at once, in msat. |
| `names` | string | no | The domain (`host` or `host:port`) of the Lightning Addresses it serves. Absent when it serves none. |
| `bound_name_fee_msat` | `u64` | no | What a new name costs, in msat. Left out when 0. |

### `receive`

The terms of receiving over Lightning, specified in the section [Receiving over Lightning](#receiving-over-lightning).

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `fee` | object | yes | Its fee on the amount, which the invoice asks on top. |
| `min_msat` | `u64` | yes | The least received at once, in msat. |
| `max_msat` | `u64` | yes | The most received at once, in msat. |

### `deposits`

The terms of deposits on Bitcoin, specified in [13-swaps-onchain.md](13-swaps-onchain.md).

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `fee` | object | yes | Its fee on the amount, which the coin pays on top, rounded up to the satoshi. |
| `miner` | `u64` | yes | What the coin pays on top for the miners of the provider's claim, in satoshis. |
| `min` | `u64` | yes | The least locked to the wallet, in satoshis. |
| `max` | `u64` | yes | The most locked to the wallet, in satoshis. |
| `depth` | `u32` | yes | Confirmations the coin needs before the provider locks. |
| `window` | `u32` | yes | Blocks from the request within which the coin must confirm. |
| `timeout` | `u32` | yes | Blocks from the request to the coin's timeout, at most. |

## Features

**Reference:** `crates/licash-api/src/swaps.rs` (`FEATURE_RELEASE`, `FEATURE_POINT_SWAPS`, `FEATURE_PARTS`, `FEATURE_RECEIVE_EXACT`, `FEATURE_LIGHTNING_QUOTE`, `FEATURE_COSIGN`), `crates/licash-api/src/lib.rs` (`FEATURE_POINT_LOCKS`, `FEATURE_COSIGN`), `crates/licash-swaps/src/lib.rs` (`Provider::info`)

`features` is a set of strings: its order means nothing, and a client MUST ignore a name it does not know. A client MUST use what a feature gates only at a provider that names it, and a provider that names a feature MUST serve what it promises. Hubs have features of their own ([04-hub-api.md](04-hub-api.md#features)); they are separate sets.

| Feature | The provider promises | A client may, only when it is named |
| --- | --- | --- |
| `point-locks` | It takes swaps of notes under point locks ([Swapping notes between hubs](#swapping-notes-between-hubs)), between hubs that name `point-locks` themselves. A swap of notes is of point locks only. | Ask for a swap of notes. |
| `parts` | It takes a swap paid by several locks at as many hubs ([Swaps paid by several locks](#swaps-paid-by-several-locks)), of notes, of an invoice, or of a payout. | Put `parts` in a request. |
| `release` | It answers `POST /v1/swaps/release` ([Giving up a lock](#giving-up-a-lock)). | Ask a provider to give a lock up. |
| `lightning-quote` | It answers `POST /v1/swaps/lightning-quote`: whether it would pay an invoice for a lock at a hub, locking and recording nothing. | Ask for that quote. |
| `receive-exact` | The invoice of a receipt may ask an amount of the wallet's choosing, at least the amount and the fee, and commit to a description's hash, as LNURL-pay needs. | Send `asks_msat` and `description_hash` in a receipt request. |
| `cosign` | It signs, as the other half of a MuSig2 key-path claim, a wallet's claim of a payout's coin once told its preimage, and claims a deposit's coin by its key path signed with the wallet ([13-swaps-onchain.md](13-swaps-onchain.md)). | Use the cosign routes of 13. |

When the reference provider names them: `point-locks`, `parts` and `release` always; `lightning-quote` while it is set to pay Lightning invoices; `receive-exact` while it takes receipts; `cosign` while it pays out on Bitcoin or takes deposits.

## Fees

**Reference:** `crates/licash-api/src/lib.rs` (`Fee`, `Fee::due`), `crates/licash-api/src/swaps.rs` (`Info`), `crates/licash-swaps/src/lib.rs` (`Config`, `Provider::take`), `crates/licash-wallet/src/swaps.rs` (`terms`, `SwapLimits`)

A provider sees the amount it moves, so it states a fee of two numbers: `{"base_msat": u64, "ppm": u64}`, both required. The shape and the formula are [04-hub-api.md](04-hub-api.md#the-other-fee-shape)'s: the fee on moving $`\mathit{amount}`$ msat is $`\mathit{base\_msat} + \lceil \mathit{amount} \times \mathit{ppm} / 1000000 \rceil`$, the product in 128 bits, the sum saturating at $`2^{64} - 1`$, and a quotient that does not fit a `u64` makes the whole fee $`2^{64} - 1`$. For example `{"base_msat":100,"ppm":100}` owes 101 msat on 10 sat.

- A swap of notes states its fee in `fee` of the document. The fee is on $`\mathit{amount}`$, the amount the client receives at hub `to`. The client's lock pays the provider $`\mathit{amount} + \mathit{fee}`$ at hub `from`.
- Every other kind states a fee of its own in its object (`chain.fee`, `lightning.fee`, `lightning.notes[].fee`, `receive.fee`, `donations.fee`, `deposits.fee`), on the amount that kind moves, with the units and the rounding that kind's section gives.
- The fee of a provider is separate from a hub's fees ([04-hub-api.md](04-hub-api.md#fees)): the client's lock pays the hub's fee for its own pay branch on top, and the provider's own lock at `to` costs the provider the hub's fee for it, which the provider does not charge the client.

A client MUST compute the fee from the info it read for this swap (not an older one), as $`\mathtt{fee.due}(\mathit{amount})`$, and MUST NOT make a lock that pays more than $`\mathit{amount} + \mathit{fee}`$: the provider accepts a lock that pays at least that and claims the whole of it. A client SHOULD refuse a fee above what its user agreed before it locks anything. **Reference default:** the usual limit of the reference wallet is a fee of at most 100 sat plus 1% of the amount (the fee `{"base_msat":100000,"ppm":10000}` would charge), and, when a quote was shown to its user, it refuses to lock when the provider's fee plus the hubs' fees on the lock, as the lock is signed, come to more than the quote.

## Routes

**Reference:** `apps/swaps/src/lib.rs` (`paths`, `lnurl`, `router`, `info`), `crates/licash-api/src/swaps.rs` (route constants)

Every route a provider serves, in its API version 1. The condition of a route is what the provider's info says it offers. All routes but the donation routes are routed always: a route whose service the provider does not offer answers as the section that specifies it says (the Bitcoin routes that start a service answer `declined` with "no payouts on Bitcoin" or "no deposits on Bitcoin" while the provider has no chain source, and the Lightning payment route answers `declined` while the provider pays no invoices). The donation routes (the two LNURL-pay routes, `POST /v1/names` and the two `/.well-known/lnurlp` routes) are routed only while the provider takes donations, and answer 404 with no problem otherwise, as any path not served does. While donations are taken, the three routes of names answer `declined` with the message "the provider serves no Lightning Addresses" when the info has no `names`.

| Method and path | Request | Answer | Served | Specified in |
| --- | --- | --- | --- | --- |
| `GET /v1/swaps/info` | none | The info document. | Always. | [The info document](#the-info-document) |
| `POST /v1/swaps` | `from`, `lock`, `to`, `address`, `amount_msat`, `tweak`, optional `parts` | `id`, `state`, `amount_msat`, `lock`, `expiry`, `reason` | Always; `declined` unless both hubs name `point-locks`. | [Swapping notes between hubs](#swapping-notes-between-hubs) |
| `GET /v1/swaps/{id}` | none | As `POST /v1/swaps`. | Always. | [The answer and its states](#the-answer-and-its-states) |
| `POST /v1/swaps/release` | `from`, `lock` | `release` | `release`. | [Giving up a lock](#giving-up-a-lock) |
| `POST /v1/swaps/lightning` | `from`, `lock`, `request`, optional `parts` | `id`, `state`, `amount_msat`, optional `preimage`, `reason` | `lightning`. | [Paying a Lightning invoice](#paying-a-lightning-invoice) |
| `GET /v1/swaps/lightning/{id}` | none | As the above. | `lightning`. | [Paying a Lightning invoice](#paying-a-lightning-invoice) |
| `POST /v1/swaps/lightning-quote` | `from`, `request` | `amount_msat`, `fee_msat`, `notes` | `lightning-quote`. | [Quoting an invoice](#quoting-an-invoice) |
| `POST /v1/swaps/receive` | `hub`, `address`, `amount_msat`, `hash`, optional `memo`, `asks_msat`, `description_hash` | `request`, an invoice | `receive`. | [Receiving over Lightning](#receiving-over-lightning) |
| `GET /v1/swaps/receive/{hash}` | none | `state`, optional `lock` | `receive`. | [Receiving over Lightning](#receiving-over-lightning) |
| `POST /v1/swaps/chain` | `from`, `lock`, `claim`, `value`, optional `scan`, `parts` | `id`, `state`, `value`, `refund`, `timeout`, optional `funding`, `txid`, `reason`, `share` | `chain`. | [13-swaps-onchain.md](13-swaps-onchain.md) |
| `GET /v1/swaps/chain/{id}` | none | As the above. | `chain`. | [13-swaps-onchain.md](13-swaps-onchain.md) |
| `POST /v1/swaps/chain/{id}/cosign` | `preimage`, `tx`, `nonce` | The provider's part of the claim's signature. | `cosign`, `chain`. | [13-swaps-onchain.md](13-swaps-onchain.md) |
| `POST /v1/swaps/deposit` | `hub`, `address`, `amount`, `hash`, `refund` | The deposit's terms. | `deposits`. | [13-swaps-onchain.md](13-swaps-onchain.md) |
| `GET /v1/swaps/deposit/{hash}` | none | `state`, optional `lock` | `deposits`. | [13-swaps-onchain.md](13-swaps-onchain.md) |
| `POST /v1/swaps/deposit/{hash}` | The coin the wallet paid | `state`, optional `lock` | `deposits`. | [13-swaps-onchain.md](13-swaps-onchain.md) |
| `POST /v1/swaps/deposit/{hash}/cosign` | The start of a key-path claim | The claim and the provider's part of its signature. | `cosign`, `deposits`. | [13-swaps-onchain.md](13-swaps-onchain.md) |
| `POST /v1/swaps/deposit/{hash}/sweep` | The claim, signed whole | `{}` | `cosign`, `deposits`. | [13-swaps-onchain.md](13-swaps-onchain.md) |
| `GET /v1/lnurlp/{code}` | none | An LNURL-pay request (LUD-06). | `donations`. | [Donations and Lightning Addresses](#donations-and-lightning-addresses) |
| `GET /v1/lnurlp/{code}/callback?amount={msat}` | query | An invoice (LUD-06). | `donations`. | [Donations and Lightning Addresses](#donations-and-lightning-addresses) |
| `POST /v1/names` | `code`, optional `payment` | `name` | `donations` (refused without `names`). | [Donations and Lightning Addresses](#donations-and-lightning-addresses) |
| `GET /.well-known/lnurlp/{name}` | none | An LNURL-pay request (LUD-16). | `donations` (refused without `names`). | [Donations and Lightning Addresses](#donations-and-lightning-addresses) |
| `GET /.well-known/lnurlp/{name}/callback?amount={msat}` | query | An invoice (LUD-16). | `donations` (refused without `names`). | [Donations and Lightning Addresses](#donations-and-lightning-addresses) |
| `GET /health` | none | The text `ok`. | Always, never shed. | [Transport and problems](#transport-and-problems) |

The routes of LNURL-pay (all the donation routes but `POST /v1/names`) answer as LNURL asks: HTTP 200 and, as the body of a refusal, `{"status":"ERROR","reason":"..."}`, to any origin. `POST /v1/names` answers a problem as the other routes do.

## Swapping notes between hubs

**Reference:** `crates/licash-swaps/src/lib.rs` (`Provider::take`, `Provider::again`, `Provider::record`, `Provider::lock`, `Provider::claim`, `Provider::follow`, `Tweaked`, `Config::lead`), `crates/licash-swaps/src/release.rs` (`Provider::incoming`), `crates/licash-api/src/swaps.rs` (`Request`, `Swap`, `State`), `crates/licash-wallet/src/swaps.rs` (`Wallet::swapping`, `ask_swap`, `terms`, `Secret`, `claimed_with`), `crates/licash-wallet/src/locks.rs` (`Wallet::incoming_for`, `claim_with`, `PROTECTED_MARGIN`, `CLAIM_MARGIN`)

A swap of notes exchanges notes at hub `from` for notes at hub `to`. It is of point locks only ([06-locks.md](06-locks.md)): the provider, hub `from` and hub `to` all name `point-locks`, or the swap is not taken. A provider declines a swap whose lock is under a hash.

### The secrets and the points

The client draws two nonzero scalars, $`t`$, the swap's secret, and $`d`$, its tweak, afresh for each swap. Each MUST be unpredictable to the provider and to the hubs, and $`d`$ MUST be independent of $`t`$. **Reference default:** both are drawn at random from the operating system and nothing is derived from them. The client computes, with $`n`$ the order of the group:

| Name | Value | Used for |
| --- | --- | --- |
| $`T`$ | $`tG`$, 33 bytes compressed | The point the client's lock at `from` is under. |
| $`P`$ | $`T + dG`$, 33 bytes compressed | The point the provider's lock at `to` is under. |
| $`s`$ | $`(t + d) \bmod n`$ | The scalar that pays the provider's lock at `to`: the client claims with it. $`sG = P`$. |
| $`t`$ | $`(s - d) \bmod n`$ | What the provider computes from the $`s`$ it learns, to claim the client's lock at `from`. $`tG = T`$. |

A lock under a point is paid by a scalar $`k`$ with $`kG`$ equal to the point exactly, as 06 specifies ([Point terms](06-locks.md#point-terms)). $`T`$ and $`P`$ are full points, not x-only keys. Hub `from` sees $`T`$ and hub `to` sees $`P`$: since $`d`$ is random and known only to client and provider, the two hubs see unrelated points.

The provider refuses a tweak for which $`P`$ would be the identity ($`d = -t`$) as `declined`. It keeps one swap for each point $`P`$: a swap of another lock whose $`P`$ is that of a swap it holds is declined ([Checks of the provider](#checks-of-the-provider)), so a client MUST NOT reuse $`t`$ and $`d`$ for two swaps.

### The sequence

```text
Client                              Provider                                Hub from  Hub to
   | draw t, d                          |                                       |        |
   | read info, check terms             |                                       |        |
   |                                    | lock amount+fee to provider, under T  |        |
   |~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~+~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~>|        |
   |                                    |                                       |        |
   | POST /v1/swaps                     |                                       |        |
   | {from, lock, to, address,          |                                       |        |
   | amount_msat, tweak d, parts}       |                                       |        |
   |~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~>| check the lock at from                |        |
   |                                    | lock amount to address, under P       |        |
   |                                    |~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~+~~~~~~~>|
   |<~~ {state: locked, lock, expiry} ~~|                                       |        |
   | check the lock at to               |                                       |        |
   |                                    | claim with s = t + d                  |        |
   |~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~+~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~+~~~~~~~>|
   |                                    | the hub shows s                       |        |
   |                                    |<~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~+~~~~~~~~|
   |                                    | t = s - d                             |        |
   |                                    |~~ claim the client's lock with t ~~~~>|        |
   | (GET /v1/swaps/{id}: state done)   |                                       |        |
```

If the provider never locks, or the client never claims, each gets its own notes back once its lock has expired.

### The client's lock

The client's lock at `from` is a point lock ([06-locks.md](06-locks.md)) with these terms:

| Term | Value |
| --- | --- |
| Payee | The provider's `address` from its info, at hub `from`. |
| Amount | $`\mathit{amount} + \mathit{fee}`$, the fee computed as in [Fees](#fees). The hub's fee on the lock is paid on top, as 06 says. |
| Condition | The point $`T`$. |
| Expiry | Chosen below. |

The lock's identifier, a proposal id as 06 defines it (32 bytes), is the swap's id. The client sends the lock to hub `from` and waits until the hub certifies it before it asks the provider.

**Expiry.** The client sets the lock's expiry $`X`$ at hub `from` to the lesser of $`\mathit{latest}`$ and $`\mathit{height\_from} + \mathit{margin} + 24`$, where $`\mathit{height\_from}`$ is the height the hub `from` scanned to (`locks.height`), $`\mathit{latest}`$ is the latest expiry that hub admits for the lock's depth ([06-locks.md](06-locks.md#acceptable-expiry-depth-and-start)), $`\mathit{margin}`$ is the provider's margin at hub `to` (the hub's `margin`, else the document's), and 24 is the **Reference default** number of blocks the client leaves beyond the provider's margin for it to claim. The client refuses the swap before it locks anything when $`X - \mathit{margin}`$ is below the greater of the two hubs' heights plus 15, since the provider's lock would then expire too soon to claim. A lock of a part ([Swaps paid by several locks](#swaps-paid-by-several-locks)) has its expiry chosen the same way at its own hub.

### The request

`POST /v1/swaps` with a JSON body:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `from` | `hex(99)` | yes | The address of hub `from`, where the client's lock is. |
| `lock` | `hex(32)` | yes | The id of the client's lock at `from`. |
| `to` | `hex(99)` | yes | The address of hub `to`. |
| `address` | `hex(99)` | yes | The owner address the provider's lock pays at `to`. It is never a hub's address. **Reference default:** a one-time address of the wallet, a fresh one for each swap, derived from its seed, never the address it reuses, so that two swaps do not link to one wallet. A retry asks the same one. |
| `amount_msat` | `u64` | yes | The amount the provider's lock pays, in msat. |
| `tweak` | `hex(32)` | yes, in practice | The scalar $`d`$, nonzero and below $`n`$. The field is optional on the wire, but a request without it is declined. |
| `parts` | array of object | no | The other locks that pay the swap ([Swaps paid by several locks](#swaps-paid-by-several-locks)). Left out when empty. |

### Checks of the provider

The provider makes these checks in order and stops at the first that fails. Repeating a request is step 1.

| # | Check | Answer on failure |
| --- | --- | --- |
| 0 | The body decodes, and `lock` is 32 bytes. | `invalid`. |
| 1 | The provider has no record of this lock. If it has one, it answers as [Repeating a request](#repeating-a-request) says, and the steps below are skipped. | A record that differs from the request: `declined` "another swap of this lock". |
| 2 | `amount_msat` is within `min_msat` and `max_msat` of the document, both included. | `declined` "swaps of {min} to {max}". |
| 3 | `from` and `to` are addresses of hubs the provider swaps at. | `declined` "no swaps between these hubs". |
| 4 | `from` and `to` are not the same hub. | `declined` "a swap is between two hubs". |
| 5 | `address` is not the address of one of the provider's hubs. | `invalid` "a hub's address is not a client's". |
| 6 | There are at most 7 `parts`, and the lock id of each lock and each `tweak` (the request's own too) are 32 bytes, each tweak a nonzero scalar. | `invalid`. |
| 7 | No lock id appears twice among `lock` and the `parts`. | `declined` "a lock pays a swap once". |
| 8 | Each part's `from` is a hub the provider swaps at, other than `from`, `to` and the hub of every other part. | `declined` "no swaps from this hub", or "each lock of a swap is at a hub of its own". |
| 9 | No other request is taking one of these locks at this moment, and none is a part of, or is, a lock of another swap. | `unavailable` "the swap is under way", or `declined` "this lock is a part of another swap" or "a lock of this swap is in another swap". |
| 10 | The provider did not give the lock up ([Giving up a lock](#giving-up-a-lock)). Then the lock, as hub `from` holds it, is read. | `declined` "the provider released this lock: it takes no swap of it". A lock the hub does not hold, or that pays the provider nothing: `declined` "hub {hub} refused: {message}" or "the lock pays the provider nothing". A lock the provider's wallet cannot read as a payee: `invalid`. A hub that does not answer: `unavailable`. |
| 11 | Each part, in order: its lock is read as in step 10, is unsettled with no secret known for it, and matches the first lock ([Swaps paid by several locks](#swaps-paid-by-several-locks)). | The failures of step 10, `declined` "a lock is settled", or `declined` with the message of that section. |
| 12 | What the locks pay the provider, together, is at least $`\mathit{amount\_msat} + \mathit{fee}`$, with $`\mathit{fee} = \mathtt{fee.due}(\mathit{amount\_msat})`$ of the document, the sums saturating. | `declined` "the lock pays {pays}, the swap {due}" (or "the locks pay"). |
| 13 | The first lock is unsettled and no secret is known for it. | `declined` "the lock is settled". |
| 14 | Hub `to`'s info is read now (a failure answers as in step 10). The first lock is a point lock and the request has a `tweak`. | `declined` "a swap of notes is of point locks only: this lock is under a hash", "a point lock is swapped with its tweak", or "a tweak asks for a swap of a point lock". |
| 15 | Hubs `from` and `to`, asked now for their info, name `point-locks`. | `declined` "hub {url} names no point locks". A hub that does not answer: `unavailable` or `declined` as step 10. |
| 16 | $`T`$ and $`d`$ give a point $`P`$ that is not the identity. | `invalid` "the lock's point is not a point", `declined` "the tweak leaves no point to lock to". |
| 17 | Hub `to` follows a chain (its info has `locks`). | `declined` "hub {to} follows no chain". |
| 18 | The provider may lock at `to` with a safe lead: the contracts protecting its notes there, or its operator's trust in the hub, give one. | `declined` "no swaps to hub {to}: no contract there, or its timing, leaves a safe lead". |
| 19 | The expiry of its own lock, computed below, leaves room. | `declined` "the lock expires at {soonest}: too soon to lock at hub {to} {lead} blocks earlier". |
| 20 | The provider may take the notes these locks pay in now, at each hub of a lock (its operator's limit on what it holds there), and holds enough free notes at `to` for `amount_msat`, beside what the swaps it took and has yet to lock need, and the hub's fee for its lock (2 outputs). | `declined` "the provider takes no more of hub {from}'s notes now", or "the provider holds too little at hub {to} now". |
| 21 | No swap the provider holds is under the same point $`P`$, and none of these locks is in another swap. | `declined` "a swap under this hash was taken before", "this lock is a part of another swap" or "a lock of this swap is in another swap". |

A check on the locks at a hub is made as the hub holds the lock now: the provider reads the lock at hub `from` and verifies what the hub answered as a payee reads a lock ([06-locks.md](06-locks.md#lock-state-get-v1lockid)). What a lock pays the provider is the sum of the amounts of the outputs of its pay branch that are the provider's own, so a lock paying other owners too counts only its share, and a lock paying the provider 0 pays nothing.

A provider MAY be stricter. A provider that is looser on steps 10, 12, 13 or 14 risks locking funds at `to` that the client's lock does not pay for.

After step 21 the provider has recorded the swap and tries its own lock at once. The answer is then the swap's state ([The answer and its states](#the-answer-and-its-states)): a lock that cannot be made leaves the swap `failed` with a reason that starts "not locked:", answered with status 200, not as a problem.

### The provider's lock

The provider records the swap, then locks `amount_msat` to `address` at hub `to` as a point lock under $`P`$. It makes one lock at `to`, whatever the number of the client's locks. Its expiry $`E`$ at `to` is:

```math
\begin{aligned}
\mathit{soonest} &= \text{the least expiry of the client's locks (the first and the parts)} \\
E &= \min(\mathit{soonest} - \mathit{lead}, \mathit{latest}) \quad \text{(saturating at 0)}
\end{aligned}
```

where $`\mathit{latest}`$ is the latest expiry hub `to` admits for the lock's depth (at least 1) ([06-locks.md](06-locks.md#acceptable-expiry-depth-and-start)), and $`\mathit{lead}`$ is the `margin` its info gives for hub `to` at that moment (the hub's `margin`; a hub with none is one the provider does not lock at, and the swap is declined at step 18). The provider declines (step 19) if $`E`$ is below the greater of the heights of hub `to` and of the hubs of the client's locks, plus 6.

What a client can check of this is the `margin` the info states, which it limits ([What a client checks of a provider](#what-a-client-checks-of-a-provider)), and the expiry of the provider's lock, which it reads at hub `to` before it claims ([What the client checks before claiming](#what-the-client-checks-before-claiming)). The reference client checks no relation between $`E`$ and the expiry of its own lock beyond those: a shorter lead is the provider's own risk. The rule that makes a lead safe for the provider is [06-locks.md](06-locks.md#timing-across-hubs).

**Reference default:** $`\mathit{lead}`$ is computed from the hub's terms as $`\mathit{depth} + \mathit{reaction} + \mathit{confirm} + \mathit{span} + \mathit{detect} + \mathit{margin} + 1 + 2`$, where $`\mathit{depth}`$ is the hub's `min_depth` (1 at least), $`\mathit{reaction}`$ the hub's `reaction`, $`\mathit{span}`$ the span of a forced refund (the hub's `window` unless the provider's contracts there set another), $`\mathit{detect}`$ is 1, and $`\mathit{margin}`$ and $`\mathit{confirm}`$ are the provider's own settings (12 and 33 blocks); at a hub its operator trusts not to keep a secret from it, $`\mathit{lead}`$ is $`\mathit{detect} + \mathit{confirm} + \mathit{margin} + 1`$. The margin covers the time to force the secret out on Bitcoin ([06-locks.md](06-locks.md#timing-across-hubs)), read it, and claim the client's lock with it.

### The answer and its states

`POST /v1/swaps` and `GET /v1/swaps/{id}` answer a JSON object:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `id` | `hex(32)` | yes | The client's lock at `from`. A client MUST check it is the lock it asked for. |
| `state` | string | yes | The state below. |
| `amount_msat` | `u64` | yes | The amount of the swap. |
| `lock` | `hex(32)` | no | The id of the provider's lock at `to`, once made. |
| `expiry` | `u32` | yes | The expiry of the provider's lock at `to`. |
| `reason` | string | no | Why it failed. A swap the provider lost is reported `done` and may carry a reason. |

| State | Meaning | The client |
| --- | --- | --- |
| `accepted` | Taken: the provider is locking at `to`, or its lock is not certified yet (`lock` may already name it). | Asks again later. |
| `locked` | The provider's lock is certified. | Checks it, then claims it. |
| `paid` | Hub `to` showed the secret that pays the provider's lock (the client claimed it): the provider is claiming the client's lock. | Holds its notes. |
| `done` | Both locks paid. Also reported for a swap the provider paid but did not claim in time: the client has its notes, and its own lock is refunded. | Holds its notes. |
| `refunded` | The client never claimed: the provider's lock is refunded, and the client's will be once expired. | Gives the swap up. |
| `failed` | The provider did not lock: the client's lock is refunded once expired, or can be released. | Gives the swap up and may ask a release. |

A state that is none of these (a later version's) a client reads as the swap under way, nothing of it final. `GET /v1/swaps/{id}` answers `unknown_lock` (404, "no such swap") for a lock that has no swap of notes, including a lock that a payout or an invoice payment took.

### What the client checks before claiming

A client that reads `locked`, `paid` or `done` fetches the provider's lock `lock` at hub `to`, as hub `to` holds it, and decodes it as a payee does ([06-locks.md](06-locks.md#lock-state-get-v1lockid)) for the one-time address it gave. It MUST check, and give the swap up if one fails:

1. The lock pays the client's address at least `amount_msat` (the sum of its pay branch outputs that the client owns), and more than 0.
2. The lock is a point lock under $`P = T + dG`$. A hash lock, or another point, is refused.
3. The lock's expiry is at least $`\max(\text{height of hub to}, \text{the client's own tip}) + 15`$. The client reveals $`s`$ only with 15 blocks left (**PROTECTED_MARGIN**), and a lock past that is left to expire.

The client then claims the lock with $`s`$ as 06 says a payee claims a point lock ([Before revealing a secret](06-locks.md#before-revealing-a-secret), including the guard of its recovery contract at hub `to`, if it has one), never within 3 blocks of the lock's expiry (**CLAIM_MARGIN**): a hub pays a claim only before expiry, and a secret revealed too late buys nothing. If the answer says `locked`, `paid` or `done` without `lock`, the client treats the provider as unavailable. A client that reads `failed` or `refunded` gives the swap up.

### How the provider learns the secret and claims

The provider follows its lock at `to` by `GET /v1/lock/{id}` ([Lock state](06-locks.md#lock-state-get-v1lockid)). Once the state's `preimage` is the scalar $`s`$ (the client's claim shows it, or an activation on Bitcoin does), the provider asks `POST /v1/settle` at hub `to` with it ([06-locks.md](06-locks.md#post-v1settle)); when the hub answers, the provider computes $`t = (s - d) \bmod n`$, records $`s`$, moves to `paid`, and claims the client's lock at `from` with $`t`$. A hub that refuses the settle as `lock_expired` (the scalar came after the provider's lock expired, unactivated) has refunded the provider's lock: the swap is then `refunded` and the provider claims nothing. A lock claimed with a secret already public does not wait for the usual margin before its expiry: the provider claims as late as hub `from` pays. When the swap is paid by several locks, each is claimed on its own with its own scalar, the soonest to expire first ([Swaps paid by several locks](#swaps-paid-by-several-locks)).

A hub `to` that refuses the provider's lock proves nothing by it: it may hold the lock's owner signatures, admit the lock and pay it. The provider MUST NOT give a swap up, nor release a client's lock, on a refusal alone, only once hub `to` voided the lock ([06-locks.md](06-locks.md)), refunded it, or proved an input of it spent by another proposal. Until then the swap stays `accepted`, and the provider goes on asking hub `to` for the void and for the lock's state. **Reference default:** it gives the swap up as `failed` once every client's lock paying it expired more than 6 blocks ago.

A hub `to` that keeps $`s`$ from the provider leaves it only a recovery on Bitcoin ([10-recovery.md](10-recovery.md)): the provider, as the holder of a contract at that hub, claims the refund of its lock ([09-claim.md](09-claim.md)), which the hub voids only by disclosing the secret there in time. The timing of that path is [06-locks.md](06-locks.md#timing-across-hubs)'s. The `margin` the provider states covers that span.

### When the other side stops

| What stops | What happens |
| --- | --- |
| The provider before it locks. | The client repeats its request and is answered where the swap stands, or declined as above. The client's lock is refunded once expired, or at once if the provider releases it. |
| The client after the provider locked, before it claims. | The provider's lock is refunded once expired at `to`, the swap is `refunded`, and the client's lock is refunded once it expires at `from`. |
| The provider after the client claimed. | The scalar is public at hub `to`: the provider, or its restart, claims the client's lock at any time before it expires. A provider that fails to claim in time loses what it locked: the client keeps its notes and its own lock is refunded. |
| The client's answer is lost. | The client asks again. |

### Repeating a request

The same `POST /v1/swaps` again answers where the swap stands, with no new lock. The request is the same when `from`, `to`, `address`, `amount_msat`, `tweak` and every part (hub, lock and tweak, in order) equal those of the swap recorded; any difference is `declined` "another swap of this lock". A request of the same lock that arrives while the first is being taken answers `unavailable`: the client repeats it. A client MUST NOT change the body of a request whose answer it did not see.

## Swaps paid by several locks

**Reference:** `crates/licash-swaps/src/parts.rs`, `crates/licash-api/src/swaps.rs` (`Part`, `Request::all_parts`, `MAX_PARTS`), `crates/licash-wallet/src/parts.rs` (`plan`), `crates/licash-wallet/src/swaps.rs` (`beside_point`)

A client whose balance is split between hubs pays one swap from several. A provider that names `parts` takes the request's own lock (`from`, `lock`, `tweak`, the first part) and the locks in `parts`, each at a hub of its own. Together they pay `amount_msat` and the provider's fee on it; `amount_msat` is what the client receives at `to`. The provider makes one lock at `to` and claims nothing before the client claims it, then claims every part with the secret that claim shows.

Each entry of `parts`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `from` | `hex(99)` | yes | The address of the hub the lock is at. |
| `lock` | `hex(32)` | yes | The id of the lock. |
| `tweak` | `hex(32)` | yes, in practice | The scalar $`e`$, nonzero and below $`n`$: the lock is under $`T + eG`$. Optional on the wire, but a point lock without it is declined. |

- At most 8 locks pay a swap: the first and at most 7 in `parts`. More is refused as `invalid` "a swap is paid by 8 locks at most".
- The locks are at distinct hubs, none of them `to`. Each lock id appears once. Each hub is one the provider swaps at.
- The first lock is under $`T`$. A part's lock is under $`T + eG`$ for its own tweak $`e`$. The tweaks are nonzero and differ from each other, so that no two hubs see one point. The provider checks each part, in order, as the hub holds it: unsettled; of the same kind as the first (a point lock for a swap of notes, with a tweak; a hash lock never has a tweak); the hub names `point-locks`; its point equals $`T + eG`$. Failures answer `declined` with these messages: "a lock is settled", "the locks are not under one hash", "a hash lock has no tweak", "hub {url} names no point locks", "a lock's point is not the first's plus its tweak", "two locks are under one point", "a point lock is swapped with its tweak", "the locks are not of one kind", and, when the hub does not hold the lock or it pays the provider nothing, those of step 10.
- Together the locks pay the provider at least $`\mathit{amount\_msat} + \mathit{fee}`$. Each lock's amount is what it pays the provider, and none may be zero.
- The provider's own lock at `to` is timed from the soonest expiry among all the client's locks.
- The client's scalar for a part is $`t + e`$ and the provider computes it from $`t`$ (the first lock's scalar, $`s - d`$) by adding $`e`$. The first lock's scalar is $`t`$, and the provider's lock at `to` is under $`P = T + dG`$: the part tweaks are relative to $`T`$, not to $`P`$.
- The provider claims the client's locks one by one, the soonest to expire first. A claim refused for good (the hub answers `lock_expired`, the lock pays the provider nothing, or the provider's wallet finds it invalid) is lost; a claim that gets no answer is tried again. The swap is `done` once every lock is claimed, and `done` with a `reason` (lost) once none is open and one was lost.
- If the swap fails before the provider made its lock at `to`, every part is left for its client to have released ([Giving up a lock](#giving-up-a-lock)).
- **Reference default:** the reference wallet pays from one hub when the hub holding most covers the amount and fee; otherwise, if the provider names `parts`, from the fewest hubs that cover it together, those holding most first, each locking what it can (its notes beyond the hub's fee for 2 outputs, and within the `takes_msat` of the hub) until the rest fits the last. It asks the provider only once every lock is certified. It draws each part's $`e`$ at random and nonzero, and sends the parts' locks first.

The same `parts` field is in the requests of a Lightning payment and of a payout. There every lock is a hash lock under the one hash of the payment, no part has a tweak (a part with a tweak is declined), and the provider claims every part with the preimage the payment shows. Those requests are specified in [Paying a Lightning invoice](#paying-a-lightning-invoice) and [13-swaps-onchain.md](13-swaps-onchain.md).

## Giving up a lock

**Reference:** `crates/licash-swaps/src/release.rs` (`Provider::release`, `Provider::unusable`), `crates/licash-api/src/swaps.rs` (`ReleaseRequest`, `Released`, `RELEASE`, `FEATURE_RELEASE`), `crates/licash-wallet/src/locks.rs` (`Wallet::release_incoming`, `Wallet::release_early`, `Wallet::refund_released`)

A swap the provider declined or never took leaves the client's lock to expire. A provider that names `release` gives the lock up on request, so that the client's hub refunds it at once ([06-locks.md](06-locks.md#releasing-a-lock-early)).

`POST /v1/swaps/release` with:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `from` | `hex(99)` | yes | The address of the hub the lock is at. |
| `lock` | `hex(32)` | yes | The id of the lock to give up. |

The answer is `{"release": hex}`: the provider's release of the notes the lock pays it, as 06 specifies the release object and its bytes ([The release](06-locks.md#the-release)), to hand to the hub together with the client's own. The provider makes these checks in order:

| # | Check | Answer on failure |
| --- | --- | --- |
| 1 | The body decodes and `lock` is 32 bytes. | `invalid`. |
| 2 | `from` is a hub the provider swaps at. | `declined` "no swaps from this hub". |
| 3 | No other request is taking or releasing this lock at this moment. | `unavailable` "the swap is under way". |
| 4 | The provider has no use for the lock: it has no record of it, or its record is a swap, a payout or an invoice payment that `failed` with no lock of its own at `to`, no coin funded and no lock to a peer. Any other record (`accepted`, `locked`, `paid`, `done`, a swap lost, `refunded`, or `failed` after an outgoing leg) refuses. A lock that is a part of a swap is judged by that swap's record. | `declined` "the provider took this lock: it waits for its expiry". |
| 5 | The lock, as hub `from` holds it, pays the provider, is not settled, and the provider has not claimed it. | `declined` with "the lock is settled already", "the wallet claimed the lock already", "the lock cannot be released" (an output of the lock has the identity of a note the provider ever held), or "the lock pays the provider nothing"; a lock the hub does not hold, `declined` "hub {hub} refused: {message}"; a hub that does not answer, `unavailable`. |

The provider signs the release with its spend key for every output of the lock's pay branch that pays it, and records that it gave the lock up before it answers. After that, no take of the lock is accepted ("the provider released this lock: it takes no swap of it") and the provider never claims the lock. Asking again answers the same release. A provider that is taking the lock when the request arrives answers `unavailable`, and a take that finds a release under way is refused the same way.

The client adds its own release of the lock's change in the pay branch, and asks its hub to refund the lock ([`POST /v1/refund/released`](06-locks.md#post-v1refundreleased)). **Reference default:** the reference wallet does this once the provider declined or gave up a swap, or any lock of a swap paid by several locks failed, for the lock and each of its parts that is still waiting; it needs the lock certified, its hub to name `refund-released` and the provider to name `release`. Any step that fails leaves the lock to expire, as before.

## Paying a Lightning invoice

**Reference:** `crates/licash-api/src/swaps.rs` (`LightningRequest`, `LightningSwap`, `Lightning`, `Notes`, `Part`, `State`, `MAX_PARTS`, `LIGHTNING_SWAPS`, `LIGHTNING_SWAP_STATE`), `crates/licash-swaps/src/invoices.rs` (`Provider::take_invoice`, `Provider::invoice_again`, `Provider::follow_invoice`, `payable`, `most_paid`), `crates/licash-swaps/src/own.rs` (`take_own`, `payable_receipt`, `own_expiry`, `follow_taken`), `crates/licash-swaps/src/chain.rs` (`take_through`, `chain_route`, `follow_chain`), `crates/licash-swaps/src/parts.rs` (`beside_hubs`, `hold_all`, `check_beside`, `Pooled`), `crates/licash-swaps/src/release.rs` (`Provider::incoming`, `Provider::unusable`), `crates/licash-swaps/src/lib.rs` (`Stage`, `Provider::admit`, `refused`), `crates/licash-lightning/src/lib.rs` (`unpayable`, `expires`, `cltv_limit`, `judge`), `crates/licash-wallet/src/lightning.rs` (`payable`, `via_terms`, `via_expiry`, `paid_in_notes`, `pay_with_terms`, `ask_provider`), `apps/swaps/src/lib.rs` (`take_invoice`, `invoice_state`)

A provider whose info document has `lightning` pays BOLT11 invoices from its Lightning node for a client that locks the invoice's amount and the provider's fee to it at one of its hubs, under the invoice's payment hash. The preimage the payment buys is the secret that claims the client's lock, so the client pays the provider if and only if the invoice is paid ([06-locks.md](06-locks.md) defines the lock). The info document's terms (`lightning`, its `fee`, `max_msat`, `slack`, `node`, `notes`) are in "The info document" of this chapter and the fee formula in "Fees".

```text
client -> hub `from`:   lock `amount + fee` to the provider's address, hash H, expiry E
hub -> client:          the lock is certified
client -> provider:     POST /v1/swaps/lightning {from, lock, request}
provider -> hub:        reads the lock and checks it
provider -> client:     LightningSwap, state accepted
provider -> Lightning:  pays the invoice, routes ending at E - slack at the latest
Lightning -> provider:  preimage P, with SHA256(P) = H
provider -> hub:        claims the client's lock with P
client -> provider:     GET /v1/swaps/lightning/{lock}: paid, then done
```

### The client's lock for an invoice

- The lock is a hash lock ([06-locks.md](06-locks.md)) at the hub named by `from`, paying the `address` of the provider's info document, under the invoice's payment hash $`H`$.
- What its pay branch pays the provider (the hub's own fees on the lock come on top and are not the provider's) is at least $`\mathit{amount} + \mathtt{fee.due}(\mathit{amount})`$, where $`\mathit{amount}`$ is the invoice's amount in msat and $`\mathit{fee}`$ is `lightning.fee`. The lock may pay more: the provider claims all of it and returns no surplus. For an invoice whose payee node is in `lightning.notes`, the fee is that entry's `fee` instead. The client does not apply `lightning.max_msat` to such an invoice (the info lowers it to what the node's channels pay, which a payment in notes does not use), but the provider declines an invoice above its operator's maximum in every case (check 6), a figure the info shows only while the channels pay at least as much.
- For an invoice paid over Lightning, its expiry $`E`$ (a block height of the hub) MUST be at least $`\text{hub height} + \mathtt{lightning.slack} + \mathit{final\_delta} + 3`$, $`\mathit{final\_delta}`$ being the invoice's minimum final CLTV expiry delta (18 when the invoice states none). It MUST NOT be above the latest expiry the hub admits ([04-hub-api.md](04-hub-api.md)). The provider measures from the higher of its node's height and the heights of the hubs of all the locks, so a client that locks at the bare minimum can be declined.
- For an invoice whose payee node is in `lightning.notes`, the minimum is $`\text{hub height} + \mathtt{Notes.blocks} + 3`$ and no route is involved. The provider measures from heights the client cannot see (see below), so this too can be declined at the bare minimum.
- **Reference default:** for an invoice paid over Lightning, the reference client expires the lock `80` blocks after the minimum (`160` when the invoice's payee key is `lightning.node`, which the provider pays over a circular route through a channel peer), capped at the latest the hub admits, and refuses the provider if the minimum is not below that cap. For an invoice paid in notes it expires the lock at the minimum, and refuses the provider if the minimum is above the latest the hub admits.

### The request to pay an invoice

`POST /v1/swaps/lightning`, a JSON body, answered `LightningSwap`.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `from` | address (`hex(99)`) | yes | The address of the hub holding the lock, as that hub's info document gives it. |
| `lock` | `hex(32)` | yes | The id of the client's lock (the proposal id, [05-payments.md](05-payments.md)) at hub `from`. |
| `request` | string | yes | The BOLT11 invoice itself, with no `lightning:` prefix. Leading and trailing whitespace is ignored. |
| `parts` | array | no | Further locks at other hubs that pay the same invoice together with the first, each `{from, lock}` as in [Swaps paid by several locks](#swaps-paid-by-several-locks) (a `tweak` is declined). Left out when empty. The rules are in that section. |

The client posts the request only once the hub has certified the lock, and posts it again each time it follows the lock.

### What the provider checks of an invoice

The provider checks in this order. Every refusal is a problem ([04-hub-api.md](04-hub-api.md)); `declined` is 409, `invalid` 400 and `unavailable` 503. A message is for people.

| # | Check | Answer |
| --- | --- | --- |
| 1 | The body decodes; `lock` is 32 bytes; `request` parses as a BOLT11 invoice; each part's lock is 32 bytes and its `tweak`, if any, is a nonzero scalar; at most 8 locks in all (`from` and 7 in `parts`). | `invalid` |
| 2 | A swap is recorded for this `lock` already: see "Repeating a request". | the state, or `declined` |
| 3 | The provider pays invoices at all. | `declined` |
| 4 | `from` is the address of one of its hubs. | `declined` |
| 5 | Its Lightning node answers. | `unavailable` |
| 6 | The invoice has an amount above zero; the amount is at most the operator's maximum for `lightning`; it needs no unknown required feature and does not set feature bits 30 or 31 (AMP); it does not expire within 120 seconds (**Reference default**); its network is the node's. | `declined` |
| 7 | The invoice is one of the provider's own receipts, or of a node it pays in notes through a peer: see below. These answer for the rest of the table. Otherwise continue. | |
| 8 | Its node reports its channels' liquidity (else `unavailable`), and $`\mathit{amount} + \mathtt{fee.due}(\mathit{amount})`$ is at most the sum of its channels' local balances (the `max_msat` its info document shows). | `declined` |
| 9 | The locks are distinct; each lock of `parts` is at a hub it swaps at, no two locks are at one hub; no other request is taking any of the locks at this moment; none is a part of another swap, or is the first lock of one. | `declined`, or `unavailable` for a request in progress |
| 10 | The first lock was not given up by the provider ("Giving up a lock"), is held at its hub (the provider reads it there) and pays the provider. A hub that does not know the lock, or a lock that pays the provider nothing, is `declined`. | `declined`, `invalid`, or `unavailable` if the hub cannot be reached |
| 11 | The lock is a hash lock, under the invoice's payment hash. A point lock is `declined`, whatever its point. | `declined` |
| 12 | Each lock of `parts`, in order, passes check 10 and is not settled, with no preimage known, and is a hash lock under the same hash with no tweak. | `declined` |
| 13 | The locks together pay at least $`\mathit{amount} + \mathtt{fee.due}(\mathit{amount})`$. | `declined` |
| 14 | The first lock is not settled, and no preimage is known for it. | `declined` |
| 15 | Each hub follows a chain (its info document shows `locks`). | `declined` |
| 16 | The routes can end `slack` blocks before the soonest lock expires and still leave the invoice its final delta and 3: $`\mathit{expiry} - \mathit{tip} - \mathit{slack} \ge \mathit{final\_delta} + 3`$, $`\mathit{tip}`$ being the higher of the node's and the hubs' heights. | `declined` |
| 17 | The provider takes as many more notes of each lock's hub as the lock pays (the `takes_msat` of the hub's entry in the info document). | `declined` |
| 18 | No other swap, receipt, donation or deposit holds the invoice's hash. | `declined` |

In check 11 a provider MUST decide by the kind of the lock's terms ([06-locks.md](06-locks.md)), not by comparing 32 bytes alone. Half of all payment hashes are also the x coordinate of a point, and a lock under that point is paid by the point's scalar, which nobody knows, and not by the invoice's preimage: a provider that paid the invoice against it would learn a preimage that claims nothing, and the client's lock would be refunded.

After check 18 the provider records the payment, then asks its node to pay the invoice along routes whose timelock ends $`\mathit{limit} = \mathit{expiry} - \mathit{tip} - \mathit{slack}`$ blocks above $`\mathit{tip}`$ at the latest, with a routing-fee budget of the whole satoshis (rounded down) of $`\mathtt{lightning.fee.due}(\mathit{amount})`$, trying for 60 seconds at most (**Reference default**). The fee therefore pays the routing fees, and the provider keeps what the payment leaves of it: the client bears routing fees only through the fee, and a lock that pays more than $`\mathit{amount} + \mathtt{fee.due}(\mathit{amount})`$ does not raise the budget. The payment is recorded before the node is asked, so a request answered `accepted` whose node call failed is started later by the provider. The answer is the swap in state `accepted`.

### An invoice of the provider's own node

When the invoice is the one the provider made for a receipt ([Receiving over Lightning](#receiving-over-lightning)), it takes the client's lock in the place of the HTLCs instead of routing a payment out of its node and back to it. A receipt that does not qualify is `declined`, not paid over Lightning.

- The request has no `parts`, else `declined` ("no invoices paid in notes from several hubs").
- The receipt is open, was not locked yet, is of the same invoice text, and is younger than the expiry of its invoice (86,400 seconds for an invoice of the reference default; 600 if the invoice cannot be read), else `declined`. The receipt's hub is one the operator trusts, which an operator advertises by naming the node in `lightning.notes` with that hub in `hubs`. A request that arrives while another for the same lock or the same receipt is in progress is `unavailable`.
- Checks 10, 11, 13, 14, 15 and 17 apply, with check 13 at the entry's fee, which for this node is `lightning.fee`. Check 6 applies before, including the operator's maximum. Checks 8 and 16 do not apply.
- The provider's lock to the receipt's wallet expires at the lesser of the client's lock's expiry less the receipt's hub's lead and the latest expiry that hub admits. It must expire at least 15 blocks (**Reference default**: 12 for the wallet to claim and 3 for the heights to differ) above the highest of the node's height, the lock's hub's and the receipt's hub's, else `declined`. **Reference default:** the lead is the reference provider's own timing at a trusted hub, and `Notes.blocks` of the entry is that lead plus 15.
- The provider holds the receipt's amount free at the receipt's hub, else `declined`.
- It cancels its invoice so that no HTLC can pay it, and the receipt becomes the client's lock's. Once the wallet of the receipt claims the provider's lock, the preimage it shows claims the client's lock. If an HTLC paid the invoice first, the swap fails with the reason "the invoice was paid over Lightning first" and the client's lock is refunded once expired; the answer to the request itself can already be that `failed`. A receipt that is canceled or lost with no preimage fails the swap with a reason that starts "the receipt was not paid on: ".

### An invoice paid through a peer provider

For an invoice of another node that a peer provider pays in notes, the provider pays through that peer: it locks the invoice's amount and the peer's fee to the peer from its own notes at a hub both swap at that its operator trusts, and once the peer claims that lock the preimage claims the client's. A client sees such an entry in `lightning.notes` with no `hubs`; an entry with `hubs` is a node the provider pays itself. The same state machine and answers apply.

- The request has no `parts`, else `declined`. A request for the same lock in progress is `unavailable`.
- Checks 10, 11, 13, 14 and 15 apply, with check 13 at the entry's `fee`, which includes the peer's fee, the provider's own and the hub's fee on its lock to the peer. Check 6 applies before it, including the operator's maximum, and checks 8, 12 and 16 do not apply.
- The client's lock must outlive the provider's lock to the peer by the provider's lead at that hub plus 3, and the provider's lock must itself expire at least the peer's `blocks` and 3 above the height of the hub it locks to the peer at, which the provider reads afresh. In all the client's lock must expire at least the entry's `blocks` above that height, so a client that locks at the bare minimum can be declined.
- The provider holds the invoice's amount and the fees free at the hub it locks to the peer at, else `declined`; check 17 and the hash rule of check 18 apply.
- A payment the provider could not lock to the peer is answered `failed` at once, with a reason that starts "not paid through peer ". A payment whose lock to the peer was refunded or given up later is `failed` with a reason that starts "not paid by peer ", and one with no lock to the peer ever recorded is `failed` with "not paid: nothing was locked to the peer". The client's lock is then refunded once expired, and the provider does not give up a lock of such a payment on request.

### The answer

`LightningSwap`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `id` | `hex(32)` | yes | The client's lock, as sent. |
| `state` | string | yes | `accepted`, `paid`, `done`, `failed`. A state not in this list is read as a swap under way. |
| `amount_msat` | integer | yes | The invoice's amount, in msat. |
| `preimage` | `hex(32)` | no | The preimage the payment bought, once paid. Left out before. |
| `reason` | string | no | Why it failed. Left out when there is none. It is also present on a `done` payment that the provider paid but then failed to claim (its loss). |

`GET /v1/swaps/lightning/{id}` answers the same object for the lock `id` (`hex(32)`, either case). It answers `invalid` for an `id` that is not 32 bytes of hex, and `unknown_lock` (404) for a lock with no Lightning payment, including a lock that is only a part of a payment: ask with the first lock's id. It is served whether the provider pays invoices now or not.

| State | What the client may conclude |
| --- | --- |
| `accepted` | The provider took the request and is paying. Nothing is final: the invoice may be paid or not. The client's lock is not claimed. |
| `paid` | The invoice was paid and the provider holds its preimage, `preimage`. The client MUST check $`\mathrm{SHA256}(\mathit{preimage}) = H`$ before it uses the field. The provider is claiming the lock. |
| `done` | The invoice was paid and the provider claimed the client's lock (also the state of a payment whose lock the provider failed to claim: that loss is the provider's, and `reason` is then present). The payment is final. |
| `failed` | The invoice was not paid and the provider will not claim the lock. `reason` says why. The client's lock is refunded by its hub once expired, or earlier by "Giving up a lock" where that is accepted. |

A client MUST NOT treat `accepted` as a payment, and MUST NOT lock again for the same invoice while the first lock is live. The proof that the invoice is paid is the preimage of the client's own lock, shown by its hub once the provider claims the lock ([06-locks.md](06-locks.md)): it is the invoice's preimage since the lock is under the invoice's hash. **Reference default:** the reference client takes the preimage from its hub and does not read `preimage` of the answer.

### Failure and refund

- The provider gives a payment up as failed only on its node's word: the node reports an attempt that failed after the payment was recorded (the reason starts "not paid: "), or shows that it never started one and the payment can no longer be started in time (the invoice is about to expire or the routes no longer fit the invoice's final delta and 3). In the second case the provider gives up at once if the node knows an older failed attempt of that hash, else only after 600 seconds and two looks that show no attempt, with the reason "not paid: not started in time". A payment not started while it can still be paid in time is started again.
- A failed or refused payment leaves the client's lock to its hub: it is refunded once expired ([06-locks.md](06-locks.md)). A client that sees `failed`, or a `declined` answer to a lock it made, has no payment and MUST wait for the refund or ask the provider to give the lock up. A provider that names `release` gives up the lock of a `failed` payment that it did not pay on through a peer, and declines it for a payment through a peer and for every other state.
- A payment through its node whose preimage the node reports under a hash other than the lock's is never claimed and stays `accepted`.
- A success the node reports for an attempt it started more than 60 seconds before the payment was recorded (**Reference default**, for the node's clock running behind the provider's) is another payment of the hash, made before, unless the provider recorded, when it took the payment, that the node did not know that attempt yet: the provider does not claim with its preimage and gives the payment up as failed, with the reason "not paid: the node paid its hash before". An attempt the node did not know then is the payment's own, whatever the node's clock says: the provider claims the lock and alerts its operator of the clock. A payment taken before this was recorded is judged by the clocks alone, its operator alerted when it is given up.
- If a request is not answered, or is answered `unavailable`, the client asks again later: the answer is the same swap. **Reference default:** the reference client asks again each time it follows the lock, ends asking at the first `failed` or `declined` and records its reason as the lock's failure, and learns of the payment from its hub.

### Repeating a request to pay

A request for a `lock` the provider recorded is the same request if its `from` is the recorded hub, its invoice (parsed and written again, as text) is the recorded invoice and its `parts` are the recorded ones (hub, lock and tweak, in order). It is answered with the swap's current state, and nothing is paid twice, whether or not the provider still pays invoices. Any other request for that `lock`, or a request for a lock of another kind of swap, is `declined` ("another swap of this lock"). A request for a new lock under a hash the provider already holds is `declined` at check 18. A request for a lock being taken at that moment is `unavailable`.

### What the client checks before it locks

A client MUST check, before it makes the lock:

1. The invoice decodes, is of the client's network (checked by its currency), has an amount above zero, is not expired by the client's clock (and SHOULD leave the 120 seconds the provider asks), and is not one the client was paid itself (a receipt of its own that was paid).
2. The provider's info document has `lightning`, lists the hub among its `hubs` by address, and gives an `address` that is not the address of the hub the lock is at.
3. The invoice's amount is at most `lightning.max_msat`, unless its payee node is in `lightning.notes`.
4. The lock's amount is the one the fee formula gives (the entry's fee for an invoice of a node in `lightning.notes`), and the fee is within what the user allowed.
5. The expiry is as in "The client's lock".
6. A provider that names `lightning-quote` agrees to the payment ([Quoting an invoice](#quoting-an-invoice)): the reference client posts the quote and makes no lock if the quote is refused or not answered.
7. No lock of its own for this invoice at this provider is live: it follows that lock instead.

## Quoting an invoice

**Reference:** `crates/licash-api/src/swaps.rs` (`LightningQuote`, `LightningQuoted`, `LIGHTNING_QUOTE`, `FEATURE_LIGHTNING_QUOTE`), `crates/licash-swaps/src/invoices.rs` (`Provider::quote_invoice`, `Quoting`), `crates/licash-swaps/src/own.rs` (`quote_own`), `crates/licash-swaps/src/chain.rs` (`quote_chain`, `quote_through`), `crates/licash-swaps/src/lib.rs` (`PER_SOURCE`), `crates/licash-wallet/src/lightning.rs` (`quote_provider`, `pay_with_terms`)

A provider that names the feature `lightning-quote` answers `POST /v1/swaps/lightning-quote`: whether it would pay an invoice for a lock at a hub, with the checks of the payment before any lock exists. Nothing is locked or recorded.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `from` | address (`hex(99)`) | yes | The hub the lock would be at. |
| `request` | string | yes | The BOLT11 invoice, as in the payment. |

The answer, `LightningQuoted`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `amount_msat` | integer | yes | What the lock would pay the provider: the invoice's amount and the fee. |
| `fee_msat` | integer | yes | The provider's fee in it. |
| `notes` | boolean | yes | The provider would pay the invoice in notes, with no Lightning payment of its own ([An invoice of the provider's own node](#an-invoice-of-the-providers-own-node), `lightning.notes`). |

A request from a source the service tells apart (see "Transport and problems") is first refused (`unavailable`) if that source has 8 quotes under way (**Reference default:** `PER_SOURCE`). Then the provider makes, in this order, the invoice's parse (`invalid`), checks 3 to 6 of the payment with `from` as the hub (`declined`, or `unavailable` when its node does not answer), and then:

- For an invoice that is one of its receipts: the receipt checks of "An invoice of the provider's own node" that need no lock (the receipt is open, of this invoice, younger than its invoice's expiry and at a trusted hub; check 17 for the amount it would lock; the receipt's amount held at its hub), and the answer has `notes` true.
- For an invoice of a node it pays through a peer provider: it asks that peer, for at most 10 seconds and with at most 4 peers asked at once, and answers `declined` if the peer would not pay or did not answer (**Reference default** for the two limits). With 4 peers already being asked it quotes as an ordinary Lightning payment, so that `notes` is false. The answer has `notes` true otherwise, with the fee of the entry.
- Otherwise: the hash check of 18, check 8 and check 17 for the amount it would lock, no check of any lock, and `notes` false.

A quote promises nothing: it does not hold the amount, the channels' liquidity, the hub's room or the invoice, and the provider checks the lock, its expiry and its timelock only when the payment is requested. A client uses it to avoid locking notes for a payment that would be declined, and MUST still be ready for a decline after it locked. The reference client accepts a quote only if `notes` equals whether the invoice's payee node is in `lightning.notes`, and `amount_msat` is not above what it would lock; where it also uses the quote to skip a second look at the terms, it requires `amount_msat` to equal the invoice's amount plus `fee_msat`.

## Receiving over Lightning

**Reference:** `crates/licash-api/src/swaps.rs` (`ReceiveRequest`, `Receives`, `RECEIVES`, `RECEIVE_STATE`, `FEATURE_RECEIVE_EXACT`, `FORGOTTEN_AFTER`), `crates/licash-api/src/lib.rs` (`Receiving`, `ReceiveStatus`, `ReceiveState`, `memo`, `MAX_MEMO`), `crates/licash-swaps/src/receives.rs` (`Provider::receive`, `receipt_again`, `follow_receipt`, `accepted_receipt`, `receipt_expiry`, `lock_receipt`, `RECEIVE_BLOCKS`, `RECEIVE_EXPIRY`, `RECEIVES_PER_SOURCE`, `forget`), `crates/licash-swaps/src/lib.rs` (`Provider::lead`), `crates/licash-wallet/src/lightning.rs` (`invoice_via`, `advance_invoice_via`), `crates/licash-wallet/src/receive_owners.rs` (`address_for_request`), `crates/licash-wallet/src/locks.rs` (`claim_with`, `claim_paying`, `CLAIM_MARGIN`), `apps/swaps/src/lib.rs` (`take_receive`, `receive_state`)

A provider whose info document has `receive` makes Lightning invoices that pay a wallet in notes at one of its hubs. The wallet draws a preimage; the provider makes a held invoice under the preimage's hash; when it is paid the provider locks notes to the wallet at the hub under that hash; the wallet claims the lock with its preimage; the claim shows the preimage to the provider, which settles the invoice. The invoice's payer is paid back by Lightning if the wallet never claims.

```text
wallet:                 draws P, keeps it, computes H = SHA256(P)
wallet -> provider:     POST /v1/swaps/receive {hub, address, amount_msat, hash, ...}
provider -> wallet:     {"request": invoice under H}
wallet -> payer:        shows the invoice
payer -> provider:      HTLCs, held by the provider's node
provider -> hub:        locks `amount_msat` to `address`, hash H
wallet -> provider:     GET /v1/swaps/receive/H: locked, with the lock L
wallet -> hub:          claims L, revealing P
provider:               sees P at the hub, settles the invoice with P
provider -> payer:      the payer learns P
wallet -> provider:     GET /v1/swaps/receive/H: settled
```

### The request to receive

`POST /v1/swaps/receive`, a JSON body, answered `Receiving`. A field marked not required is left out of the body when the wallet has none (never written as `null`).

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `hub` | address (`hex(99)`) | yes | The hub where the provider locks the notes, as one of the provider's hubs. |
| `address` | address (`hex(99)`) | yes | The payee: the owner address the lock pays at that hub. It is never a hub's address. |
| `amount_msat` | integer | yes | What the lock pays the wallet. |
| `hash` | `hex(32)` | yes | $`\mathrm{SHA256}(P)`$ for the wallet's preimage $`P`$ of 32 bytes, which the wallet keeps secret until it claims. |
| `memo` | string | no | Text for the invoice's description: 1 to 100 characters, no control character, and equal to its own words (its parts between white space, Unicode White_Space, which includes the no-break space U+00A0) joined by single spaces: a memo with a tab, a newline, a no-break space, two spaces in a row, or a space at either end is not in that form. A memo not in that form is `invalid`. |
| `asks_msat` | integer | no | The amount the invoice asks, at least $`\mathit{amount} + \mathtt{fee.due}(\mathit{amount})`$; the rest is the provider's. Without it the invoice asks exactly that. A provider that names `receive-exact` takes it. |
| `description_hash` | `hex(32)` | no | The SHA-256 of a description given elsewhere (LNURL-pay metadata), which the invoice commits to in place of a description. Not with `memo`. A provider that names `receive-exact` takes it. |

A wallet MUST NOT send `asks_msat` or `description_hash` to a provider that does not name `receive-exact`. A wallet that wants an invoice of an exact total $`T`$ sets $`\mathit{asks\_msat} = T`$ and `amount_msat` to the largest amount whose sum with its fee is at most $`T`$.

**Reference default:** the wallet asks for a fresh one-time address for each request (one derived from its seed, the same one on a retry of the same request), so that the provider cannot tell the receipts of one wallet apart. A wallet that hands out its own address as an extra code asks for that address.

### What the provider checks of a receipt

In this order:

| # | Check | Answer |
| --- | --- | --- |
| 1 | The provider takes receipts. | `declined` |
| 2 | `hash` is 32 bytes; `memo` has the form above; `description_hash` is 32 bytes and not with a `memo`; `asks_msat`, if given, is at least $`\mathit{amount} + \mathtt{fee.due}(\mathit{amount})`$ (`Receives.fee`). | `invalid` |
| 3 | A receipt under `hash` exists: see "Repeating a request". | the invoice, or `declined`, or `unavailable` |
| 4 | `amount_msat` is between the `min_msat` and `max_msat` of `Receives`. | `invalid` |
| 5 | `address` is not the address of one of the provider's hubs. | `invalid` |
| 6 | `hub` is a hub of the provider, its info document shows `locks`, and the provider may lock there with a lead it judges safe. | `declined` |
| 7 | The provider holds at least `amount_msat` there beside what it owes. | `declined` |
| 8 | No swap, donation or deposit holds `hash`. | `declined` |
| 9 | Fewer than the most receipts are under way (open, locked or paid; **Reference default:** 1,000), and fewer than 24 receipts asked from the same source are still open (**Reference default:** `RECEIVES_PER_SOURCE`). | `unavailable` |
| 10 | The node makes the invoice. | `unavailable`; the receipt is canceled |

The route answers a problem as the other routes of the provider do (`invalid` 400, `declined` 409, `unavailable` 503, [12-swaps.md](12-swaps.md)). A provider that takes no receipts answers `declined` here (check 1) and `unknown_lock` (404) on the state route.

The answer, `Receiving`, is `{"request": "<BOLT11 invoice>"}`. The invoice:

- has the payment hash `hash` and asks exactly `asks_msat` (or $`\mathit{amount} + \mathtt{fee.due}(\mathit{amount})`$) in msat;
- is payable for 86,400 seconds, a day for a payer who needs a user's action to pay it (`RECEIVE_EXPIRY`, **Reference default**);
- says `memo` as its description, or commits to `description_hash` (as its description hash), or has no description;
- has a minimum final CLTV expiry delta of $`18 + \mathit{lead} + 12 + 3`$ blocks, $`\mathit{lead}`$ being the blocks by which a lock of a payer outlives the provider's lock at that hub (**Reference default** for the 18, the 12 and the 3).

### What the wallet checks of the invoice

Before it hands the invoice to a payer the wallet MUST check, as the reference wallet does:

- the invoice decodes as BOLT11;
- its payment hash is `hash` (else the provider could settle with a preimage of its own, the payer's payment would be taken, and the wallet would never be paid);
- its amount is exactly the amount the wallet asked, `asks_msat` or $`\mathit{amount\_msat} + \mathtt{fee.due}(\mathit{amount\_msat})`$ (else the payer is charged more than the wallet agreed to);
- its description is the `memo` asked, if one was (the reference wallet compares the invoice's plain-text description with the memo);
- it commits to the `description_hash` asked, if one was (else an LNURL payer would refuse it).

The reference wallet does not check that the invoice is of its network or that it has not expired: it leaves both to the payer. A wallet MAY check them and SHOULD, since an invoice of another network cannot be paid, and one that expires before the payer pays leaves the receipt to be canceled unpaid. It checks nothing of the invoice's other fields (a description when none was asked, the final CLTV delta, the expiry time). A wallet that finds the invoice wrong cancels the receipt and does not show it (the reference wallet then counts the provider as having declined).

### The provider's lock for a receipt

When the payer's HTLCs have arrived and are held, the provider locks `amount_msat` to `address` at `hub`, under `hash`, as a hash lock ([06-locks.md](06-locks.md)) whose Pay branch pays `address`, and whose expiry is below. The hub's fee on the lock is the provider's, out of its fee, so the wallet receives exactly `amount_msat`. The provider makes at most one lock for a receipt.

- The lock expires at $`\min(\mathit{settle\_by} - \mathit{lead}, \mathit{latest})`$, with $`\mathit{settle\_by}`$ the lowest expiry of the held HTLCs minus 18 blocks, $`\mathit{lead}`$ the blocks by which a payer's lock must outlive the provider's at that hub, and $`\mathit{latest}`$ the latest expiry the hub admits for a lock of its minimum depth (at least 1, [06-locks.md](06-locks.md)). With the reference's final delta and an HTLC that arrives at node height $`h`$, the lock expires about $`h + 15`$ at the latest, which leaves the wallet about 15 blocks.
- If that expiry is less than 6 blocks above the highest of the node's height and the hub's reported height, or the provider holds too little at the hub now, or the hub refuses the lock, the provider fails the HTLCs back (it cancels the invoice) and locks nothing.
- The provider records the expiry before it locks: a lock made and then a stop is looked for, never made again blindly.
- The provider cancels the invoice only while its own records show it locked nothing, or the lock was refunded or refused. A lock that expired and is neither paid nor refunded is not canceled against: the invoice stays held.

### How the wallet claims

The wallet asks `GET /v1/swaps/receive/{hash}` (`hash` as `hex(32)`), repeatedly. The answer, `ReceiveStatus`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `state` | string | yes | `open`, `locked`, `settled` or `canceled`. A wallet reads any other value as under way (and acts on a `lock` given with it as in `locked`). |
| `lock` | `hex(32)` | no | The provider's lock at `hub`, the proposal id of [06-locks.md](06-locks.md). Left out (never `null`) in `open` and `canceled`; present in `locked`, and in `settled` when the provider holds one. |

| State | Meaning |
| --- | --- |
| `open` | The invoice is not paid, or the lock is not certified yet (the lock is not shown until then). |
| `locked` | The invoice was paid and the lock is certified at the hub: the wallet claims it. |
| `settled` | The wallet's preimage is out and the lock paid it, whether or not the provider settled its invoice (a provider whose node canceled the invoice after the claim still shows `settled`). |
| `canceled` | The invoice expired or was canceled unpaid, or the lock was refunded, or never made. If the wallet had a lock to claim, this is the provider's failure. |

A wallet asks again until the state is final (`settled` after its claim, or `canceled`). A `locked` or `settled` answer with no `lock` is an error to the wallet, which asks again later.

The route answers `invalid` (400) for a `hash` that is not 32 bytes of hex, and `unknown_lock` (404) for a receipt it does not hold. The provider forgets a receipt that was canceled and never had a lock, a lock attempt or a preimage, 30 days (`FORGOTTEN_AFTER`, 2,592,000 seconds) after it was canceled, and then answers `unknown_lock`: a wallet that asked it more than 30 days ago and never recorded a lock treats it as canceled.

When `lock` is given, the wallet claims it at the hub as [06-locks.md](06-locks.md) ("Before revealing a secret") describes, with the lock's payee the one-time owner of its request. Before it reveals the preimage it MUST check, in this order as the reference wallet does:

1. The wallet did not give the lock up early ([06-locks.md](06-locks.md#releasing-a-lock-early), "Releasing a lock early").
2. The lock's state at the hub decodes and is checked as [06-locks.md](06-locks.md) ("Lock state") says, and its proposal's id is `lock`.
3. The preimage hashes to the lock's hash.
4. The lock's Pay branch pays the wallet's `address` something, and at least `amount_msat` in all. A lock that pays less, or nothing, is not claimed.
5. The lock was not refunded.
6. Unless the preimage is already shown at the hub or the wallet already recorded the lock as owed to it, the hub shows the proof of the lock on Bitcoin (its signatures and checkpoint, [06-locks.md](06-locks.md)): without it the wallet does not reveal the preimage and asks again later.
7. The highest of the hub's reported height and the wallet's own, plus `CLAIM_MARGIN` (3), is below the lock's expiry: a claim later could be refunded by the hub after the preimage was revealed.

It then records the lock as owed to it and asks the hub to settle it with the preimage. A lock the hub shows refunded, one that pays the wallet nothing or less than `amount_msat`, and one too near its expiry are not claimed: the reference wallet cancels the receipt for each and counts it as the provider's failure. A hub that does not answer, or that shows no proof of the lock yet, is asked again later. The claim at the hub shows the preimage to the provider, which settles the invoice, and the payer learns the preimage.

A wallet that skips check 4 can reveal the preimage for a lock that pays it less than the payer paid, and the provider keeps the difference. One that skips check 7 can have its claim refused by the hub, which then refunds the lock after the preimage is shown, so the provider settles the invoice and keeps the payer's payment.

### Repeating a request to receive

A request for a `hash` with a receipt is the same request if its hub is the recorded hub, its `address` and `amount_msat` are the recorded ones, its `memo` is the recorded memo (both absent, or equal), its `asks_msat` (if given) equals the recorded amount asked (without it, the amount asked then is kept even if the fee changed since), and, once the invoice is made, its `description_hash` is the one the invoice commits to (none if the invoice has a plain description). Then it answers the same invoice, `unavailable` ("its invoice is being made: ask again") if the invoice is not made yet, and `declined` if the receipt was canceled. Any other request for the `hash` is `declined` ("another receipt under this hash"). A repeated request is not checked against the limits again.

### Fee, limits and what a receipt becomes

- The fee is `Receives.fee` on the amount, $`\mathtt{fee.due}(\mathit{amount})`$ ([12-swaps.md](12-swaps.md#fees), "Fees"), asked in the invoice on top of the amount.
- The provider checks `amount_msat` against `Receives` `min_msat` and `max_msat` (bounds included) only. It does not compare it with the `max_msat` of its hub entry for `hub`: it declines when it holds less than the amount there (check 7). A wallet asks only within the lower of the two maxima: the reference wallet refuses to ask for an amount outside `Receives`, or above the hub entry's `max_msat`, and refuses a provider whose hub entry is absent or whose lower maximum is below `min_msat`.
- An unpaid receipt is canceled. **Reference default:** once it is more than 86,460 seconds old (86,400 of the invoice and a grace of 60; the expiry its own invoice carries, plus 60, for a receipt made with another), and one that never got an invoice once it is more than 60 seconds old. A receipt whose invoice could not be made is canceled at once. A paid receipt whose HTLCs expire too soon to lock, or for which the provider holds too little, is canceled and the payer is refunded by Lightning.
- A lock the wallet never claims is refunded by the hub when it expires, and the provider cancels the invoice then, so that the payer's HTLCs fail back. The receipt shows `canceled`.
- A provider that could not settle its invoice after the wallet claimed (its node canceled it) is not seen by the wallet: the receipt shows `settled`.
- A payer that holds notes may pay the invoice with a lock at the provider instead of Lightning HTLCs ([Paying a Lightning invoice](#paying-a-lightning-invoice)). The wallet's side is the same: the states above, the provider's lock to its `address`, and the claim with its preimage.

## Donations and Lightning Addresses

**Reference:** `crates/licash-api/src/swaps.rs` (`Donations`, `DONATE`, `DONATE_CALLBACK`, `NAMES`, `NAMED`, `NAMED_CALLBACK`, `NameRequest`, `Named`, `donation_url`), `crates/licash-swaps/src/donations.rs` (`Provider::donate_committing`, `donation_range`, `payable`, `follow_donation`, `METADATA`, `INVOICE_CLTV`, `INVOICE_EXPIRY`, `SETTLE_MARGIN`, `START_ROOM`), `crates/licash-swaps/src/names.rs` (`Provider::register_name`, `named`, `named_metadata`, `names_domain`, `MAX_NAMES`), `crates/licash-wallet/src/code.rs` (`donation_name`, `LicashCode::lnurl`), `crates/licash-wallet/src/lnurl.rs` (`lnurl_pay_request`, `lnurl_invoice`, `callback_allowed`), `crates/licash-wallet/src/payment_note.rs` (`payer_code`), `apps/swaps/src/lib.rs` (`lnurl`, `lnurl_answer`, `pay_request`, `donate`, `register_name`, `named_pay_request`, `donate_named`)

A provider whose info document has `donations` lets anyone with a Lightning wallet pay the wallet of a Licash code, whether or not that wallet is online. The payer's wallet speaks LNURL-pay ([LUD-06](https://github.com/lnurl/luds/blob/luds/06.md), and [LUD-16](https://github.com/lnurl/luds/blob/luds/16.md) for addresses). The provider makes a held invoice, pays the code's wallet in notes when it is paid, and settles the invoice only once that payment is released.

### The LNURL of a code

A code's static LNURL is the `bech32` encoding (the original checksum constant, not `bech32m`) with the human-readable part `lnurl` of the URL `{url}/v1/lnurlp/{code}`, in upper case. `url` is the provider's `Donations.url` with trailing `/` removed and `code` is the code's text ([16-codes.md](16-codes.md) defines the code). A wallet prints it as a QR code.

### The pay request

`GET /v1/lnurlp/{code}` answers a JSON object with these fields and no others:

| Field | Type | Meaning |
| --- | --- | --- |
| `tag` | string | `payRequest`. |
| `callback` | string | `{url}/v1/lnurlp/{code}/callback`, `url` as above. |
| `minSendable` | integer | The least a payer may send, in msat: `Donations.min_msat`. |
| `maxSendable` | integer | The most, in msat: `Donations.max_msat` or, if less, the most the provider holds available at any one hub the code names. |
| `metadata` | string | `[["text/plain","A donation to a Licash wallet"]]`, exactly these bytes (`METADATA`). A JSON string holding a JSON array, as LNURL asks. |

There is no `commentAllowed`, `payerData`, `successAction` or `disposable` field. The amounts are JSON integers in msat.

A provider that takes no donations serves none of the routes of this section (404, no body of a problem). A provider that does answers, with `Access-Control-Allow-Origin: *`, HTTP 200 and the LNURL error form `{"status":"ERROR","reason":"<message>"}` for every refusal, whatever the reason, including, on the callbacks, a request whose source it cannot resolve. `reason` is the message of the refusal, for people. It refuses:

- a `code` that does not parse as a Licash code of version 0, or is of another network (the message says so);
- a provider that holds too little at the code's hubs for `maxSendable` to reach `minSendable` ("holds too little ... try again later").

A payer's wallet refuses a pay request whose `tag` is not `payRequest`, whose `minSendable` is above `maxSendable`, or whose `maxSendable` is below 1000 ([16-codes.md](16-codes.md#reading-an-lnurl-or-a-lightning-address), "Reading an LNURL or a Lightning Address").

### The callback

`GET /v1/lnurlp/{code}/callback?amount={msat}` answers `{"pr": "<BOLT11 invoice>", "routes": []}` (HTTP 200, any origin). Other query parameters are ignored. `amount` is msat, a decimal integer that fits an unsigned 64-bit integer. Every refusal is the LNURL error form with HTTP 200. The provider checks, in this order:

1. The source of the request resolves ([04-hub-api.md](04-hub-api.md#source-of-a-request)), then `amount` is present and an unsigned integer, else "the callback needs an amount in millisatoshis".
2. `code` parses and is of the provider's network.
3. The pay request's range is not empty (the provider holds enough at a hub of the code), and `amount` is within it, bounds included, else an error that names the range.
4. The provider's fee is $`\mathtt{Donations.fee.due}(\mathit{amount})`$ and the payee receives $`\mathit{amount} - \mathit{fee}`$, which MUST be above zero, else an error asking for more.
5. The provider holds enough at a hub of the code to pay $`\mathit{amount} - \mathit{fee}`$, else an error asking for less or a later try.
6. The hub's fee on paying that amount, which includes what the hub asks to keep the payment, is at most the provider's fee, else an error asking for more.
7. Fewer than the most donations are open (**Reference default:** 100), and fewer than 8 donations asked from the same source are unpaid (**Reference default:** `PER_SOURCE`), else a "try again later" error.
8. The node makes the invoice, else a "try again later" error (the donation is canceled).

The invoice:

- asks exactly `amount` msat, under a payment hash $`\mathrm{SHA256}(P)`$ of a preimage $`P`$ the provider draws at random and keeps; the provider alone can settle it;
- is payable for 600 seconds (`INVOICE_EXPIRY`), with a minimum final CLTV delta of 40 blocks (`INVOICE_CLTV`; **Reference default** for both);
- has the SHA-256 of the `metadata` string, as its bytes, as its description hash, and no other description.

A payer MUST check that the invoice is of its network, has not expired, asks exactly the amount it sent, and has a description hash equal to the SHA-256 of the `metadata` it was shown (the reference wallet does, in `lnurl_invoice`, and so a service cannot swap what is paid for). A payer that skips the last risks paying for something other than what it was shown. A wallet also asks the callback only over HTTPS (or HTTP to an onion service, or on regtest) and refuses a `callback` that is not at the host it asked or at a public one.

### After the invoice is paid

When the payer's HTLCs are held, the provider has until `settle_by`, the lowest HTLC expiry minus 18 blocks (**Reference default**), to pay the code's wallet in notes. It does so once, under the invoice's hash as the payment's key.

| What the provider finds | What it does |
| --- | --- |
| Fewer than 6 blocks to `settle_by` before it started | Cancels the invoice (the payer's HTLCs fail back). |
| Cannot pay: no hub with enough, the hub's fee rose above its fee, the payment failed or was abandoned | Cancels the invoice. |
| The payment is released by the hub before `settle_by` | Settles the invoice with $`P`$. |
| The payment is offered and not signed by `settle_by` | Gives it up, then cancels the invoice. |
| The payment is signed and not released by `settle_by` | Settles anyway and keeps following it until it is released. The donation is owed meanwhile. |
| The invoice was not paid 660 seconds after it was asked | Cancels it. |

The payee is paid the notes $`\mathit{amount} - \mathit{fee}`$ as any payment ([05-payments.md](05-payments.md)), at a hub the code names. How the payment reaches the payee (kept at the hub for it, or mailed to its mailbox) is [15-delivery.md](15-delivery.md)'s. The payer pays `amount`; the provider keeps its fee.

### Lightning Addresses

A provider that serves names has a domain: the `names` of `Donations`, `host` or `host:port`, lower case, the origin of its public URL with no path, which is HTTPS, or HTTP for an onion service or on regtest. It serves no names otherwise.

A code's name is the 16 lowercase hexadecimal digits (`0-9a-f`) of the first 8 bytes of $`\mathrm{SHA256}(\texttt{"licash donation name"} \mathbin{\Vert} \texttt{0x00} \mathbin{\Vert} \mathit{text})`$, that is $`\mathrm{TH}(\texttt{"licash donation name}\backslash\texttt{x00"}, \mathit{text})`$ of [README.md](README.md), where $`\mathit{text}`$ is the code's canonical text: the lowercase bech32m text a parsed code prints, with no `licash:` ([16-codes.md](16-codes.md)). Its Lightning Address is `name@domain`. Wallet and provider both derive it, so no one can register a name for another's code.

- `GET /.well-known/lnurlp/{name}` is the pay request of a registered name, `name` read case-insensitively (it is lowercased). It has the fields of "The pay request", with the range of the registered code, except that `callback` is `{url}/.well-known/lnurlp/{name}/callback` with `name` lowercased, and `metadata` is `[["text/plain","A donation to a Licash wallet"],["text/identifier","{name}@{domain}"]]` in compact JSON (no space after a comma or a colon), `name` lowercased and `domain` as in `Donations.names`. A name that is not registered ("no such Lightning Address"), or a provider that serves no names (a `declined` message), answers the LNURL error form.
- `GET /.well-known/lnurlp/{name}/callback?amount={msat}` is the callback of the code registered under `name`: the same checks and answer, except that the invoice's description hash is the SHA-256 of that metadata, and that `amount` is read before the name is looked up.

The provider serves a name only after it is registered. Any code's LNURL takes donations without a name. The routes of a name are mounted whenever the provider takes donations, whether or not it serves names.

### Registering a name

`POST /v1/names`, a JSON body, answered `Named`. Unlike the LNURL routes, it answers a problem as the other provider routes do (`invalid` 400, `declined` 409, `unavailable` 503, [12-swaps.md](12-swaps.md)).

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `code` | string | yes | The wallet's code, as text. |
| `payment` | object | no | A payment ([05-payments.md](05-payments.md#the-payment), "The payment") of at least `bound_name_fee_msat` of `Donations` to the provider's `address`. Needed for a new name when that fee is above zero. Left out of the body when there is none; a payment sent when the fee is zero is ignored and nothing is taken. |

The note of the payment MUST prove the payer's code ([15-delivery.md](15-delivery.md#the-proof-of-the-payers-code)): the provider opens the note with its own scan key and the payment's proposal, takes the code it proves as the payer's, and requires that its name (the derivation above) is the name of `code`. Only the wallet of that code can make such a note, so a hub that saw the payment cannot spend it on a name of its own. The payment is not taken for any other code. A payment with no note, a note that does not open, or a note with no code or with a code it does not prove, is refused as below.

The provider checks, in this order:

| # | Check | Answer |
| --- | --- | --- |
| 1 | The provider serves names. | `declined` |
| 2 | `code` parses (version 0) and is of its network. | `invalid` |
| 3 | The name is registered to this code already: answer it, taking nothing (a given `payment` is not looked at). | the name |
| 4 | The name is registered to another code (the text differs). | `invalid` |
| 5 | If a fee is due, in this order: a `payment` is given; the provider can open it; it pays at least the fee; its note proves a code whose name is the name of `code`. | `declined`, nothing taken |
| 6 | The payment is not bound to another name. A payment bound to this name resumes at 8, past 7. | `declined` |
| 7 | Fewer than 100,000 names are registered (`MAX_NAMES`), and, if the source is known, fewer than 8 were registered from the same source in the last 3600 seconds (**Reference default** for the 8 and the window). The limits apply to a free name too. | `unavailable`, nothing taken |
| 8 | The provider binds the payment to the name, then takes it. | `unavailable` if the payment could not be taken yet |
| 9 | It registers the name. | `invalid` if another code holds it |

The answer, `Named`, is `{"name": "<16 hex digits>"}`, the name of the code. The same request again, and the same payment again, answer the same name and take nothing twice: a payment bound to a name stays bound to it whatever happens next, so a failure after check 8 is recovered by asking again with the same payment. A different payment for a name already registered is not taken (check 3).

## What a client checks of a provider

**Reference:** `crates/licash-wallet/src/swaps.rs` (`terms`, `require_points`, `SwapLimits`, `fresh_terms`, `swap_quote`), `crates/licash-wallet/src/disputes.rs` (`Wallet::witness`), `crates/licash-wallet/src/market.rs` (`rank`), `apps/nostr/src/wallet.rs` (`providers_found`)

Before it uses a provider a client MUST:

1. Bind the provider's URL to its announcement when it found it on Nostr: fetch `GET /v1/swaps/info` and check that `nostr` equals the announcing key, before it sends the provider anything else ([14-discovery.md](14-discovery.md#binding)). A provider that names no key is never bound. A provider given by URL directly needs no announcement.
2. Name hubs by address. A swap is between two hubs the client already trusts, each listed in the provider's `hubs` by its address: the client MUST NOT take a hub from a provider's word.
3. Compare what the provider says of each hub's keysets with what it keeps of that hub. A `pinned` that lists the same keysets (in any order) confirms them, and an absent `pinned` proves nothing either way. A `pinned` that lists others and whose proof verifies as the hub's own ([The info document](#hubs)) is the hub's word that it told two parties two lists: the client keeps it as a dispute of the hub, and does not use the provider for that swap if the hub is the one swapped to. A `pinned` that lists others without a proof that verifies is the provider's word alone, which proves nothing of the hub: the client does not use the provider for that hub. **Reference default:** the reference wallet makes this comparison when it quotes a swap (`swap_quote`), and does not bring notes to a hub it holds disputed, and takes notes out of one.
4. Check the terms: `address` is neither of the two hubs' addresses; both hubs are listed in `hubs`; $`\mathit{min\_msat} \le \mathit{amount} \le \min(\mathit{max\_msat}, \mathtt{hubs[to].max\_msat})`$; both hubs follow a chain (their infos have `locks`); `point-locks` is named by the provider and by both hubs; the fee is what the client agreed; the margin is acceptable; and the client's own lock can be made with the expiry of [The client's lock](#the-clients-lock).
5. Read the info again for each swap it pays for, not a cached one.

**Reference default:** the margin the client accepts at hub `to` is the lesser of 1008 blocks (a week) and 72 blocks beyond $`\max(\mathit{min\_depth}, 1) + \mathit{reaction} + \mathit{window}`$ of the hub's `locks`, which is what the hub's terms force on any provider. The reference wallet reads a provider's info afresh for each swap it makes, and keeps the info of at most 64 providers, 4 MiB in all, for the quotes it shows.

### How the reference wallet chooses among providers

**Reference default:** every provider competes anew each time and none is added or trusted beforehand. For each kind of service (swap, payout, invoice, receive, deposit) the wallet keeps, per provider URL, the operations that were done, those the provider failed after the wallet locked to it, the failures in a row and the refusals in a row. Both counts are halved whenever their sum passes 20.

- The wallet ranks offers by Thompson sampling: a provider's chance $`r`$ of serving is drawn from a Beta distribution of its done and failed operations (its open operations of any kind count as failures, at most 20), and the offer ranks by its cost plus $`\mathit{failure} \times (1 - r) / r`$, $`\mathit{failure}`$ being 1% of the amount (10000 parts per million).
- While a proven provider is offered, at most one provider never proven competes: only for amounts up to 50000 sat, only if it costs no more than the best proven one, and only while no never-proven provider has an operation open. The others of its kind come after the competing ones.
- A provider that failed after a lock is left out for 600 seconds, doubling with each failure in a row, up to 7 days. One that declined before a lock is left out for 60 seconds, doubling, up to 3600 seconds. A refusal caused by a hub, a lock given up or a fee that rose is not counted against a provider.
- The wallet stays with what it chose for one scope (the hubs of a swap) while the provider is still offered, its terms (base fee, parts per million, margin) do not rise, and it has not failed or refused since.
- A provider found on Nostr is asked as [14-discovery.md](14-discovery.md) says.
