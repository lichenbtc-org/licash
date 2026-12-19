# The bridge

This chapter specifies the bridge: a custodial service that keeps accounts funded with notes and pays and takes Lightning payments for Nostr Wallet Connect (NWC) clients out of them. It has three parts: the management API a wallet speaks to a bridge (the info document, the signed request envelope, accounts and every management route), [Nostr Wallet Connect](#nostr-wallet-connect), and [Lightning Addresses and zaps](#lightning-addresses-and-zaps). A reader needs [01-primitives.md](01-primitives.md) for the notation and [04-hub-api.md](04-hub-api.md) for the transport and the problems the bridge shares with the hub. Payments in notes are [05-payments.md](05-payments.md)'s, and their delivery and notes [15-delivery.md](15-delivery.md)'s. The Lightning side of the reference bridge is a swap provider ([12-swaps.md](12-swaps.md)). How a bridge announces itself is [14-discovery.md](14-discovery.md)'s. Test vectors for this chapter are in [vectors/19-bridge.json](vectors/19-bridge.json) and [vectors/19-bridge-export.json](vectors/19-bridge-export.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash-api/src/bridge.rs` (module docs, `Info`), `apps/bridge/src/lib.rs` (module docs, `Bridge`), `apps/bridge/src/api.rs` (`router`)

A bridge is a wallet of its own at one hub. It keeps accounts for people: an account is a key, a balance in msat and a list of NWC connections. The bridge is custodial: the notes are the bridge's, and an account is the bridge's record of what it owes. An account holder trusts the bridge to pay what it owes when asked, to credit what is paid to the account, to apply the limits of its connections, and to answer its NWC clients honestly. A holder does not trust it with a secret: its account key is derived per bridge and never leaves the wallet, and a signed request is good for one bridge, one route and a few minutes.

| Party | Role here |
| --- | --- |
| Wallet | The account holder's software. Holds the account key, signs each management request, tops up the account in notes. |
| Bridge | Keeps the accounts, answers the management API, serves NWC and Lightning Addresses. |
| NWC client | An app the account holder connects to its account: it pays and takes invoices over Nostr through the bridge, within the limits of its connection. |
| Hub | The hub the bridge's wallet holds its notes at, named in `hub` of the info. Payments in notes between wallet and bridge are made through it. |
| Lightning | Reached by the bridge through a swap provider, which pays and takes Lightning payments against notes at the hub. |

Setting up an account and a connection:

```text
wallet                                 bridge                                    NWC client
   | GET /v1/bridge/info                  |                                           |
   |------------------------------------->| info: hub, nostr key, relays, limits      |
   | derive account key from seed         |                                           |
   | and info.nostr                       |                                           |
   | POST /v1/bridge/register (signed)    |                                           |
   |------------------------------------->| account (balance 0)                       |
   | POST /v1/bridge/deposit (signed)     |                                           |
   |------------------------------------->| hub, code (where to pay)                  |
   | pay the code in notes at the hub,    |                                           |
   | note = "licash bridge deposit <key>" |                                           |
   | POST /v1/bridge/deposit              |                                           |
   | (signed, with the payment)           |                                           |
   |------------------------------------->| credited                                  |
   | POST /v1/bridge/connect (signed)     |                                           |
   |------------------------------------->| connection and its NWC URI (shown once)   |
   |-- hand the URI to the client --------+------------------------------------------>|
   |                                      |<-- NWC requests over Nostr relays --------|
```

## Transport and problems

**Reference:** `apps/bridge/src/api.rs` (`router`, `MAX_BODY`, `DEPOSIT_BODY`, `MAX_DEPOSITING`, `MAX_SERVING`, `Failure`), `apps/bridge/src/lib.rs` (`Error::problem`), `crates/licash-api/src/lib.rs` (`Code`, `Problem`), `apps/serve/src/shed.rs`, `apps/serve/src/cors.rs`

The bridge's HTTP API is the hub's ([04-hub-api.md](04-hub-api.md#transport), Transport): base URL, JSON bodies and answers, cross-origin reads, the shape of a problem and the reading of a peer's message are as there. What differs:

- The info document is a GET of `/v1/bridge/info`. Every other management route is a POST whose body is a signed request ([Signed requests](#signed-requests)), with `Content-Type: application/json`. A body without that content type, that is not JSON, that lacks a field of the envelope, has one of another type or holds hexadecimal that does not decode is refused as `invalid` (400).
- Nothing is authorized by a cookie, a header or an address: each request carries its signature in its body. Every answer carries `Access-Control-Allow-Origin: *`, and a preflight is answered as the hub's.
- A bridge's public URL may carry a path prefix, which a proxy in front of the bridge removes. A route is requested after the prefix, and the path that is signed is the route's alone, as this chapter's tables give it.
- `GET /health` answers 200 with the text `ok`, and is never shed.
- **Reference default:** a body is at most 64 KiB (65536 bytes), except that of `deposit`, at most 2 MiB (2097152 bytes). A longer body is refused as `invalid` (400). A body must arrive within 60 seconds of its request's head.
- **Reference default:** at most 256 requests are served at once, besides at most 8 deposits at once. A request past these is shed at once with `unavailable` (503) and the message "the bridge is too busy now".

A bridge answers three codes, with the statuses of the hub:

| Code | Status | Meaning here |
| --- | --- | --- |
| `invalid` | 400 | The request does not decode or verify: the envelope, its signature or time, the request inside it, a replay, or an argument the account cannot make right by waiting (an amount, a name, a key, a code). |
| `declined` | 409 | A refusal for the account's reasons: no account of this key, not this account's connection or payment, a balance too small, a limit, a bridge frozen, a payment that failed, a payment under way. |
| `unavailable` | 503 | The bridge, its wallet, its hub or its provider cannot serve now: a client may ask again later with a new request. |

A client MUST decide by `code`. The messages of `declined` start with a word that says why (`unauthorized:`, `restricted:`, `insufficient balance:`, `over the limit:`, `not found:`, `payment failed:`, `under way:`), and a frozen bridge answers "the bridge's notes were exported: it pays nothing out"; these are for people. **Reference default of the reference wallet:** it reads `declined` as the answer to `account` as "no account of this key here". Any other body that is not a problem, with a status that is not 2xx, reads as `unavailable`.

Amounts are msat, whole numbers, as [01-primitives.md](01-primitives.md) has them. The names of fields that hold an amount of notes end in `_msat` (`amount_msat`, `base_msat`, `locked_msat`); the other amounts (`balance`, `reserved`, `amount`, `fee`, `max_balance`, `max_payment`, `spent`, `credits`) are msat too.

## The info document

**Reference:** `crates/licash-api/src/bridge.rs` (`INFO`, `Info`), `apps/bridge/src/lib.rs` (`Bridge::info`, `Bridge::receiving`), `apps/bridge/src/lnurl.rs` (`domain`), `crates/licash-wallet/src/bridges.rs` (`add_bridge`, `adopt_bridge`, `nostr_key`), `apps/nostr/src/wallet.rs` (`bridges_found`)

`GET /v1/bridge/info` answers a JSON object without any authentication.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `name` | string | no | What the operator calls the bridge. |
| `network` | string | yes | The network of its hub, by name ([01-primitives.md](01-primitives.md#networks), Networks). |
| `hub` | string | yes | The URL of the hub its wallet holds notes at, and is paid at. One hub. |
| `nostr` | `hex(32)` | yes | The x-only Nostr key its NWC service answers as. It is also the key that signs its announcement ([14-discovery.md](14-discovery.md)), and what an account key derives from ([The account key](#the-account-key)). |
| `relays` | array of string | yes | The relay URLs its NWC service listens on. |
| `open` | boolean | yes | Whether anyone may register an account (`true`), or only its owner, once, with a pairing code (`false`). |
| `max_balance` | integer | no | The most an account may hold, msat. Absent: not bounded. |
| `max_payment` | integer | no | The most one payment may be, msat. Absent: not bounded. |
| `receive_fee` | object | yes | The fee the bridge's swap provider takes for a payment over Lightning to an account, out of its amount: `{"base_msat": u64, "ppm": u64}`, the `fee` of the provider's receive terms ([12-swaps.md](12-swaps.md#receiving-over-lightning), Receiving over Lightning). It is `base_msat` plus `ppm` parts per million of the amount moved, the second part rounded up to the msat. |
| `lightning_address` | string | no | The domain (host, and port if any, in lowercase) of the bridge's Lightning Addresses, if it serves them. |

A reader MUST ignore fields it does not know. A bridge answers `unavailable` to this route while it names no swap provider or knows no receive terms from its provider for its hub (its `receive_fee` is its provider's), so that a client that gets the document gets all its required fields. A bridge learns the terms when it first asks its provider, which it does when it makes an invoice and in each round that follows its payments, so a document may be refused for a short while after the bridge starts.

A wallet binds a bridge it found announced as [14-discovery.md](14-discovery.md), Binding, says: it gets this document from each announced URL, and the URL is bound only when `nostr` equals the announcing key, ignoring case. Before it signs anything for a URL, a wallet also checks:

1. `network` is the wallet's network.
2. `nostr` is 64 hexadecimal digits.
3. If the wallet keeps the URL already (it added the bridge before), the key it kept equals `nostr`. A document that names another key at a kept URL is refused and nothing is signed, because the account key derives from `nostr` and a request signed for another bridge's key would be signed under an account that bridge never made.

**Reference default:** the reference wallet adds a bridge only at an `https://` URL or one of an onion service or this machine, unless its user allows plain HTTP; it offers an announced bridge only when its info says `open` is `true` and its network is the wallet's, those at a hub the wallet trusts first, then the lowest `receive_fee` on 10,000 sat, ties at random. The `receive_fee` is ranking information and nothing the wallet relies on.

The bridge's own `max_balance` and `max_payment` are applied as [Balances, fees and limits](#balances-fees-and-limits) says.

## The account key

**Reference:** `crates/licash-wallet/src/code.rs` (`CodeKeys::from_seed`), `crates/licash-wallet/src/bridges.rs` (`Wallet::bridge_secret`, `Wallet::bridge_key`), `crates/licash/src/crypto.rs` (`tagged_hash`)

An account is a key: an x-only key ([01-primitives.md](01-primitives.md)) that signs each request. The bridge knows an account by this key alone. It has no other identifier, no name and no password, and a key that signs requests for a bridge that has no account of it is refused until it registers.

A wallet MAY draw its account keys any way it likes. A wallet that is to find its accounts again from its seed derives them like the reference. With $`\mathit{seed}`$ the wallet's 32-byte seed (the one its owner roots derive from, [02-notes.md](02-notes.md)) and $`\mathit{nostr}`$ the 32 bytes of `info.nostr`:

```math
\begin{aligned}
\mathit{bridges} &= \mathrm{TH}(\texttt{"licash/bridges/seed"}, \mathit{seed}) \\
\mathit{secret} &= \mathrm{TH}(\texttt{"licash/bridge/account"}, \mathit{bridges}, \mathit{nostr}) \\
\mathit{key} &= \text{the x-only key of } \mathit{secret}
\end{aligned}
```

$`\mathit{secret}`$ is read as a scalar, which MUST be nonzero and below $`n`$; a wallet refuses a bridge for which it is not (the probability is negligible). The tags are the ASCII bytes of `licash/bridges/seed` and `licash/bridge/account`, $`\mathit{bridges}`$ and $`\mathit{nostr}`$ are 32 bytes each, and $`\mathit{seed}`$ is 32 bytes, so every input has a fixed length. The signer negates the secret if its point has an odd $`y`$, as BIP340 does ([01-primitives.md](01-primitives.md#signing), Signing).

Because $`\mathit{nostr}`$ is an input and the URL is not, one wallet has a different key at each bridge and the bridges cannot tell that a key is the same wallet's, and a bridge that moves to a new URL under the same Nostr key keeps its accounts. A bridge that changes its Nostr key is a new bridge to every wallet.

## Signed requests

**Reference:** `crates/licash-api/src/bridge.rs` (`Signed`, `Signed::digest`, `Signed::verify`, `audience`, `MAX_SKEW`), `apps/bridge/src/api.rs` (`Shared::open`, `Seen`, `Admitted`), `apps/bridge/src/store.rs` (`Request::remember`), `crates/licash-wallet/src/bridges.rs` (`bridge_send`)

Every route but `info` takes a signed request as its body. The envelope is a JSON object:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `key` | `hex(32)` | yes | The account key: the x-only key that signed. A writer writes lowercase hexadecimal; a bridge reads either case. |
| `audience` | string | yes | The URL of the bridge it is for, as [Audience](#audience) writes it. |
| `at` | integer | yes | Unix seconds when it was signed (a signed 64-bit integer). |
| `request` | string | yes | The route's request, as JSON text (the string holds the JSON, it is not a nested object). Exactly these bytes are signed. |
| `signature` | `hex(64)` | yes | BIP340 signature by `key` over the digest below. |

### Audience

The audience is the bridge's URL as the wallet and the bridge write it. A writer takes the URL, removes surrounding whitespace and every trailing `/`, splits it at the first `://`, and writes `scheme://authority` followed by the rest of the URL (a path prefix, if any) unchanged, where the ASCII letters of the scheme and of the authority (host, and port if any) are in lowercase and every other character is as it is (`https://BÜCHER.example` is written `https://bÜcher.example`). The scheme MUST be `http` or `https`, the authority MUST NOT be empty, and the URL MUST NOT hold whitespace, a control character or any of `?`, `#`, `@` and `\`: a URL that fails any of these has no audience. A bridge keeps the audiences of its public URLs, and compares the field `audience` of a request to them byte for byte: it does not normalize what it reads.

### The digest

```math
\mathit{digest} = \mathrm{TH}(\texttt{"licash/bridge/request/v2"}, \mathit{audience}, \texttt{0x00}, \mathit{path}, \texttt{0x00}, \mathrm{BE64}(\mathit{at}), \mathit{request})
```

| Field | Size | Value |
| --- | --- | --- |
| tag | 24 | The ASCII bytes of `licash/bridge/request/v2`. |
| `audience` | variable | The UTF-8 bytes of the `audience` field. |
| separator | 1 | `0x00`. |
| `path` | variable | The UTF-8 bytes of the route's path, such as `/v1/bridge/register`, with no URL prefix and no query. |
| separator | 1 | `0x00`. |
| `at` | 8 | $`\mathrm{BE64}(\mathit{at})`$: the integer as a signed 64-bit value, big-endian, two's complement. |
| `request` | variable | The UTF-8 bytes of the `request` string, to its end. |

Total: $`34 + \mathrm{len}(\mathit{audience}) + \mathrm{len}(\mathit{path}) + \mathrm{len}(\mathit{request})`$ bytes hashed, with no length prefix: the two separators end the first two parts, and `request` ends the input. The signature is BIP340 over the 32 bytes of the digest, by the key of `key` ([01-primitives.md](01-primitives.md#signatures), Signatures).

### Checks, in order

A bridge makes these checks, and answers the first that fails:

| # | Check | Problem |
| --- | --- | --- |
| 1 | The body is JSON of content type `application/json`, an object with the five fields of the right types, `key` and `signature` hexadecimal of any width and either case. | `invalid` |
| 2 | `audience` is one of the audiences of the bridge's public URLs. A bridge with no public URL answers none. | `invalid` |
| 3 | `at` differs from the bridge's clock by at most 300 seconds (`MAX_SKEW`), either way. | `invalid` |
| 4 | `key` is 32 bytes, `signature` is 64 bytes. | `invalid` |
| 5 | The signature verifies for the digest of the envelope's own `audience`, `at` and `request` and the path the request was POSTed to. | `invalid` |
| 6 | `request` parses as the JSON of the route's request ([Routes](#routes)). A field it does not know is ignored; a required field it lacks or one of another type is refused. | `invalid` |
| 7 | In this order: `at` is not before the time this run of the bridge started (the first form of the memory below); the signature has not been answered before. | `unavailable` (signed before the run started), `invalid` (answered before) |
| 8 | At most 256 signatures of this key are kept, and not more than the bridge keeps in all. | `unavailable` |
| 9 | Unless the route is `register`: the key has an account. | `declined` |
| 10 | Unless the route is `register`: the request is recorded durably, in this order: `at` is not before the durable floor, if the bridge has one; `at` plus 300 seconds is not before the bridge's clock; the signature is not recorded already. | `unavailable` (before the floor), `invalid` (too old, or recorded) |

The reference messages for 7 to 10 are "signed before the bridge started: sign it again in a moment", "a request answered already", "too many requests of this key lately: try again in a few minutes", "too many requests lately: try again in a few minutes", "no account of this key: register first", "bridge upgraded: sign a new request after the first five minutes" and "a request too old". Check 10 refuses "too old" only on a clock race after check 3 passed.

### Replay

A bridge MUST answer a signature once. It answers a second request that carries a signature it has answered with `invalid` (check 7 or 10), whether the first was a success or a refusal, so a client that did not see the answer MUST repeat the request as a new one: signed again, with a current `at`. The routes below say what a new request that repeats an old one answers. A bridge keeps what it needs to refuse a replay for as long as the request could pass the time window (check 3), and then for as long again.

**Reference default:** a signature is kept in memory as the first 16 bytes of the SHA-256 of its 64 bytes for twice 300 seconds after its `at`, at most 256 for one key, with room for every account the bridge may hold and for those of keys that hold none being served. The memory lives while the bridge runs, so the bridge refuses a request whose `at` is before the start of the run as `unavailable` (a restart makes a client sign again). A signature is also recorded, as its SHA-256, in the bridge's records until `at` plus 300 seconds, in the same transaction that takes the request, and survives a restart. When the bridge's records were upgraded from the version that kept none, the bridge sets a durable floor of the upgrade time plus 301 seconds and refuses requests whose `at` is before it as `unavailable`; a new bridge has none. A signature of a key that holds no account is not kept: a request of such a key is refused except `register`, and a `register` that failed may be asked again.

A request refused by checks 1 to 6 changes nothing and keeps nothing. Once a request has passed check 10 it is spent, and whatever the route then answers, including a refusal, a new request is needed to try again. For `register` the record is made in the same transaction as the registration, so a registration that is refused leaves none and may be asked again.

## Routes

**Reference:** `crates/licash-api/src/bridge.rs` (paths and request types), `apps/bridge/src/api.rs` (`router`, the handlers)

Every route is a POST of a signed request to the path in the table, except `info`. The `request` column names the JSON object inside the envelope's `request` string, and `{}` is an empty object.

| Path | Request | Answer | Section |
| --- | --- | --- | --- |
| `GET /v1/bridge/info` | none | Info | [The info document](#the-info-document) |
| `/v1/bridge/register` | `{"pairing"?}` | Account | [register](#register) |
| `/v1/bridge/account` | `{}` | Account | [account](#account) |
| `/v1/bridge/connect` | Connect | Connected | [connect](#connect) |
| `/v1/bridge/revoke` | `{"key"}` | Connection | [revoke](#revoke) |
| `/v1/bridge/top-up` | `{"amount"}` | Invoice | [top-up](#top-up) |
| `/v1/bridge/withdraw` | `{"invoice","max_fee"?}` | Payment | [withdraw](#withdraw) |
| `/v1/bridge/deposit` | `{"amount_msat","payment"?}` | Deposited | [deposit](#deposit) |
| `/v1/bridge/payout` | `{"id","amount_msat","code"}` | PaidOut | [payout](#payout) |
| `/v1/bridge/dust-donation` | `{"id","amount_msat"}` | DustDonated | [dust-donation](#dust-donation) |
| `/v1/bridge/username` | `{"username"?}` | Account | [username](#username) |
| `/v1/bridge/zap-key` | `{"zap_key"?}` | Account | [zap-key](#zap-key) |
| `/v1/bridge/export` | `{}` | Exported | [export](#export) |

In every route below, the checks of [Signed requests](#signed-requests) come first, and "checks" lists what the route adds, in order. A route that changes an account re-checks in the same transaction that the key still manages the account, and answers `declined` ("the account was handed to another key meanwhile") if it does not (see [register](#register)). A route that pays out or asks for an invoice answers `declined` with the frozen message once the bridge is frozen ([export](#export)); a payment in notes handed to [deposit](#deposit) is still credited.

### The shared objects

**Account**:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `balance` | integer | yes | What the account holds and may spend now, msat. |
| `reserved` | integer | yes | What is held for payments under way, msat, already taken out of `balance`. |
| `connections` | array of Connection | yes | Every connection the account made, revoked and expired included, oldest first. |
| `activity` | array of Activity | yes | The newest payments, invoices, payouts, deposits and donations, newest first, at most 50. |
| `lightning_address` | string | no | `username@domain`, if the account has a username and the bridge serves addresses. |
| `zap_key` | `hex(32)` | no | The Nostr key the account's address takes zaps for. |
| `withdrawable` | integer | no | The most a payout would pay now, msat, its fee on top within the balance; absent when none can be paid, when the bridge cannot quote, or when it is frozen. |
| `dust` | integer | no | The whole balance, msat, when it may be given away by [dust-donation](#dust-donation); absent otherwise and when frozen. |

**Connection** (what [connect](#connect) makes):

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `key` | `hex(32)` | yes | The connection's client key (x-only), that the NWC client signs as. |
| `name` | string | yes | What the owner calls it. |
| `permissions` | array of string | yes | `pay` and `receive`, in that order, those it has. |
| `max_payment` | integer | no | The most one payment of it may be, fees included, msat. |
| `budget` | object | no | `{"amount": u64, "period": string}`: the most it pays in each period, fees included, msat. `period` is `daily`, `weekly`, `monthly`, `yearly` or `never`. |
| `spent` | integer | yes | Paid in the budget's current period, msat, with payments under way (what is held for them) and their fees, and what earlier failed attempts of a retried payment cost. |
| `expires_at` | integer | no | Unix seconds. |
| `revoked` | boolean | yes | Whether it was revoked. |
| `created_at` | integer | yes | Unix seconds. |

A period lasts 1 day, 7 days, 30 days or 365 days (86400 seconds each), counted from `created_at`; the current period starts at `created_at` plus the whole periods elapsed since. `never` is a period that never ends: `spent` counts everything since `created_at`.

**Activity**:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `direction` | string | yes | `incoming` or `outgoing`. |
| `state` | string | yes | `pending`, `settled`, `failed` or `expired`. |
| `hash` | string | yes | Lightning: the payment hash, hex. A payout, a deposit or a donation: its id, hex. |
| `invoice` | string | yes | The BOLT11 invoice; the empty string for a payout, a deposit or a donation. |
| `amount` | integer | yes | What the invoice asks, or the amount in notes, msat. |
| `fee` | integer | yes | Outgoing: what was paid on top, once settled, else 0. Incoming: what was kept of it (`amount` less what was credited), 0 for a deposit. |
| `connection` | `hex(32)` | no | The key of the connection it went over, if any. |
| `description` | string | no | The invoice's description, if it holds one; `Dust donation` for a donation. |
| `preimage` | `hex(32)` | no | The preimage of a settled outgoing Lightning payment. |
| `failure` | string | no | Why it failed. |
| `created_at` | integer | yes | Unix seconds. |
| `settled_at` | integer | no | Unix seconds, of a settled one. |
| `dust_donation` | boolean | no | `true` for a donation, left out otherwise. |

### register

**Reference:** `apps/bridge/src/lib.rs` (`Bridge::register_request`, `Bridge::most_accounts`)

Makes the signing key's account. Request: `{"pairing": string}`, `pairing` optional. Answer: the Account, as [account](#account).

Checks, in order:

1. The key has an account already: the answer is that account, and nothing else is checked or changed. Registering again answers the same account.
2. The bridge is open: it keeps fewer accounts than its most, or `declined` (over the limit). If it limits registrations in an hour, fewer than that were made in the last 3600 seconds, or `declined`. It makes the account with balance 0.
3. The bridge is not open: `pairing`, with surrounding whitespace removed, equals the bridge's pairing code, compared without stopping at the first different byte, or `declined` (unauthorized). The code is then used up. The bridge makes its owner's account, or, if it has an account already, hands that account (balance, connections, history) to the signing key: the key it had before has no account from then on. A bridge that is not open has at most one account, its owner's, and a renewed code hands it to whoever registers with it next.

**Reference default:** an open bridge keeps 10,000 accounts at most, unless its operator sets another, and registers 60 accounts in any hour, unless its operator sets another.

### account

**Reference:** `apps/bridge/src/lib.rs` (`Bridge::account`), `apps/bridge/src/notes.rs` (`withdrawable`, `fit`), `apps/bridge/src/dust.rs` (`offered`)

Reads the account, and changes nothing. Request: `{}`. Answer: the Account. The checks are the envelope's (a key without an account: `declined`). It is the way a wallet tells whether it has an account without making one.

`withdrawable` is the bridge's estimate of the largest `amount_msat` of a [payout](#payout) that, with the hub's fee on spending it, fits the balance, and is at most `max_payment` if the bridge states one. A payout of it can still be refused if the fee moves.

### connect

**Reference:** `apps/bridge/src/lib.rs` (`Bridge::connect`, `MAX_CONNECTIONS`), `crates/licash-api/src/bridge.rs` (`Connect`, `DEFAULT_BUDGET`)

Makes an NWC connection of a fresh key the bridge draws. Request:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `name` | string | yes | What to call it. After trimming, 1 to 64 characters, none a control character. |
| `permissions` | array of string | yes | `pay`, `receive` or both. Not empty. |
| `max_payment` | integer | no | The most one payment may be, fees included, msat. |
| `budget` | object | no | `{"amount": u64, "period": string}` as in Connection. Absent: a connection that may pay gets `{"amount": 10000000, "period": "weekly"}` (10,000 sat a week, `DEFAULT_BUDGET`), so that no connection is unlimited by forgetting to ask; one that only receives gets none. An owner asks for no limit with `never` or a very large amount. |
| `expires_at` | integer | no | Unix seconds after which the connection is not live. Not checked to be in the future. |

Answer: `{"connection": Connection, "uri": string}`. `uri` is the connection string of NWC ([Nostr Wallet Connect](#nostr-wallet-connect)); it carries the connection's secret, which the bridge keeps no copy of, and it is shown once.

Checks, in order: `name` (`invalid`); `permissions` not empty (`invalid`); the bridge names at least one relay and each parses as a relay URL (`unavailable`); the account has made fewer than 256 connections, revoked and expired ones counting (`declined`, over the limit). Repeating the request makes another connection.

### revoke

**Reference:** `apps/bridge/src/lib.rs` (`Bridge::revoke`)

Revokes a connection for good: its client is refused from then on. Request: `{"key": string}`, the connection's client key as 64 hexadecimal digits in either case. Answer: its Connection, `revoked` true.

Checks, in order: `key` is 32 bytes of hex (`invalid`); the account has a connection of that key (`declined`, not found). Revoking again answers the same connection, with the time of the first revocation kept.

### top-up

**Reference:** `apps/bridge/src/lib.rs` (`Bridge::top_up`, `Bridge::receive`, `Bridge::admit_invoice`, `Bridge::follow_receipt`), `crates/licash-api/src/bridge.rs` (`TopUp`, `Invoice`)

Asks for a Lightning invoice that credits the account once it is paid, through the bridge's provider ([12-swaps.md](12-swaps.md)): the payer pays the provider over Lightning, the provider pays the bridge's wallet in notes at the bridge's hub ([05-payments.md](05-payments.md)), and the bridge credits the account what its wallet received. Request: `{"amount": u64}`, msat, the amount the invoice asks. Answer:

| Field | Type | Meaning |
| --- | --- | --- |
| `invoice` | string | The BOLT11 invoice, asking exactly `amount` msat, with the description `Top-up`. |
| `hash` | string | Its payment hash, hex. |
| `amount` | integer | What it asks, msat. |
| `credits` | integer | What the account is credited once it is paid, msat: the largest $`x`$ such that $`x`$ plus the provider's fee on $`x`$ (`receive_fee` of [The info document](#the-info-document)) is at most `amount`. |
| `expires_at` | integer | Unix seconds when the invoice expires. |

Checks, in order: the bridge is not frozen (`declined`); the account has fewer than 256 invoices pending and unexpired, those being made counting (`declined`, over the limit); if the bridge states `max_balance`, the balance, plus what the account's pending invoices would credit, plus what its payments under way hold, plus the invoices being made, plus `amount`, is at most `max_balance` (`declined`, over the limit); the bridge knows its provider's terms (`unavailable`); its provider makes the invoice (a refusal of the provider's: `invalid` if the bridge's wallet rejects the request, else `declined` or `unavailable` by what the wallet answers). The bridge's wallet rejects the request as `invalid` when the provider does not name the feature `receive-exact`, when `credits` would be 0, and when `credits` is below the provider's least or above its most for receiving at the bridge's hub: the `min_msat` of its receive terms, and the lesser of their `max_msat` and what the provider holds at that hub now. Those limits are the provider's ([12-swaps.md](12-swaps.md#receiving-over-lightning), Receiving over Lightning), and they bound `credits`, not `amount`.

The invoice is pending until the bridge's wallet claims its payment: then it is `settled` and the account is credited what the wallet received (`credits`), or it is `expired` if it was canceled or expired, and nothing is credited. Each request makes a new invoice. The activity of the account lists it as `incoming`, with `fee` equal to `amount` less what was credited.

### withdraw

**Reference:** `apps/bridge/src/lib.rs` (`Bridge::withdraw`, `Bridge::pay`, `Bridge::wait`, `Bridge::follow_payment`, `Bridge::decide_by`, `PAY_WAIT`), `apps/bridge/src/store.rs` (`decide_payment`, `Payment::fee`), `crates/licash-api/src/bridge.rs` (`Withdraw`, `Payment`)

Pays a BOLT11 invoice out of the account, over Lightning, through the bridge's provider ([12-swaps.md](12-swaps.md)): the bridge's wallet locks notes at its hub to the provider against the invoice's payment hash ([06-locks.md](06-locks.md)), and the provider pays the invoice. Request:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `invoice` | string | yes | A BOLT11 invoice with an amount, not expired. |
| `max_fee` | integer | no | The most the payment may cost on top of the invoice's amount, msat: the provider's fee and the hub's on the lock, in all. |

Answer: a Payment:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `state` | string | yes | `pending`, `settled` or `failed`. |
| `hash` | string | yes | The payment hash, hex. |
| `amount` | integer | yes | The invoice's amount, msat. |
| `fee` | integer | yes | What it cost on top, msat, when settled (the account's cost less `amount`), else 0. |
| `preimage` | `hex(32)` | no | The preimage, when settled. |
| `failure` | string | no | Why it failed. |

Checks, in order:

1. The bridge is not frozen (`declined`).
2. The invoice decodes (`invalid`), has an amount above 0 (`invalid`) and is not expired (`invalid`).
3. The amount is at most `max_payment` if the bridge states it (`declined`, over the limit). The fee is not counted here.
4. The invoice is not being paid at this moment (`declined`, under way).
5. A payment of this payment hash exists that has not failed: if another account made it, `declined` (restricted); if this account's, the answer is that payment as it stands (below). One that failed is not held against any account, and a new attempt is made.
6. The balance is at least the amount (`declined`, insufficient). Then the bridge asks its provider and hub the fee: the bridge names a provider and the quote succeeds (`unavailable`, or the wallet's refusal), and the fee is at most `max_fee` if given (`declined`, over the limit).
7. The balance is at least the amount plus the fee (`declined`, insufficient).

Then the bridge takes the amount plus the fee out of the balance and holds it as `reserved`, and sends the payment, with the fee as its limit. A payment is decided by its lock: paid, it is `settled` and costs what the lock cost (the amount plus the fees paid); refunded or given up, it is `failed` and costs only what the refund cost, if anything; no lock made, it is `failed` and costs nothing. What was held beyond the cost goes back to the balance. A payment not decided stays `pending`, and the bridge follows its lock until it is paid or refunded.

The bridge waits for the payment to be decided before it answers, and answers `pending` if it is not decided in time. **Reference default:** it checks every second and waits 60 seconds. Repeating the request with the same invoice (a new signed request) answers the payment as it stands: `pending` while under way, or its final state, and never charges twice. A failed payment asked again is a new attempt, which holds and charges again.

### deposit

**Reference:** `apps/bridge/src/notes.rs` (`Bridge::deposit`), `crates/licash-api/src/bridge.rs` (`Deposit`, `Deposited`, `Credited`, `deposit_note`, `is_deposit_note`), `crates/licash-wallet/src/bridges.rs` (`top_up`, `tell_deposit`)

Credits the account notes paid to the bridge at its hub, without Lightning. It has two forms, which are two requests of the same route. Request:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `amount_msat` | integer | yes | Without `payment`: the amount to be paid, msat. With `payment`: required by the request's shape but not read. |
| `payment` | object | no | The payment of notes made to the bridge's code: a `Payment` object ([05-payments.md](05-payments.md#the-payment), The payment). |

Answer: `{"hub": string, "code": string, "credited"?: {"id": string, "amount": integer}}`:

| Field | Type | Meaning |
| --- | --- | --- |
| `hub` | string | The hub the bridge is paid at: `hub` of the info. |
| `code` | string | The bridge's Licash code at its hub ([16-codes.md](16-codes.md)): where to pay, naming the hub, an address and a mailbox. Of the network of the bridge. |
| `credited` | object | Present once a payment was credited: `id` is the payment's proposal id ([05-payments.md](05-payments.md)) in hex, `amount` what it credited, msat. |

The bridge answers `unavailable` if it has no code at its hub. Without `payment` the request asks where to pay: checks, in order: the bridge is not frozen (`declined`); `amount_msat` is above 0 (`invalid`); and the deposit would fit `max_balance` as for a [top-up](#top-up) (`declined`, over the limit). The answer holds `hub` and `code`.

The payer then pays the code `amount` in notes ([05-payments.md](05-payments.md)), with a payment note ([15-delivery.md](15-delivery.md)) whose text is exactly:

```text
licash bridge deposit <key>
```

with `<key>` the 64 lowercase hexadecimal digits of the account key. The note is sealed so that only the payer and the bridge can read it, and so no one else, the hub included, can have the bridge credit an account of their choice. The payer then POSTs the request again with `payment` set to the `Payment` object.

With `payment`, checks, in order:

1. The bridge's wallet opens the payment and it pays the bridge something (`invalid` or `unavailable`, by what the wallet answers). The payment id is the proposal id.
2. The payment has not been credited already to this account: if it has not, the deposit would fit `max_balance` (`declined`, over the limit). A refusal here takes nothing: the payer may hand the payment over again once there is room. A payment taken before and credited to no account is admitted like a new one.
3. The bridge takes the notes, once, whatever the payment says next: they are the bridge's from here.
4. The payment's note is the text above for this key. If it names no account, or another, the answer is `declined` (unauthorized) and the notes stay the bridge's, credited to no account.
5. The payment id has not been credited to another account (`declined`, restricted).

The bridge then credits the account the amount the payment paid it, once by its id: repeating the request answers the same `credited` and credits nothing again. The credited amount is what the payee receives under [05-payments.md](05-payments.md): the hub's fee is on top, paid by the payer. This form does not check that the bridge is frozen: a payment is credited after an export too. The activity of the account lists it as `incoming`, `settled`, `fee` 0.

**Reference default of the reference wallet:** it records the top-up before paying, asks `deposit` first without `payment` for the code, pays with the note above, and hands the payment in; a top-up it paid but did not hand in is handed in again before the next one.

### payout

**Reference:** `apps/bridge/src/notes.rs` (`Bridge::payout`, `send_key`, `decide_payout`, `follow_payout`, `paid_out`, `fit`), `crates/licash-api/src/bridge.rs` (`Payout`, `PaidOut`), `crates/licash-wallet/src/bridges.rs` (`withdraw_bridge`)

Pays notes out of the account to a Licash code at the bridge's hub, once ([05-payments.md](05-payments.md), [16-codes.md](16-codes.md)). Request:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `id` | `hex(32)` | yes | An identifier the payer picks, 32 bytes. |
| `amount_msat` | integer | yes | What the payee gets, msat, above 0. |
| `code` | string | yes | The payee's Licash code. |

Answer: PaidOut:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `id` | `hex(32)` | yes | The request's `id`. |
| `state` | string | yes | `pending`, `settled` or `failed`. |
| `amount` | integer | yes | The amount asked, msat. |
| `fee` | integer | yes | What the hub took on top, msat, once settled, else 0. |
| `payment` | object | no | The `Payment` object of what was paid ([05-payments.md](05-payments.md)), for the payee to take, once made. The hub keeps it for the payee too ([15-delivery.md](15-delivery.md)). |
| `failure` | string | no | Why it failed. |

A payout is identified by the account key and the id:

```math
\mathit{send} = \mathrm{TH}(\texttt{"licash/bridge/payout"}, \mathit{key}, \mathit{id})
```

with $`\mathit{key}`$ the 32 bytes of the account key, $`\mathit{id}`$ the 32 bytes of the request's `id`, and the tag the ASCII bytes of `licash/bridge/payout`: 32 bytes out. A bridge MUST make at most one payment for one pair of account key and `id`, so that a request repeated, under any signature, never pays twice, and no account can name another's payout. $`\mathit{send}`$ is the bridge wallet's own idempotency key: the wallet records it with the payment before its hub hears of it and it is never sent to the hub or to the payee, so no peer observes it and another bridge may identify payouts any way it likes. **Reference default:** the bridge decides the payout by what its wallet says of the payment under $`\mathit{send}`$ alone, whatever the call that made the payment returned.

Checks, in order:

1. `id` is 32 bytes of hex (`invalid`).
2. A payout of this $`\mathit{send}`$ is being made at this moment (`declined`, under way).
3. A payout of this $`\mathit{send}`$ exists: the answer is that payout as it stands. Nothing else of the request is read, so a repeated `id` with another amount or code answers the first.
4. The bridge is not frozen (`declined`).
5. `code` parses as a Licash code (`invalid`), is of the bridge's network (`invalid`), and names the bridge's hub among its hubs (`invalid`), since only the notes of that hub are the bridge's to pay.
6. `amount_msat` is above 0 (`invalid`) and at most `max_payment` if the bridge states it (`declined`, over the limit).
7. The balance is at least the amount (`declined`, insufficient). The bridge asks its wallet the fee of spending the amount at the hub, as a payment to a code, with the hub's keeping fee ([05-payments.md](05-payments.md)): the bridge's wallet may hold too little to quote (`unavailable`). The balance is at least the amount plus the fee (`declined`, insufficient).

The bridge then takes the amount plus the fee out of the balance as `reserved`, and the wallet pays the code `amount`, its fee limited to the quote. A payout is settled when the wallet's payment is done: it costs the amount plus the fee the hub charged, and what was held beyond that returns to the balance. It is failed when the wallet gave the payment up, or never made it: the whole hold returns, `failure` says why. A payment not decided stays `pending`. The bridge answers the payout as it stands once it has tried to decide it. Repeating the request with the same `id` follows the payout and answers where it stands. The activity of the account lists it as `outgoing`, `hash` its `id`.

### dust-donation

**Reference:** `apps/bridge/src/dust.rs` (`Bridge::donate_dust`, `offered`, `least_fee`), `crates/licash-api/src/lib.rs` (`DUST_DONATION_MOST`), `crates/licash-api/src/bridge.rs` (`DustDonation`, `DustDonated`)

Gives the whole balance of the account to the bridge's operator, when it is too small to pay out: no payment is made and no fee is charged, since the value stays in the bridge's wallet. Request:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `id` | `hex(32)` | yes | An identifier the owner picks. |
| `amount_msat` | integer | yes | The whole balance, msat: the account's `dust` now. |

Answer: `{"id": string, "amount": integer, "created_at": integer}`: the id, the amount given, msat, and Unix seconds.

Checks, in order:

1. `id` is 32 bytes of hex (`invalid`).
2. A donation of this account under this `id` exists: the answer is that donation, if `amount_msat` equals the amount given, else `invalid`. This is checked before the frozen check, so a repeat answers after a freeze too.
3. The bridge is not frozen (`declined`).
4. `amount_msat` equals what the bridge offers as `dust` now (`invalid`): the balance, when it is above 0, no more than the least fee a payout costs at the bridge's hub (the hub's fee on spending one output, and its keeping fee), and no more than 10 sat (10,000 msat, `DUST_DONATION_MOST`), and nothing is held for payments under way. A bridge that cannot tell the fee offers none.
5. In the transaction that debits it, the key still manages the account and the bridge is still not frozen (`declined`), a donation under this `id` is not found now (else it is answered as in 2), and the balance and the hold are what check 4 read (`invalid`, "the balance changed meanwhile").

The balance is debited to 0 at once. The activity lists the donation as `outgoing`, `settled`, `fee` 0, `dust_donation` true.

### username

**Reference:** `apps/bridge/src/lnurl.rs` (`Bridge::set_username`, `username`, `lightning_domain`), `apps/bridge/src/store.rs` (`set_username`), `crates/licash-api/src/bridge.rs` (`Username`)

Names the account's Lightning Address, or clears the name ([Lightning Addresses and zaps](#lightning-addresses-and-zaps) says what the address serves). Request: `{"username": string}`, `username` optional: absent clears it. Answer: the Account, whose `lightning_address` is `username@domain`.

Checks, in order: the bridge serves Lightning Addresses, that is, `lightning_address` is in its info (`declined`, restricted); the name, after trimming and lowercasing, is 1 to 64 bytes of `a` to `z`, `0` to `9`, `-`, `_` and `.` (`invalid`); no other account has the name (`invalid`, "is taken"). Setting the same name again answers the same account.

### zap-key

**Reference:** `apps/bridge/src/lnurl.rs` (`Bridge::set_zap_key`), `crates/licash-api/src/bridge.rs` (`ZapKey`)

Sets the Nostr key the account's Lightning Address takes zaps for, or clears it: until set, the address takes none. Request: `{"zap_key": string}`, optional: absent clears it. Answer: the Account, whose `zap_key` is the key in lowercase hex.

Checks, in order: `zap_key`, trimmed, is a Nostr public key of 32 bytes in hex (`invalid`). No other check. Setting the same key again answers the same account.

### export

**Reference:** `apps/bridge/src/api.rs` (`export`), `apps/bridge/src/lib.rs` (`Bridge::export_signed`, `export_to`, `owner_alone`), `crates/licash-wallet/src/imports.rs` (`Wallet::export_notes`), `crates/licash-api/src/bridge.rs` (`Exported`)

Freezes a bridge that serves its owner alone for good, and seals its notes to the owner's key, for the owner's wallet to claim them in a recovery of its own should the hub stop cooperating. Request: `{}`. Answer:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `export` | `hex` | yes | The notes of the bridge's wallet, and the refund of each of its unsettled locks, sealed to the account key ([The sealed export](#the-sealed-export)). |
| `notes` | integer | yes | How many notes. |
| `amount_msat` | integer | yes | What they are worth. |
| `locks` | integer | no | How many locks' refunds, 0 if absent. The reference always writes it. |
| `locked_msat` | integer | no | What those are worth, 0 if absent. The reference always writes it. |

Checks, in order:

1. The bridge is not open (`declined`, restricted): an open bridge exports to its operator only.
2. The key is the bridge's owner's, who registered with the pairing code (`declined`, restricted), and the bridge holds no other account (`declined`, restricted).
3. The bridge freezes (a record that stays), and then no payout in notes is under way (`unavailable`), and every payment under way holds a lock (`unavailable`): the owner exports again once they are decided.

From the freeze on the bridge pays nothing out: [withdraw](#withdraw), [payout](#payout), [dust-donation](#dust-donation), the invoices of [top-up](#top-up) and the first form of [deposit](#deposit) answer `declined`. The invoices it made are still taken, and payments in notes are still credited. Repeating the request exports the same notes, and those received meanwhile. The operator unfreezes the bridge, once the owner's wallet has discarded the notes it imported, since a note claimed twice is void in both. A bridge has no route to unfreeze: its operator does it out of band, as above.

### The sealed export

**Reference:** `crates/licash-wallet/src/imports.rs` (`Wallet::export_notes`, `Wallet::seal_notes`, `Wallet::import_notes`, `export_key`, `FORMAT`, `FORMAT_LOCKS`, `HEADER`, `Plain`, `PlainLocks`, `Exported`, `ExportedLock`, `ExportedOutput`), `crates/licash-wallet/src/claims.rs` (`ClaimNote`)

The `export` field is the hex of one sealed message. Any wallet that holds the account secret ([The account key](#the-account-key)) can open it, because it is sealed to the account key with an ephemeral Diffie-Hellman exchange. Layout, in write order:

| Field | Size | Value |
| --- | --- | --- |
| `format` | 1 | `0x03` for notes alone, `0x04` when it holds the refunds of locks. A reader refuses any other value. |
| `source` | 32 | The x-only Nostr key of the bridge (`nostr` of the info). |
| `to` | 32 | The x-only account key it is sealed to. |
| `ephemeral` | 33 | The compressed point $`E = e \cdot G`$ of a fresh random scalar $`e`$. |
| `sealed` | variable | `ChaCha20-Poly1305` (RFC 8439) of the plaintext below, then its 16-byte tag. |

The header is the first 98 bytes (`format`, `source`, `to`, `ephemeral`), and the total is $`98 + \mathrm{len}(\mathit{plaintext}) + 16`$ bytes. The key and the cipher:

```math
\begin{aligned}
\mathit{shared} &= \text{the x coordinate (32 bytes) of } e \cdot \mathrm{lift}(\mathit{to})\text{, the point of x-only key } \mathit{to} \text{ of even } y \\
&= \text{the x coordinate of } \mathit{secret} \cdot E \text{ for the reader, with } \mathit{secret} \text{ the account secret of } \mathit{source} \\
\mathit{key} &= \mathrm{TH}(\texttt{"licash/notes/export"}, \mathit{shared}, \mathit{ephemeral}, \mathit{to}, \mathit{source}) \\
\mathit{sealed} &= \text{ChaCha20-Poly1305}(\mathit{key}, \mathit{nonce} = \text{12 zero bytes}, \mathit{aad} = \text{the 98 header bytes}, \mathit{plaintext})
\end{aligned}
```

A reader MUST refuse a message shorter than 114 bytes (the 98 of the header and the 16 of the tag) and one whose `format` is not `0x03` or `0x04`, in that order and before it decrypts anything. It checks that the x-only key of its account secret for `source` equals `to`, and refuses the message otherwise. It MUST refuse an `ephemeral` that does not decode as a point of the curve, and one whose product with the account secret is the identity, which has no x coordinate to take: the identity (33 zero bytes) decodes, and gives it. It MUST also refuse a `hold_key` that is zero or is not the secret of its note's hold key. The plaintext is UTF-8 JSON with no field other than those below:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `keysets` | array of string | yes | The keysets the notes are under, each as the hex of the 206-byte note keyset encoding of [02-notes.md](02-notes.md#the-note-keyset) (tag `LICASH-KS\x07`). The reference writes them in the order the notes first use them. A reader refuses the whole message if one does not decode. |
| `notes` | array of object | yes | Each `{"keyset": integer, "note": string, "hold_key": string}`, with no other field: `keyset` an index into `keysets`, and an index out of range refuses the whole message; `note` the hex of the claim note below; `hold_key` the hex of the 32-byte secret scalar of the note's hold key. |
| `locks` | array of object | format `0x04` only | The refunds of the bridge's unsettled locks, below. In format `0x04` the field is required and may be empty, though the reference writes format `0x04` only when it has locks to export; in format `0x03` a `locks` field is refused. |

The claim note is $`\mathrm{BE32}(\mathrm{len}(\mathit{note})) \mathbin{\Vert} \mathit{note} \mathbin{\Vert} \mathit{ephemeral} \mathbin{\Vert} \mathit{branch} \mathbin{\Vert} \mathrm{BE32}(\mathit{position})`$: `note` the bytes of the note ([02-notes.md](02-notes.md#the-bytes-of-a-note), The bytes of a note), `ephemeral` 33 bytes (the compressed ephemeral key of the proposal that made the note), `branch` one byte (`0x00` pay, `0x01` refund) and `position` the output's position in that proposal. A reader MUST refuse the claim note unless its length field matches its bytes and its `branch` is `0x00` or `0x01`, MUST verify `note` under the keyset it is listed under, and MUST check that the x-only key of `hold_key` is the hold key of the note, and refuse the whole message otherwise. The verification of the note is that of [02-notes.md](02-notes.md#the-bytes-of-a-note): the amount is in range and the issuance of the note is valid for its commitment under the value keyset of the note keyset ([03-note-proofs.md](03-note-proofs.md)); it is not a signature by the issuer key. A note of a keyset the reader does not hold is left out, not refused.

An entry of `locks` is a JSON object with no field other than these, each string the hex of the bytes named:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `keyset` | `hex(32)` | yes | The note keyset id the lock is under. A lock of a keyset the reader does not hold is left out, not refused. |
| `signed` | `hex` | yes | The signed proposal of the lock, as [05-payments.md](05-payments.md#signed-proposal) lays it out (tag `LICASH-SS\x03`). |
| `notes` | array of `hex` | yes | Each input's note, in the order of the proposal's inputs, as [02-notes.md](02-notes.md#the-bytes-of-a-note) lays it out. Present only if the hub never certified the lock, and empty otherwise. |
| `certificate` | `hex` or `null` | yes | The hub's certificate of the lock, as [06-locks.md](06-locks.md#bytes) lays it out (tag `LICASH-SRC\x03`, `\x04` or `\x05`), or `null` if the hub never certified it. The reference reads an absent field as `null`. |
| `outputs` | array of object | yes | The outputs of the lock's Refund branch that are the bridge's wallet's, in strictly increasing `index`, each as below. |
| `inputs` | array of `hex(32)` | yes | The hold key of each input, in the order of `notes`: the 32-byte secret scalar whose x-only key is the hold key $`Q`$ of that input's note. Empty if `notes` is. |

An entry of `outputs` is a JSON object with no field other than these:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `index` | `u32` | yes | The position of the output among the Refund outputs of the lock's terms. |
| `message` | `hex(64)` | yes | The note's $`P \mathbin{\Vert} Q`$ of [02-notes.md](02-notes.md#the-bytes-of-a-note). |
| `amount` | `u64` | yes | The output's amount in msat, as an integer of the form [04-hub-api.md](04-hub-api.md#bytes-and-numbers-in-json) gives a `u64`. |
| `blinding` | `hex(32)` | yes | The scalar $`s`$ of the output's opening $`(v, P, Q, s)`$, with which the commitment of the Refund output opens. |
| `hold_key` | `hex(32)` | yes | The 32-byte secret scalar whose x-only key is the hold key $`Q`$ of `message`. |

A reader MUST refuse the whole message if a lock of a keyset it holds does not decode, or its refund is not all it says, which is to say if any of these fails: the keyset of the signed proposal is the entry's `keyset`; the signatures of the signed proposal verify; the proposal has lock terms; a certified lock has a certificate that is the hub's of this proposal under the keyset and has neither `notes` nor `inputs`; a lock without a certificate has exactly one note and one hold key for each input of the proposal, each note is the input at its position and verifies under the keyset; each hold key of `inputs` is the secret of its note's hold key; the `index` of each output is greater than the one before and names a Refund output of the terms; the opening $`(\mathit{amount}, P, Q, \mathit{blinding})`$ gives that Refund output's commitment and its amount; and the `hold_key` of each output is the secret of its `message`'s hold key. It MUST also refuse a lock whose `outputs` is empty, since it pays nothing. The notes it reads are claimed by its own recovery of notes, which no part of this chapter covers.

## Nostr Wallet Connect

**Reference:** `apps/bridge/src/nwc.rs` (`METHODS`, `info_event`, `addressed`, `reply`, `respond`, `serve`, `lookup`, `code`, `cipher_of`, `run`), `apps/bridge/src/lib.rs` (`Bridge::connect`, `Bridge::revoke`, `Bridge::link`, `Bridge::pay`, `Bridge::receive`, `Bridge::spendable_by`, `Bridge::activity_by`, `Bridge::lookup`, `Error`), `apps/bridge/src/store.rs` (`Link`, `Request::remember`, `spent`), `crates/licash-api/src/bridge.rs` (`Connect`, `Connected`, `Connection`, `Permission`, `Budget`, `Period`, `DEFAULT_BUDGET`)

A bridge serves [NIP-47](https://github.com/nostr-protocol/nips/blob/master/47.md) (Nostr Wallet Connect) for the connections of its accounts. An app that holds a connection string talks to the bridge over Nostr relays; the bridge pays and takes Lightning payments for it out of the account the connection belongs to, through the swap provider and hub named in its info document ([12-swaps.md](12-swaps.md)). This section says which parts of NIP-47 the bridge implements, every choice it makes within them, and what it adds or refuses. JSON fields and event tags not named here are ignored when read and are not written.

All amounts on this interface are msat, as NIP-47 has them, and are JSON integers ([01-primitives.md](01-primitives.md)). All times in events and results are Unix seconds.

### Keys and relays

The bridge's service key is the key its info document names as `nostr` (see "The info document"): a secp256k1 key whose x-only public key is written as 64 lowercase hex digits. It signs the info event and every response, and it is the key every request is addressed to. The bridge serves NWC only on the relays its info document lists as `relays`; with none, it serves no NWC and a connection cannot be made (see the route `connect`). It publishes, subscribes and answers on all of them.

It subscribes with one filter: kind `23194`, `#p` the service key, `since` 60 seconds before it starts.

### The connection

**Reference:** `apps/bridge/src/lib.rs` (`Bridge::connect`), `nostr` 0.45 crate (`NostrWalletConnectUri`)

A connection is a secp256k1 key the bridge draws fresh for each connect route call ("Signed requests", the route `connect`). The bridge keeps only its x-only public key (the connection's `key` in the account), and the answer carries the secret once. The answer's `uri` is the connection string the app is given:

```text
nostr+walletconnect://SERVICEKEY?secret=SECRET&relay=RELAY1&relay=RELAY2&lud16=ADDRESS
```

| Part | Value |
| --- | --- |
| `SERVICEKEY` | The bridge's service key, 64 lowercase hex digits. |
| `secret` | The connection's secret key, 64 lowercase hex digits. |
| `relay` | One per relay of the bridge, in the order of its info document, each with its trailing `/` removed and then URL-encoded as `application/x-www-form-urlencoded` (alphanumerics and `*-._` as they are, a space as `+`, every other byte as `%` and two uppercase hex digits, so `wss://` is `wss%3A%2F%2F`). |
| `lud16` | Last, and only if the connection may receive, the account has a username and the bridge serves Lightning Addresses: the account's address `username@domain`, URL-encoded as above (`@` is `%40`). Otherwise the parameter is absent. |

The app signs its requests with the secret. Its public key is the connection's identity: it is the author of every request, and it is how the bridge finds the connection and so its account. The bridge never sees or stores the secret again, so a lost connection string cannot be recovered: the owner revokes the connection and makes another.

### The info event

**Reference:** `apps/bridge/src/nwc.rs` (`info_event`, `run`)

| Field | Value |
| --- | --- |
| `kind` | `13194` |
| `pubkey` | The service key. |
| `content` | The six methods, in this order, separated by one space: `pay_invoice make_invoice lookup_invoice list_transactions get_balance get_info`. |
| `tags` | Exactly one: `["encryption", "nip44_v2 nip04"]`. There is no `notifications` tag. |

The content names every method the bridge serves, whatever the permissions of any one connection (`get_info` below names those of a connection). The bridge publishes the event to its relays once when it starts NWC, and again when more than an hour has passed since the last time, because some relays drop replaceable events. The event is signed once, when the service starts: each republication sends the same event (the same `id` and `created_at`). **Reference default:** it checks every 5 seconds whether the hour has passed. Failing to publish is logged and does not stop the service.

### Requests

**Reference:** `apps/bridge/src/nwc.rs` (`addressed`, `reply`, `cipher_of`, `run`)

A request is an event of kind `23194` by the connection's key, as NIP-47 has it. The bridge looks at an event only if all of these hold, and answers nothing otherwise:

1. The kind is `23194`.
2. One of its `p` tags is the service key.
3. `created_at` is at most 300 seconds ahead of the bridge's clock, and at most 300 seconds behind it (both limits inclusive).
4. If it has an `expiration` tag (NIP-40), the time in it is not before the bridge's clock.
5. Its id and signature are valid (NIP-01).

**Encryption.** The cipher of the content is chosen by the request, and the response uses the same one. If the request has a tag `encryption` whose value, split on whitespace, contains `nip44_v2`, the content is NIP-44 version 2 ([NIP-44](https://github.com/nostr-protocol/nips/blob/master/44.md)) between the connection's key and the service key. Otherwise it is NIP-04 ([NIP-04](https://github.com/nostr-protocol/nips/blob/master/04.md)). A client that supports both SHOULD send `["encryption", "nip44_v2"]`.

**Content.** The decrypted content is the JSON `{"method": NAME, "params": OBJECT}` of NIP-47. The bridge answers nothing, not even an error, if the content does not decrypt, is not that JSON, names a method it does not know of (any string outside the ten of NIP-47: `pay_invoice`, `pay_keysend`, `make_invoice`, `lookup_invoice`, `list_transactions`, `get_balance`, `get_info`, `make_hold_invoice`, `cancel_hold_invoice`, `settle_hold_invoice`), or has `params` that do not read as the method's parameters below (`params` MUST be a JSON object for `pay_invoice`, `make_invoice`, `lookup_invoice` and `list_transactions`; for `get_balance` and `get_info` it is ignored). The `id` of a `pay_invoice` request is ignored.

A method of the ten that the bridge does not serve (`pay_keysend` and the three hold invoice methods) is answered as an error with code `RESTRICTED` and the message `restricted: a method this bridge does not serve`, provided its `params` read as NIP-47 has them (`pay_keysend`: `amount` and `pubkey` required; `make_hold_invoice`: `amount` and `payment_hash` required; `cancel_hold_invoice`: `payment_hash` required; `settle_hold_invoice`: `preimage` required), else nothing is answered. The six served methods are answered as below.

**The account of a request.** The author key of the event is looked up among the bridge's connections. A connection is live when it is not revoked and the bridge's clock is before its `expires_at`, if it has one. If the author is a live connection, the request is of that connection's account and is served as a method below. If not, the request is answered with the error `UNAUTHORIZED` and the message `unauthorized: no such connection, or no longer` (the method name is echoed), and nothing is remembered of it, so each time the bridge sees the event it answers again. The checks of a method run in the order its subsection gives, and the first to fail is the answer.

### Responses

**Reference:** `apps/bridge/src/nwc.rs` (`reply`, `respond`)

A response is an event of kind `23195` signed by the service key, with these tags in this order: `["p", REQUESTKEY]` with the request's author, `["e", REQUESTID]` with the request's id, and, only if the request used NIP-44, `["encryption", "nip44_v2"]`. Its content is the JSON below, encrypted to the request's author with the cipher of the request. It has no `expiration` tag.

| Field | Type | Present | Meaning |
| --- | --- | --- | --- |
| `result_type` | string | always | The request's `method`, as the request wrote it. |
| `result` | object | on success | The method's result. |
| `error` | object | on failure | `{"code": CODE, "message": TEXT}`. |

`result` and `error` are never both present. The response is published to all the bridge's relays after the work of the request is done, which for `pay_invoice` can be minutes.

### Errors

The code of an error is fixed by the kind of refusal, and the message is that kind's prefix and a free text.

| Code | Kind of refusal | Message prefix |
| --- | --- | --- |
| `OTHER` | The request is invalid (an invoice that does not decode, an amount out of range, an invoice that has expired); or a payment is under way (`pay_invoice`, or an invoice already being paid) | `invalid: `, `under way: ` |
| `UNAUTHORIZED` | The key is not a live connection | `unauthorized: ` |
| `RESTRICTED` | The connection may not do this; the method is not served; the bridge is frozen (its notes were exported and it pays and takes nothing) | `restricted: `, or `the bridge's notes were exported: it pays nothing out` |
| `INSUFFICIENT_BALANCE` | The account holds too little | `insufficient balance: ` |
| `QUOTA_EXCEEDED` | A budget or limit of the connection or the bridge | `over the limit: ` |
| `NOT_FOUND` | No such payment or invoice of this connection | `not found: ` |
| `PAYMENT_FAILED` | The payment failed | `payment failed: ` |
| `INTERNAL` | The bridge, its wallet, its swap provider or its hub cannot serve now (none is configured, or it holds too little to pay) | `unavailable: ` |

The bridge never answers `RATE_LIMITED` or `NOT_IMPLEMENTED`. A client MUST NOT parse the text of a message.

### `get_info`

Parameters: none. Result:

| Field | Type | Present | Meaning |
| --- | --- | --- | --- |
| `alias` | string | if the bridge has a `name` | The `name` of the info document. |
| `network` | string | always | `mainnet` for `bitcoin`, `regtest` for `regtest`, and `signet` for every other network of [01-primitives.md](01-primitives.md) (`signet` and `mutinynet`). |
| `methods` | string array | always | The methods this connection may use, in this order: `get_info`, `lookup_invoice`, `list_transactions`, then, if it may pay, `get_balance` and `pay_invoice`, then, if it may receive, `make_invoice`. |

`color`, `pubkey`, `block_height`, `block_hash` and `notifications` are never present. The method needs no permission and works when the bridge is frozen.

### `get_balance`

Parameters: none. Checks, in order: the connection may pay, else `RESTRICTED` (`restricted: this connection only receives`). Result: `{"balance": N}`, the most the connection may still spend: the account's balance, or, if the connection has a budget, the smaller of that and the budget's amount less what the connection spent in the budget's current period ("Budgets and permissions"). It does not take the connection's `max_payment` into account. The method works when the bridge is frozen.

### `pay_invoice`

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `invoice` | string | yes | A BOLT11 invoice. Surrounding whitespace is ignored. |
| `amount` | u64 | no | Msat. If present it MUST equal the amount the invoice asks. |
| `id` | string | no | Ignored. |

Checks, in order. Each failure answers with the code given.

1. The invoice decodes as BOLT11, else `OTHER`.
2. If `amount` is present it equals the invoice's amount, and the invoice asks one, else `OTHER`. The bridge does not pay an invoice of no amount, whatever `amount` says.
3. The bridge is not frozen, else `RESTRICTED`.
4. The connection may pay, else `RESTRICTED` (`restricted: this connection only receives`).
5. The invoice asks a nonzero amount, else `OTHER`.
6. The invoice has not expired, else `OTHER`.
7. The amount is at most the bridge's `max_payment` of its info document, if it has one, else `QUOTA_EXCEEDED`.
8. No payment of this invoice's payment hash is being made in this instant by this bridge, else `OTHER` (`under way: this invoice is being paid now`).
9. If the bridge already holds a payment of this hash that is under way or settled, it is not made again: if it is another account's, `RESTRICTED` (`restricted: an invoice another account pays`); if this connection made it, the answer is that payment as it stands, as at the end of this list; if another connection of the account or its owner made it, `RESTRICTED` (`restricted: an invoice another connection, or the owner, pays`), so that a connection is never shown the proof of a payment it did not make. A payment that failed is held by nobody: this request makes a new attempt, whichever account made the first.
10. The account's balance is at least the invoice's amount, else `INSUFFICIENT_BALANCE`.
11. The bridge asks its swap provider and hub what paying the invoice costs on top of its amount: the provider's fee (its routing fees included) and the hub's fee on the lock to the provider ([12-swaps.md](12-swaps.md)). The provider is asked only now: with none named, the answer is `INTERNAL` (`unavailable: the bridge names no swap provider to use Lightning through`). A refusal here is `OTHER` if the provider or hub cannot pay such an invoice, `PAYMENT_FAILED` if the wallet reports a fee that rose, a refusal or an abandonment, and `INTERNAL` otherwise (including no provider named and a wallet that holds too little).
12. The payment reserves $`\mathit{amount} + \mathit{fees}`$, called the reserve. Under one atomic update with the checks that follow: the bridge is not frozen, else `RESTRICTED`; the connection is still live, else `UNAUTHORIZED`; the reserve is at most the connection's `max_payment`, if it has one, else `QUOTA_EXCEEDED`; the connection's spending in its current period plus the reserve is at most its budget, if it has one, else `QUOTA_EXCEEDED`; the account's balance is at least the reserve, else `INSUFFICIENT_BALANCE`. The reserve is then taken from the account's balance and the payment is recorded as pending.
13. The bridge has the wallet pay the invoice through the swap provider with a lock of its notes at its hub, refusing to let the costs rise above the quote. When the lock is paid with the preimage the payment settles: the reserve is replaced by what the lock cost (never more than the reserve), and the difference goes back to the account. If the payment is refused before a lock exists, or its lock is refunded or abandoned, it fails: the reserve goes back to the account except what the failure cost (the fee of a refund, if any, which stays charged and counts toward the connection's budget).

If the payment is still pending after step 13, the bridge stops holding the request's place among those it answers at once (see "Replays and limits") and keeps following the payment: every second for the first 60 seconds and every 5 seconds after, for at most 600 seconds. If 8 of the account's requests are already following payments, it does not follow and answers at once as under way. The answer is then:

| State | Answer |
| --- | --- |
| Settled | `result`: `{"preimage": HEX32, "fees_paid": N}`. `preimage` is 64 lowercase hex digits. `fees_paid` is msat: what the payment cost beyond the invoice's amount (provider fee, routing and hub fees). |
| Failed | `PAYMENT_FAILED`, the message saying why. |
| Pending | `OTHER`, `under way: not paid yet: ask with lookup_invoice later`. An app that gets this does not know the payment failed. |

Asking again with the same invoice, by the connection that made the payment, answers the same payment (step 9). The failure of a payment is not an answer to be retried blindly: a client MUST look the payment up if it got the pending answer or none.

### `make_invoice`

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `amount` | u64 | yes | Msat the invoice asks, exactly. |
| `description` | string | no | At most 1,024 bytes. Empty is the same as absent. |
| `description_hash` | string | no | 32 bytes in hex. Empty is the same as absent. |
| `expiry` | u64 | no | Ignored: the swap provider sets the expiry. |

Checks, in order. Each failure answers with the code given.

1. `description_hash`, if not empty, is 64 hex digits, else `OTHER`.
2. `description`, if not empty, is at most 1,024 bytes, else `OTHER`.
3. The bridge is not frozen, else `RESTRICTED`.
4. The connection may receive, else `RESTRICTED` (`restricted: this connection only pays`).
5. The account has fewer than 256 invoices pending (not expired, not paid), those being made at that instant included, else `QUOTA_EXCEEDED`.
6. If the bridge has a `max_balance`: what the account holds, plus what its open invoices would credit, plus what its payments under way hold, plus this amount, is at most that, else `QUOTA_EXCEEDED`.
7. The bridge asks its swap provider again for what it takes ([12-swaps.md](12-swaps.md)) and asks it for an invoice of exactly `amount` msat, which credits the account the most notes $`N`$ such that $`N`$ plus the provider's fee on $`N`$ is at most `amount` (the provider must name the feature `receive-exact`). Any refusal is `OTHER` if the wallet finds the request invalid (the provider names no such feature, takes all of `amount` in fees, or takes no such amount, that is $`N`$ outside the provider's least and most at the hub), and `INTERNAL` if the bridge names no provider, the provider's terms at the hub are not known (it takes no payments there now), the provider cannot be reached, or it made no invoice.

What the invoice commits to is decided from the parameters: if `description_hash` is given, the invoice carries it as its description hash and `description` is only kept with the invoice; otherwise, if `description` is given and it is a memo (one to 100 characters, no control characters, words separated by single spaces, so that its normal form is itself) the invoice carries it as its description; otherwise, if `description` is given, the invoice carries $`\mathrm{SHA256}(\text{description as UTF-8})`$ as its description hash; if neither is given the invoice has no description.

Result:

| Field | Type | Present | Meaning |
| --- | --- | --- | --- |
| `invoice` | string | always | The BOLT11 invoice. |
| `payment_hash` | string | always | 64 hex digits. |
| `description` | string | if given | As given. |
| `description_hash` | string | if the invoice commits to a hash | 64 hex digits. |
| `amount` | u64 | always | The msat asked, as in the request. |
| `created_at` | u64 | always | When the bridge made the invoice. |
| `expires_at` | u64 | always | When the invoice expires. |

`preimage` is never present. Paying the invoice credits the account when the bridge next finds it paid ("Incoming payments"); the credit is the notes $`N`$ of step 7 (`amount` less the provider's fee on receiving, which the info document names as `receive_fee`).

### `lookup_invoice`

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `payment_hash` | string | one of the two | 32 bytes in hex. It wins if both are given. |
| `invoice` | string | one of the two | A BOLT11 invoice, whose payment hash is used. |

Checks, in order: if `payment_hash` is given it is 64 hex digits, else `OTHER` (the `invoice` is then not read); else if `invoice` is given it decodes, else `OTHER`; else (neither given) `OTHER`. The bridge then looks among the payments the connection made and, after them, the invoices it made: only those of this connection, never the account's other payments, nor another connection's, nor those of its Lightning Address or top-ups. None found is `NOT_FOUND` (`not found: no such invoice of this connection`). The method needs no permission and works when the bridge is frozen. It reports what the bridge last recorded and does not follow a payment.

Result (the same object lists `list_transactions`):

| Field | Type | Present | Meaning |
| --- | --- | --- | --- |
| `type` | string | always | `outgoing` for a payment, `incoming` for an invoice. |
| `state` | string | always | `pending`, `settled`, `failed` or `expired`. `expired` is for invoices only. |
| `invoice` | string | always | The BOLT11 invoice. |
| `description` | string | if any | A payment: the invoice's description, if it is a text. An invoice: the description given when it was made. |
| `description_hash` | string | if the invoice carries one | 64 hex digits, from the invoice itself. |
| `preimage` | string | for a settled payment | 64 hex digits. Never for an invoice. |
| `payment_hash` | string | always | 64 hex digits. |
| `amount` | u64 | always | The msat the invoice asks. |
| `fees_paid` | u64 | always | A settled payment: what it cost beyond `amount`. 0 for any other payment and for every invoice. |
| `created_at` | u64 | always | When the bridge recorded it. |
| `expires_at` | u64 | if the invoice decodes | The invoice's creation time plus its expiry. |
| `settled_at` | u64 | only if `settled` | When the bridge decided it. |

`metadata` is never present. A payment is `pending` while its lock is not decided; an invoice is `pending` until the bridge finds it paid or expired, which it does in rounds, so an invoice past its expiry can still read `pending` for a short while.

### `list_transactions`

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `from` | u64 | no | Only those created at or after this time. |
| `until` | u64 | no | Only those created at or before this time. |
| `limit` | u64 | no | At most this many, after `offset`. Default: all. |
| `offset` | u64 | no | Skip this many first. Default 0. |
| `unpaid` | boolean | no | If not `true`, only `settled` ones are listed. If `true`, those in every state. |
| `type` | string | no | `incoming` or `outgoing`. Default: both. |

`params` MUST be an object, which may be empty. The bridge lists the connection's own payments and invoices only: the newest 1,000 of each, merged by `created_at` from newest to oldest (a payment before an invoice of the same second), cut to 1,000. It then applies `from`, `until`, `unpaid` and `type`, then `offset`, then `limit`, so the answer holds at most 1,000 entries. Result: `{"transactions": [ENTRY, ...]}`, each entry as the result of `lookup_invoice`. The method needs no permission and works when the bridge is frozen.

### Budgets and permissions

**Reference:** `apps/bridge/src/lib.rs` (`Bridge::connect`, `Bridge::pay`), `apps/bridge/src/store.rs` (`Link::live`, `Link::period_start`, `spent`), `crates/licash-api/src/bridge.rs` (`Connect`, `Connection`, `Period`, `Budget`, `DEFAULT_BUDGET`)

A connection is made with the fields of the route `connect` ("Signed requests"); this section says how each is enforced on NWC requests.

| Field | Enforced |
| --- | --- |
| `permissions` | `pay` allows `pay_invoice`, `get_balance` and lists them in `get_info`; `receive` allows `make_invoice`. At least one is required. A request of a method the connection lacks the permission for is refused as `RESTRICTED` before any other effect. `lookup_invoice`, `list_transactions` and `get_info` need none. |
| `max_payment` | The most one payment may cost in all, in msat, the invoice's amount and its fees (the reserve). Absent: only the bridge's `max_payment` applies, to the invoice's amount alone. |
| `budget` | `{"amount": MSAT, "period": PERIOD}` with `PERIOD` one of `daily`, `weekly`, `monthly`, `yearly`, `never`. The most the connection may spend in a period, fees included. |
| `expires_at` | Unix seconds. From that second the connection is no longer live. Absent: never. |

A connection that may pay and is made with no budget is given the default of 10,000,000 msat (10,000 sat) per `weekly` period. A connection that only receives has no budget unless it is given one, which has no effect. The default applies on the bridge's side, so no client can make an unlimited paying connection by forgetting to ask for a limit, short of asking for one.

**Periods.** A period has the length of 1 day, 7 days, 30 days or 365 days (86,400 seconds per day) for `daily`, `weekly`, `monthly` and `yearly`. Periods start at the connection's creation time and follow one another without gaps: the current one started at $`\mathit{created\_at} + \lfloor (\mathit{now} - \mathit{created\_at}) / \mathit{length} \rfloor \times \mathit{length}`$. `never` has one period, from the creation, for good.

**What counts as spent.** The sum, for the connection's payments that started in the current period, of what each holds or cost: the reserve of a payment under way, what a settled payment cost, what a failed payment cost (the fee of a refund, 0 if it never reached a lock), plus the cost of each earlier failed attempt of a payment that was started again, counted in the period that attempt started in. A payment is counted in the period it started in, not the one it settled in. Spending is checked with the reserve before the payment starts (step 12 of `pay_invoice`), so a payment that would pass the budget is refused whole.

### Revoking and expiry

The route `revoke` ("Signed requests") marks a connection revoked for good; there is no way to un-revoke it. From then on, and from the `expires_at` of an expiring connection, the connection is not live: its requests are answered as `UNAUTHORIZED` (see "The account of a request") and nothing else. A payment the connection started before is not cancelled: the bridge follows it to its end, and the account is charged or refunded as for any payment. An account makes at most 256 connections, revoked and expired ones counted.

### Replays and limits

**Reference:** `apps/bridge/src/nwc.rs` (`Answering`, `Answered`, `Admission`, `Busy`, `ANSWERING`, `ANSWERING_STRANGERS`, `ANSWERING_ONE`, `REMEMBERED`, `SHARE`, `MAX_AGE`, `AHEAD`, `MAX_DESCRIPTION`), `apps/bridge/src/store.rs` (`Request::remember`, `start_receipts`)

A request is answered at most once, by this bridge, while it can be accepted at all. The bridge answers none of these (it sends nothing):

| Case | Rule |
| --- | --- |
| Too old or too new | `created_at` outside 300 seconds behind and 300 seconds ahead of the bridge's clock. |
| Before the bridge opened | `created_at` is before the time the bridge process opened its records (any author). A client whose clock is behind may see its first requests after a restart unanswered and asks again. |
| Again | The event id was already answered by a live connection and is still within 300 seconds of its `created_at`. The bridge also records each live connection's request id durably before acting on it, until 300 seconds after its `created_at` (past that the request is too old anyway), and so does not answer again after a restart. Requests of keys that are not live connections are answered with the error and not remembered, so they can be answered again. |
| Before the replay floor | A bridge whose records were upgraded from version 2 or 3 of its format to version 4 (the release that added the durable record of request ids) stores a floor, the upgrade time plus 301 seconds. It answers no request, of a live connection, whose `created_at` is before the floor, as it cannot know which the earlier release answered: a client signs again with a new `created_at` after the floor, which passes about 5 minutes after the upgrade. A restart does not move or clear the floor. A bridge made at this version has no floor. |
| Too many remembered | 65,536 ids are remembered in all, or 1,024 of one account's connections: further requests wait unanswered until older ones are 300 seconds past their `created_at`. |
| Too many at once | 64 requests of live connections are being answered at once, 8 of one account's, and apart from those, 8 of keys that are no live connection: a request past these is not answered. |

A `pay_invoice` gives its place back once its payment is under way and the bridge follows it apart (up to 8 per account, see its subsection), so slow routes hold no other request. A client that does not get a response SHOULD ask again with a new event (new `created_at`, so a new id) only after it has looked the payment up.

The limits of other objects are: an account has at most 256 invoices pending at once; a `make_invoice` description has at most 1,024 bytes; `list_transactions` lists at most 1,000; a connection costs the account one of its 256 connections; an invoice that expired unpaid is forgotten 30 days later and one paid is kept.

### Incoming payments

**Reference:** `apps/bridge/src/lib.rs` (`Bridge::receive`, `Bridge::follow_receipt`, `Bridge::round`), `apps/bridge/src/store.rs` (`decide_receipt`)

An invoice of the bridge (made by `make_invoice`, by the route for a top-up or by the Lightning Address) is made through the swap provider, which pays its amount to the bridge's wallet in notes at the bridge's hub once the Lightning payment arrives ([12-swaps.md](12-swaps.md)). The bridge then claims those notes. This happens when the bridge follows the invoice in a round, so a payment is credited after a delay, not at the instant it arrives. **Reference default:** a round every 5 seconds. When the wallet has received the notes, the invoice becomes `settled`, its `settled_at` is the round's time, and the account's balance rises by what the wallet received, which is the notes the provider paid (the invoice's amount less the provider's fee on receiving, as in step 7 of `make_invoice`). If the invoice is canceled or expires unpaid it becomes `expired` and nothing is credited. Each invoice credits its account once.

### Notifications

The bridge sends no notification events (kinds `23196` and `23197`) and declares none: the info event has no `notifications` tag and `get_info` has no `notifications`. An app learns of a payment by `lookup_invoice` or `list_transactions`.

### Amounts, fees and reserves

Everything the bridge counts on this interface (balances, `amount`, `fees_paid`, `max_payment` and budgets) is msat. An outgoing payment costs the account the invoice's amount in msat plus the fees quoted by the swap provider and hub, and is reserved before the hub hears of it; the account's balance never holds funds a payment under way has reserved, so a balance read during a payment is lower by its reserve and a failed payment returns what it did not cost. An invoice asks exactly the amount in msat requested, and credits what the provider's fee leaves of it (the notes $`N`$ of step 7 of `make_invoice`); an amount of a fraction of a satoshi is credited exactly, in notes of under a satoshi. No amount is rounded to a satoshi by the bridge.

## Lightning Addresses and zaps

**Reference:** `apps/bridge/src/lnurl.rs` (`username`, `metadata`, `Bridge::pay_request`, `Bridge::pay_address`, `Bridge::verify_address`, `zap_request`, `zap_relays`, `public_relay`, `Bridge::zap_receipts`, `answer`, `lnurl`, `router`), `apps/bridge/src/nwc.rs` (`publish_zaps`, `publish`), `apps/bridge/src/lib.rs` (`Bridge::receive`, `Bridge::admit_invoice`), `crates/licash-api/src/bridge.rs` (`Username`, `ZapKey`)

A bridge MAY serve a [Lightning Address](https://github.com/lnurl/luds/blob/luds/16.md) (LUD-16) for an account, paid by [LNURL-pay](https://github.com/lnurl/luds/blob/luds/06.md) (LUD-06) with comments (LUD-12) and payment verification (LUD-21), and [zaps](https://github.com/nostr-protocol/nips/blob/master/57.md) (NIP-57) for the address. The invoices are of the swap provider and credit the account like any other incoming payment ("Incoming payments"). The info document's `lightning_address` is the domain of the addresses, and is absent if the bridge serves none ("The info document").

### The address

The domain of the addresses is the host (and port, if any) of the bridge's first public URL, in lowercase. The URL must begin with `http://` or `https://` (in lowercase) and have a host; with no such URL the bridge serves no address and none of the routes below. The account's address is `USERNAME@DOMAIN`.

A username is set by the route `username` ("Signed requests") and read by the routes below. It is the name of the account with the following form: surrounding whitespace is removed, ASCII letters are folded to lowercase, and what is left is 1 to 64 bytes, each of `a` to `z`, `0` to `9`, `-`, `_` or `.`; anything else is refused. A username belongs to one account at once: setting another account's name is refused. A request path carries the name in the same form, so `Alice` and `alice` name one address. Absent a username, an account has no address.

### The routes

All three are `GET`, are served beside the management API and answer with CORS headers like it (`Access-Control-Allow-Origin: *`). `BASE` is the first public URL as configured with its trailing slashes removed (its host is not folded to lowercase there, as it is in the address). Every answer in this section is HTTP status 200 with a JSON body, an error too: an error is `{"status": "ERROR", "reason": TEXT}`, the text being the message of the refusal as the bridge words it (the same prefixes as the NWC errors). The only exceptions are a callback whose `amount` is missing or is not a `u64`, which the HTTP layer refuses with status 400 and a plain text body, and any other path, which is not found (a bridge that serves no address answers all three routes so, with status 404).

| Route | Answers |
| --- | --- |
| `/.well-known/lnurlp/NAME` | The pay request. |
| `/lnurlp/NAME/callback` | An invoice. |
| `/lnurlp/NAME/verify/HASH` | Whether an invoice was paid. |

For all of them, in order: `NAME` is a username in the form above, else `invalid: a name of 1 to 64 of a-z, 0-9, '-', '_' and '.'`; some account has it, else `not found: no NAME@DOMAIN` (`NAME` in its normal form).

### The pay request

`GET /.well-known/lnurlp/NAME` answers:

| Field | Type | Present | Value |
| --- | --- | --- | --- |
| `tag` | string | always | `payRequest` |
| `callback` | string | always | `BASE/lnurlp/NAME/callback`, with `NAME` in its normal form. |
| `minSendable` | u64 | always | Msat. The least the provider's terms take, plus its fee on it: the provider's least amount in notes, or 1 msat if it is less, with the provider's fee on receiving on top. |
| `maxSendable` | u64 | always | Msat. The provider's most at the bridge's hub, plus its fee on it, and at most the bridge's `max_balance` if it has one; never less than `minSendable`. |
| `metadata` | string | always | The text below. |
| `commentAllowed` | integer | always | `255` |
| `allowsNostr` | boolean | only if the account has a zap key | `true` |
| `nostrPubkey` | string | only if the account has a zap key | The bridge's service key, 64 lowercase hex digits. |

With no zap key set, `allowsNostr` and `nostrPubkey` are absent, not `false`. `metadata` is a string of JSON, written with no whitespace:

```text
[["text/plain","Pay ADDRESS"],["text/identifier","ADDRESS"]]
```

with `ADDRESS` the account's address, JSON-escaped as usual. A payer hashes this exact string. There are no `payerData`, `successAction` or `disposable` fields. If the swap provider's terms are not known to the bridge (it names none, or it takes no payments at its hub), the answer is the error `unavailable: ...`. The provider's terms are those it last stated, refreshed each round and on each invoice made.

### The callback

`GET BASE/lnurlp/NAME/callback?amount=MSAT[&comment=TEXT][&nostr=ZAPREQUEST]`. Parameters other than these are ignored. `amount` is msat, a decimal `u64`. Checks, in this order:

1. The checks of "The routes" above.
2. If `nostr` is given: the account has a zap key, else `invalid: this address takes no zaps: its owner set no key`.
3. If `nostr` is given: it is a valid zap request ("Zap requests"), else `invalid: not a zap request: WHY`.
4. If `nostr` is given: no other callback for the same zap request is in progress, else `over the limit: this zap request is being answered: later`.
5. If `nostr` is given and an invoice was ever made for the same zap request (by its event id): if it belongs to this account, is for this `amount`, is unpaid and unexpired, the bridge answers with that invoice again at once (the answer below), and none of the checks that follow apply. Else `invalid: this zap request was used already`.
6. The account has fewer than 64 invoices of its address (including its top-ups, not of NWC connections) unpaid and unexpired, else `over the limit: 64 invoices of this address are unpaid: later`.
7. `amount` is at least `minSendable` and at most `maxSendable` as the pay request states them now, else `invalid: AMOUNT msat: LEAST to MOST msat are taken`. If the provider's terms are not known, the answer is the `unavailable: ...` error of the pay request instead.
8. The bridge is not frozen, and the account's invoices and holdings are within the limits of `make_invoice` (256 pending, `max_balance`), else the errors of its steps 3, 5 and 6.
9. The swap provider makes the invoice, as in step 7 of `make_invoice`.

The `comment` is trimmed and, if empty, ignored; otherwise it is cut to its first 255 characters (characters, not bytes). It is kept with the invoice as its description, and shown as the description of the incoming payment in the account's activity. A comment longer than 255 characters is cut, never refused.

The invoice asks exactly `amount` msat and carries a description hash, never a description: the SHA-256 of the `metadata` string above for a plain payment, or the SHA-256 of the bytes of the `nostr` parameter exactly as received (after URL decoding) for a zap. The account is credited what the provider's fee leaves of the amount (the notes $`N`$ of step 7 of `make_invoice`) when the payment is found, as in "Incoming payments". A `nostr` parameter that is present but empty is a zap request that does not parse (`no event`).

**The caller's address.** While it serves a callback, the bridge adds an `X-Forwarded-For` header to each direct HTTP request it makes to its hub and swap provider (none over Tor, none on other routes or for NWC), if it knows the caller's TCP peer address, so that a hub that trusts the bridge as a proxy counts each caller apart ([04-hub-api.md](04-hub-api.md)). The value is a list of addresses separated by `, `: first the addresses of the caller's own `X-Forwarded-For` headers (every header, every comma separated hop, in order), then the caller's peer address last (an IPv4 address carried in IPv6 is written as IPv4). The caller's own hops are dropped altogether, and only the peer address is sent, if any header is not text, any hop is not a bare IP address (a port, brackets or a name make it one that is not), or they number 16 or more. A hub or provider that does not trust the bridge reads none of it.

Answer:

| Field | Type | Value |
| --- | --- | --- |
| `pr` | string | The BOLT11 invoice. |
| `routes` | array | Always `[]`. |
| `verify` | string | `BASE/lnurlp/NAME/verify/HASH` with `HASH` the invoice's payment hash in lowercase hex. |

### Verification

`GET /lnurlp/NAME/verify/HASH` (LUD-21). `HASH` is 64 hex digits, else `invalid`. It finds an invoice of this account with that payment hash (any it made: the address's, a top-up's or a connection's), else `not found: no such invoice`. Answer: `{"status": "OK", "settled": BOOL, "preimage": null, "pr": INVOICE}`. `settled` is true once the bridge decided the invoice as paid; `preimage` is always `null` (the preimage is the provider's).

### Zap requests

An address takes zaps only while its account has a zap key, set by the route `zap-key` ("Signed requests"): the Nostr key, 32 bytes in hex, that the address takes zaps for, the recipient of the zap. The bridge, not the zap key, signs the receipts. The route reads the key as 64 hex digits, with surrounding whitespace removed.

The `nostr` parameter is a zap request, an event of kind `9734` as NIP-57 has it. The bridge checks, in order, and refuses with `invalid: not a zap request: WHY` and the text in the second column:

| Check | WHY |
| --- | --- |
| It parses as a Nostr event | `no event` |
| `kind` is 9734 | `not of kind 9734` |
| Its id and signature are valid | `not signed by its key` |
| `created_at` is at most 600 seconds behind the bridge's clock | `made too long ago` |
| `created_at` is at most 60 seconds ahead of it | `made in the future` |
| It has exactly one `p` tag | `not of one recipient` |
| That `p` tag's value is the account's zap key, in either case | `not for the key of this address` |
| It has at most one `e` tag | `of several events` |
| It has at least one `relays` tag | `naming no relays` |
| If its first `amount` tag has a value, the value reads as a `u64` equal to the callback's `amount` | `of another amount` |
| If its first `lnurl` tag has a value, the value is the bech32 LNURL (LUD-01, human part `lnurl`, any case) of exactly `BASE/.well-known/lnurlp/NAME` (compared ignoring case) | `for another LNURL` |

A zap request is used for one invoice at most (step 5 of the callback), however it is asked. The bridge does not check the zap request's `content` or any `a`, `k` or `relays` value beyond the above.

### The zap receipt

When the invoice of a zap request is found paid, the bridge makes the receipt unless the account's zap key has changed since: if the account has no zap key now, or the request's `p` tag is not the account's current zap key, or the request cannot be read, the receipt is given up and never made. The receipt is an event of kind `9735` as NIP-57 has it, signed by the bridge's service key (the `nostrPubkey` of the pay request), with:

| Field | Value |
| --- | --- |
| `kind` | `9735` |
| `pubkey` | The service key. |
| `created_at` | The time the bridge decided the invoice paid (`settled_at`). |
| `content` | The empty string. |
| `tags` | In this order: `["bolt11", INVOICE]`; `["description", ZAPREQUEST]` with the zap request's JSON exactly as the payer sent it, so that its SHA-256 is the invoice's description hash; then, copied whole from the zap request, its first `e` tag if it has one, its first `a` tag if it has one, and its first `p` tag; then `["P", SENDER]` with the zap request's author key in lowercase hex. |

There is no `preimage` tag.

**Where it is published.** To the relays of the zap request: the elements after the first of every `relays` tag, in order, read as relay URLs, keeping only those the bridge reaches (below) and at most the first 8 of them. If none is left, to the bridge's own relays. A relay is kept only if its URL is `wss://` and its host is a public IP address or a domain name: loopback, private, link-local, unique-local, unspecified, multicast, documentation, broadcast, `0.0.0.0/8`, shared (`100.64.0.0/10`) and reserved (`240.0.0.0/4`) IPv4 addresses and their IPv6 mapped forms, IPv6 loopback, unspecified, multicast, unique-local (`fc00::/7`) and link-local (`fe80::/10`) addresses, any name under `.localhost`, `.onion`, `.local`, `.internal` or `.home.arpa`, `home.arpa` itself, and names with no dot (`localhost` among them), are refused, so that a payer cannot make the bridge reach a service of its own network. A domain name is not resolved.

**When.** Receipts are published once the bridge finds them due: it starts, every 5 seconds, an attempt for each receipt not yet published and not being attempted (so one attempt at a time per receipt), connecting to its relays for at most 5 seconds. A receipt counts as published once at least one relay accepted it. One that no relay accepted is tried again, until a day (86,400 seconds) has passed since the payment was decided (a failed attempt after more than 86,400 seconds), and then it is given up. **Reference default:** receipts go out through the operator's SOCKS proxy if one is configured, so that the relays learn nothing of the bridge's own address.

### Limits

| Limit | Value |
| --- | --- |
| Comment | 255 characters, cut |
| Unpaid invoices of one address, top-ups included | 64 |
| Invoices pending of one account, NWC and address together | 256 |
| Age of a zap request | 600 seconds behind, 60 seconds ahead |
| Relays a receipt is published to | 8 |
| Time a receipt is retried | 86,400 seconds after the payment was decided |
| Username | 1 to 64 bytes of `a-z`, `0-9`, `-`, `_`, `.` |

## Balances, fees and limits

**Reference:** `apps/bridge/src/store.rs` (`credit`, `decide_payment`, `decide_receipt`, `Link`, `spent`, `incoming`, `outgoing`), `apps/bridge/src/lib.rs` (`Bridge::pay`, `Bridge::admit_invoice`, `Bridge::within_balance`, `Bridge::spendable_by`, `MAX_PENDING`, `MAX_CONNECTIONS`, `MAX_ACCOUNTS`), `crates/licash-api/src/lib.rs` (`Fee`)

**Balance.** An account's `balance` is what it may spend now, in msat, never below 0. `reserved` is what is held for payments under way, already taken out of `balance`: the amount and the quoted fee of each Lightning payment and each payout. What the account is owed is $`\mathit{balance} + \mathit{reserved}`$. A hold that was too large, or a payment that failed, returns to `balance` when the payment is decided.

**What changes it:**

| Event | Change |
| --- | --- |
| A top-up invoice is paid | Credited what the bridge's wallet received for it. |
| A deposit is credited | Credited what the payment paid the bridge. |
| A withdrawal or a payout starts | Debited amount plus quoted fee, held as `reserved`. |
| It is decided | The hold less the cost returns: settled, cost is what was paid (amount and fees); failed, cost is what the refund cost, or 0. |
| A dust donation | Debited the whole balance. |

The bridge takes no fee of its own. The fees on an account's money are the provider's and the hub's: `receive_fee` on what is paid into the account over Lightning, the quoted fee on what is paid out, and the hub's fee on notes ([04-hub-api.md](04-hub-api.md#fees), Fees), which an account pays on a payout out of the account and a payer of a deposit pays on top of it.

**Limits the info states**:

| Limit | Applied |
| --- | --- |
| `max_balance` | When an invoice is asked ([top-up](#top-up), and invoices of addresses and zaps) or a deposit is admitted: balance, plus what its pending invoices would credit, plus what is held for payments under way, plus the invoices being made, plus the new amount, is at most `max_balance`, else `declined`. |
| `max_payment` | Of one [withdraw](#withdraw) (the invoice's amount) or one [payout](#payout) (`amount_msat`): above it is `declined`. The fee is not counted. It also caps `withdrawable`. A payment by an NWC client is limited the same way ([Nostr Wallet Connect](#nostr-wallet-connect)). |
| `open` | Whether `register` takes any key, or only the owner's, once, with the pairing code. |

**Limits a client can meet and the info does not state.** **Reference default:** at most 256 invoices of one account pending and unexpired at once, at most 256 connections an account ever makes, at most 10,000 accounts for an open bridge unless the operator sets another, and 60 registrations in an hour unless the operator sets another. All answer `declined` (over the limit).

**Limits of a connection.** `max_payment` bounds one payment of the connection, its fee counted in (the amount plus the quoted fee is at most it). `budget` bounds what the connection pays in the current period: the amount plus the fee of a payment, plus what the connection has spent (`spent`) in the period, is at most `budget.amount`. Both are refused as `declined` (over the limit) when a payment of the connection would pass them. A connection that only receives cannot pay. A connection is live until it is revoked or `expires_at` has passed. What each NWC method does with them is in [Nostr Wallet Connect](#nostr-wallet-connect).

## Recovering an account

**Reference:** `crates/licash-wallet/src/bridges.rs` (`Wallet::add_bridge`, `Wallet::adopt_bridge`, `has_bridge_account`, `Wallet::bridge_account`), `apps/bridge/src/lib.rs` (`Bridge::register_request`)

A wallet restored from its seed derives the same account key at a bridge, if it knows the bridge's Nostr key ([The account key](#the-account-key)). It finds the account again with the two things the seed does not hold: where the bridge is, and what it says of itself.

1. It learns the bridge's URL: from its owner, or from announcements ([14-discovery.md](14-discovery.md)), where it also binds the URL to the bridge's key.
2. It fetches the info, checks it as [The info document](#the-info-document) says, and derives the key from `info.nostr`.
3. It asks `account`, signed with that key. An account answers its Account: the balance, the connections, the latest 50 payments, the Lightning Address and the zap key. A key that has none answers `declined`, and nothing was made.
4. If it finds none and wants one, it registers. On an open bridge it gets a new account with balance 0. On a bridge that is not open, `register` of a key that is the owner's answers the account, and any other key needs the pairing code, which hands the owner's account to it.

`register` of a key that has an account answers the account and changes nothing, so a wallet that cannot tell whether it has one MAY call it. A wallet that wants to avoid making an account asks `account` first, as the reference does when it picks among the bridges it found.

What a wallet does not recover from the seed: the secrets of its NWC connections (the bridge keeps no copy; a lost connection string means revoking the connection and making another), the list of bridges it had added, and anything local to the wallet. A top-up paid in notes whose `payment` the wallet did not hand in is credited when handed in, by the payment's id, once, whoever hands it in, if its note names the account's key.
