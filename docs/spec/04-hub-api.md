# The hub API

This chapter specifies what is common to the HTTP interface of a hub: transport, JSON conventions, problems, the info document, versions and features, fees, and the index of every route a hub serves. The meaning of each group of routes is in the chapter the index links. A reader needs the notation of the [README](README.md) and the primitives of [01-primitives.md](01-primitives.md) first. Test vectors for this chapter are in [vectors/04-hub-api.json](vectors/04-hub-api.json), in the format of [vectors/README.md](vectors/README.md).

## Transport

**Reference:** `apps/hub/src/lib.rs` (`router`, `BODY_LIMIT`, `MAX_SERVING`, `TWEAK_ANSWERS`, `Failure`); `apps/hub/src/admission.rs` (`CONTRACTS_PER_SOURCE`, `contracts_per_source`); `apps/serve/src/source.rs` (`Ingress`, `MAX_FORWARDED`); `apps/contracts/src/hub.rs` (`router`, `Refused`); `apps/serve/src/lib.rs` (`problem`); `apps/serve/src/cors.rs` (`for_browsers`); `apps/serve/src/shed.rs` (`shed`, `BODY_TIME`, `ARRIVING_PER_SERVED`); `apps/serve/src/listen.rs` (`listen`, `HEADERS`, `MAX_CONNECTIONS`); `apps/transport/src/lib.rs` (`Http`); `crates/licash-wallet/src/lib.rs` (`hub_url`, `answer`, `post_again`).

### Base URLs

- A hub is reached at a base URL: `https://` or `http://`, a host, an optional port, an optional path prefix, and no trailing `/`. A route is requested at the base URL followed by the route's path, for example `https://hub.example/v1/info`.
- A base URL MUST NOT hold a query, a fragment, user information, a backslash, whitespace or a control character, since the requests made at it would become others. The reference wallet refuses such a URL for a hub it does not know yet, and trims a trailing `/`.
- A hub MAY be reached at several URLs: its clearnet URL and an onion service's, say. The same router serves them all. The hub tells them in `urls` of its info ([The info document](#the-info-document)).
- An onion service URL as a hub names it is `http://`, a v3 onion host of 56 characters from `a` to `z` and `2` to `7`, and at most a port, with no path. The reference wallet uses one only over Tor, only for a hub it already trusts, and only standing in for a base URL that is `https://`. It asks the hub's own URL when the onion service does not open.
- **Reference default:** the reference wallet refuses to learn a new hub over plain `http://` unless the host is an onion service or this machine, the network is regtest, or it already knows a hub at that URL, since anyone on the way could answer for the hub.
- **Reference default:** the reference client follows at most 5 redirects, each to an `https://` URL, or an `http://` URL of an onion service, whose host may be public (not this machine, a private network or a local name).

### Requests and answers

- Outside `/v1/contracts/`, every route is a GET without a body (`GET /v1/inbox` and `GET /v1/chain/tweaks` take a query) or a POST of a JSON body, with `Content-Type: application/json`. A POST route that reads a body needs it: `POST /v1/lock/{id}/decide` reads none.
- The routes under `/v1/contracts/` differ: `quote` is a GET with a query, `open`, the openings' routes and the setup's `paid` are POSTs, and the upload of a part of a contract setup is a PUT whose body is the part's bytes. Their bodies and answers are bytes, laid out in [08-opening.md](08-opening.md) and [10-recovery.md](10-recovery.md), but for the setup's `paid` (a JSON body) and the setup's status (a JSON answer).
- A hub reads the JSON body of a route outside `/v1/contracts/` as UTF-8, ignores the fields it does not know, and answers `invalid` (400) to a body that is not JSON, lacks a field, holds a field of another type, or comes without a JSON content type, and to a query that does not decode.
- An answer that succeeds has status 200 and a JSON body with `Content-Type: application/json`, except `GET /health` (the text `ok`), [shared inbox batches](15-delivery.md#shared-inbox-batches) (binary) and the routes under `/v1/contracts/`, which [the table](#routes) marks. Every refusal outside `/v1/contracts/` is a problem ([Problems](#problems)). The `{id}` of a lock or of a backup object in a path is 32 bytes in hexadecimal, written lowercase and read in either case, and refused as `invalid` (400) when it is not 32 bytes of hexadecimal. The `{id}` of an opening and the `{digest}` of a setup under `/v1/contracts/` have the same form (64 digits) and are refused with status 400 and a plain-text reason ([Problems](#problems)).
- A hub sets no fallback: a path it does not serve answers 404, and a path it serves asked with another method answers 405, both with an empty body and no problem. The bounds on the body run before them: a body past the length limit, or still arriving after 60 seconds, gets that bound's problem instead (`invalid` (400), or `unavailable` (503) when the hub is busy). A client reads any answer that is neither 2xx nor a problem as `unavailable`, with the status as its reason.
- The server speaks HTTP/1.1. A client SHOULD NOT depend on any other version.

### Cross-origin reads

- Every answer of a hub, refusals included, carries `Access-Control-Allow-Origin: *`, so that a wallet in a web page of any origin reads it. A preflight (`OPTIONS`) is answered before any route, allowing the methods GET and POST and the header `Content-Type` only, for 86400 seconds, and never credentials.
- A PUT or a header of any other name is not allowed to a page: the upload of a contract setup is out of a browser's reach.

### No authentication

A hub reads no cookie, no `Authorization` header and no address as authority. Each request carries in its body what authorizes it, and the routes that only read (info, a lock's state, backups, the inbox feed, tweaks) are public.

### Limits a client can meet

- **Reference default:** a body outside `/v1/contracts/` is at most 4 MiB (4194304 bytes), within which a lock of the most inputs and outputs the protocol allows fits with its witness. A longer body is refused as `invalid` (400) with a message that names the limit ("the request's body is past its length limit, 4194304 bytes"). The contracts' routes have limits of their own ([08-opening.md](08-opening.md), [10-recovery.md](10-recovery.md)).
- **Reference default:** a proposal longer than any valid one is refused as `invalid` (400) before it is decoded: a proposal of more than 9525 bytes ("a proposal longer than any valid one"), or a signed proposal of more than 26171 bytes ("a signed proposal longer than any valid one").
- **Reference default:** a body must arrive within 60 seconds of its request's head, else the request is refused as `invalid` (400) ("the request's body came too slowly"); a body that breaks off is refused as `invalid` too.
- **Reference default:** at most 256 requests outside `/v1/contracts/` are served at once, once their bodies arrived, and at most 1024 bodies arrive at once, in at most 1 GiB of bytes between them. A request past any of these is shed at once, not queued: it is answered `unavailable` (503) with the message "the hub is too busy now". The health route is never shed ([Health](#health)).
- **Reference default:** at most 1024 connections are open at once, and one more is closed unanswered. A connection that does not finish its TLS handshake or its request headers within 30 seconds, or stays idle for 30 seconds, is closed.
- **Reference default:** at most 4 requests of the tweaks route ([18-chain-data.md](18-chain-data.md)) are answered at once, each held until its answer is sent or 120 seconds pass. A fifth is answered `unavailable` (503) with the message "too many tweak requests now: later".
- **Reference default:** a hub with contracts serves at most 8 requests of its `/v1/contracts/` routes at once to one source. A ninth is answered 503 with a plain-text body ("too many contract requests of yours at once: retry later"), which is no problem ([Answers that are no problem](#answers-that-are-no-problem)).
- **Reference default of the reference client:** a request has 30 seconds to connect and 90 seconds in all, and a POST of more than 1 MiB has 120 seconds plus one second for each 32768 bytes of its body. It reads at most 4 MiB of an answer and sends `User-Agent: licash/<major version of the software>`.

### Source of a request

- A service acting for its own clients (a swap provider, a bridge) SHOULD name them in `X-Forwarded-For` on the requests it makes to a hub, as the addresses of the chain separated by commas, the last the client's TCP peer.
- **Reference default:** a hub counts a request against a source: an onion service's circuit, else the TCP peer's address with its port left out. Where the peer is a proxy the operator trusts, the source is the first address from the right of `X-Forwarded-For` that is not a trusted proxy (the leftmost if every one is). It reads at most 16 addresses, each an IP address alone, and refuses a trusted proxy's header that does not parse, or is longer, as `invalid` (400) with a problem document, on the contracts' routes. An untrusted peer's header is ignored.

### Retries

- A client that gets no answer, or `unavailable`, MAY repeat the same request later with the same body. It MUST NOT change the body of a request whose answer it did not see.
- A hub answers `unavailable` also to an internal failure, so a repeated request may find the first one done. The hub answers a repeated offer of the same proposal with the same offer, a repeated release of a released spend with its unlock again, and a repeated write of the same backup object paid by the same spend with the same answer ([05-payments.md](05-payments.md), [17-backups.md](17-backups.md)). Other chapters say where a repeat is safe.
- **Reference default of the reference wallet:** for a request that does the same however often it is made, it asks again after 1 second and then after 2 seconds while the hub answers `unavailable`, then gives up. When a hub refuses a payment as `fee`, it reads the hub's info again and pays the new fees once, unless they pass what its owner agreed ([Fees that rise](#fees-that-rise)).

## Bytes and numbers in JSON

**Reference:** `crates/licash-api/src/lib.rs` (`Hex`, `Info`, `Fees`); `crates/licash/src/crypto.rs` (`serialize_fixed`, `deserialize_fixed`); `crates/licash/src/address.rs` (`Address`).

- A body is a JSON object. Names are lowercase with underscores. A reader MUST ignore a field it does not know.
- Bytes are `hex(N)` or `hex`, as in the [README](README.md): written in lowercase, read in either case, two digits for each byte, no prefix. A string of an odd length or with another character is refused as `invalid`, and so is a field of a fixed width (such as `address`, a signature or a 32-byte identifier) whose length differs.
- Amounts are integers. A field whose name ends in `_msat` is in msat. The amounts of contracts (`min_cap`, `max_cap`, `funds`, `reserve`, `fee`, `own_setup_fee`) are in satoshis. An integer is a JSON number with no fraction and no exponent, up to $`2^{64} - 1`$ where the field is a `u64` and up to $`2^{63} - 1`$ where it is an `i64`. A reader MUST read it as an exact integer, not as a floating point number.
- A unit of an enumeration is a lowercase string with underscores, such as `pay`, `refund`, `hash`, `tx`, `point`.
- A field that has no value is left out, not written as `null`, with these exceptions: `locks` in the info document is written as `null` when the hub follows no chain; a lock's state writes `settled` and `preimage` as `null` while it has none ([06-locks.md](06-locks.md)); and an entry of the `payments` of an inbox take and of the `acks` of an inbox acks is `null` when it has none ([15-delivery.md](15-delivery.md)). In the info document a reader MUST read a `null` as an absent field for those fields that have no value when absent: `protocol`, `software`, `revision`, `locks`, `nostr`, `tweaks`, `contracts`, `proof`, `keeping`, `max_outputs`, `backups`, `tx_min_depth`, `funds`, `windows` and `own_setup_fee`. A field that stands for a value when absent (an amount of `fees`, a list, a flag, a duration) takes no `null`: the reference refuses an info that has a `null` for `fees.spend`, `fees.lock`, `fees.refund`, `fees.output_msat`, `relays`, `urls`, `features`, `keeping.kept_for_secs`, `backups.kept_for_secs`, `contracts.full` or `range.year_blocks` or `range.own_setup_bls12_381`, and a hub MUST NOT write one. Elsewhere a reader MUST read an absent optional field and a `null` as the same.
- `Info.address` is one string of 198 hexadecimal digits: the three points $`B_s \mathbin{\Vert} B_v \mathbin{\Vert} B_h`$ of an owner's address, 99 bytes, none the identity ([02-notes.md](02-notes.md)).

## Problems

**Reference:** `crates/licash-api/src/lib.rs` (`Problem`, `Code`); `crates/licash-api/src/text.rs` (`remote`, `terminal`, `MAX_REMOTE`); `apps/hub/src/lib.rs` (`Failure`); `crates/licash-hub/src/lib.rs` (`Refusal`).

A hub refuses a request outside `/v1/contracts/` with an HTTP status and a JSON body of two required fields (the routes under `/v1/contracts/` answer as [Answers that are no problem](#answers-that-are-no-problem) says):

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `code` | string | yes | One of the codes below. |
| `message` | string | yes | A sentence for people, in English. |

For example:

```json
{"code":"spent","message":"an input is already spent"}
```

The status follows from the code, as the table gives it. A client MUST decide by the `code`, not by the message. Every code but `unavailable` is a refusal of this request as it stands (`unexpired` says to ask again once the lock has expired). `unavailable` is a hub that cannot serve now: a client retries later ([Retries](#retries)).

| Code | Status | Meaning |
| --- | --- | --- |
| `invalid` | 400 | The request does not decode or verify: malformed JSON, path or query, a field of the wrong type, width or hex, a body past the limit or too slow, a branch of more outputs than the hub accepts ([Versions and features](#versions-and-features)), a spend too large to be cited in a dispute, a note offered in too many spends not released, a transaction lock whose transaction fails its checks, a refund on release that the releases do not allow ([06-locks.md](06-locks.md)), a lock notice that does not verify ([15-delivery.md](15-delivery.md#the-lock-notice-feed)). |
| `unknown_keyset` | 404 | The keyset named is not one of the hub's. |
| `unknown_offer` | 404 | The hub made no offer for this proposal (a release without an offer). |
| `not_issued` | 404 | Defined by the protocol. The reference hub never answers it. |
| `unknown_lock` | 404 | The hub holds no lock with this identifier. |
| `unknown_object` | 404 | The hub keeps no backup object under this id, or none now ([17-backups.md](17-backups.md)). |
| `unpaid` | 402 | The spend that pays for a request pays less than the request costs: a backup write ([17-backups.md](17-backups.md)). |
| `timed` | 409 | A timed spend is offered where only untimed spends are served: it is served at `POST /v1/lock`. |
| `spent` | 409 | An input is already spent. |
| `reissued` | 409 | An output is already issued. |
| `fee` | 409 | The public fee of a branch is below the hub's fees ([Fees](#fees)). |
| `not_a_lock` | 409 | The proposal is not a plainly authorized timed lock, or is a transaction lock where only a hash lock or a point lock is served. |
| `checkpoint` | 409 | The lock names a checkpoint the hub does not follow. |
| `timing` | 409 | The lock's expiry or depth is outside what `locks` of the info allows. |
| `preimage` | 409 | Not the preimage of the lock's hash, nor the scalar of its point, nor the signature its terms require of this proposal ([06-locks.md](06-locks.md#signature-terms)): a preimage of a signature lock and a signature of a lock of another kind are this too. |
| `settled` | 409 | The lock was settled the other way (or, for a lock notice, at all), or the request was voided ([06-locks.md](06-locks.md#voiding-a-lock-request-post-v1lockvoid)) and is no more admitted. |
| `admitted` | 409 | The hub admitted this lock, so it is no more voidable: its certificate is at `POST /v1/lock`, its state at `GET /v1/lock/{id}`. |
| `lock_expired` | 409 | The lock expired before it was paid: it is refunded. Also a lock notice of a lock whose expiry height the hub's tip has reached. |
| `unexpired` | 409 | The lock has not expired at depth: retry later. |
| `activated` | 409 | The lock was activated on Bitcoin in time: it pays. |
| `declined` | 409 | A swap provider or a bridge takes no such request ([12-swaps.md](12-swaps.md), [19-bridge.md](19-bridge.md)). A hub never answers it. |
| `taken` | 409 | A backup id holds another object, or the spend paid for another ([17-backups.md](17-backups.md)); a lock has another notice already ([15-delivery.md](15-delivery.md#the-lock-notice-feed)). |
| `full` | 507 | The hub keeps all the backup objects it will ([17-backups.md](17-backups.md)). |
| `unavailable` | 503 | The hub cannot serve now: it is behind the chain or follows none, its contracts do not yet all read transaction locks, point locks or signature locks, it is too busy, it halted, or a failure of its own. |
| `unknown` | 409 | Not a code any service writes: what a client reads a code it does not know as ([Unknown codes](#unknown-codes)). |

### How failures answer

- A request whose body or query does not decode answers `invalid` (400), with a message that is free text (the reference's is the text of its web framework's rejection). A path parameter that is not UTF-8 once percent-decoded answers 400 with a plain-text body, no problem. The `{id}` of a lock or of a backup object that is not 32 bytes of hexadecimal stays a problem `invalid` (400).
- A refusal by the hub's rules answers the code of the table, with a message that says why.
- Any failure of the hub's own (its storage, a task that failed) answers `unavailable` (503) with the message "the hub cannot serve now", and nothing of it is told.
- A hub that halted because its database changed under it answers `unavailable` to each request that reads its ledger, and its health route answers 503 with the message "the hub halted".

### Unknown codes

A client reads a code it does not know as `unknown`, which it treats as a refusal read by its message alone: not as `unavailable`, and not as a success. It never retries on it. A code of an earlier version that the protocol dropped, such as `unlinked` and `expired`, reads so too.

### Answers that are no problem

- A client meets an answer with a plain-text or an empty body, no problem document, in these places: on a path or a method a hub does not serve (404 and 405, an empty body); and on the routes under `/v1/contracts/`, which answer an error as its status and a plain-text reason in UTF-8 ([08-opening.md](08-opening.md), [10-recovery.md](10-recovery.md)), with 408 and 413 for the time and the size those routes allow. The 503 that sheds a request of those routes is plain text too ("too many contract requests: retry later", "too many contract requests of yours at once: retry later"). The shedding of the other routes is a problem ([Limits a client can meet](#limits-a-client-can-meet)).
- A client MUST NOT parse such a body as JSON. It decides by the status, as the chapter of the route says (for example 202 on a step of an opening means "ask again later", and 409 a quote that is stale), and by a header where that chapter names one (`Licash-Spend` on the refusal of a setup's payment, [08-opening.md](08-opening.md)), and shows the text only as a peer's message ([Showing a peer's message](#showing-a-peers-message)).
- A client that reads every answer as a hub's, as the reference wallet does for the routes outside `/v1/contracts/`, reads a non-2xx answer whose body is no problem as `unavailable` with the status as its reason.

### Showing a peer's message

- A client MUST NOT show or keep a peer's message as it came. As read from the wire, the reference client replaces each control character (Unicode category Cc) and each of these characters by U+FFFD: U+061C, U+200B to U+200F, U+202A to U+202E, U+2060 to U+2064, U+2066 to U+2069 and U+FEFF. It then keeps at most 512 characters: of a longer text, the first 511 followed by `…` (U+2026).
- A client that prints a peer's text to a terminal MUST NOT let it carry control sequences: it writes each control character but newline and tab, and each character of the list above, as an escape (`\u{1b}` for escape, `\r` for carriage return), and leaves other text as it is.

## The info document

**Reference:** `crates/licash-api/src/lib.rs` (`Info`, `Software`, `Locks`, `Contracts`, `ContractRange`, `ContractWindows`, `identity`, `proves`, `MAX_RELAYS`, `INFO`); `crates/licash-hub/src/lib.rs` (`Hub::advertise`); `apps/hub/src/lib.rs` (`info`); `apps/contracts/src/hub.rs` (`Openings::advertise`); `apps/hub/src/tweaks.rs` (`Tweaks::first`); `crates/licash-api/src/inbox.rs` (`Terms`); `crates/licash-api/src/backups.rs` (`Terms`); `crates/licash-api/src/host.rs` (`remote_relay`).

`GET /v1/info` answers a JSON object, read afresh on each request: a hub changes its fees, its locks and its height over time. It is the hub's statement of what it is, what it charges and what else it serves.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `protocol` | `u32` | no | The protocol version the hub speaks ([Versions and features](#versions-and-features)). Absent from a hub that predates it. Not part of the identity. |
| `software` | object | no | The software the hub runs (below). Not part of the identity. |
| `keysets` | array of `hex` | yes | The hub's keysets, each as the bytes [02-notes.md](02-notes.md) defines, in the order the hub chooses (the reference hub orders them by identifier). A client takes each keyset's identifier from those bytes. |
| `address` | `hex(99)` | yes | The hub's own owner address $`B_s \mathbin{\Vert} B_v \mathbin{\Vert} B_h`$: the address of the notes paid to the hub, and the key of its identity. |
| `fees` | object | yes | What the hub charges ([Fees](#fees)). |
| `locks` | object or `null` | no | The locks the hub admits (below). `null` or absent while the hub follows no chain. |
| `nostr` | `hex(32)` | no | The x-only key the hub announces itself under on Nostr ([14-discovery.md](14-discovery.md)): an announcement of its URL by another key is not the hub's. |
| `tweaks` | `u32` | no | The height of the first block whose silent payment tweaks the hub serves at `GET /v1/chain/tweaks`, if it serves any ([18-chain-data.md](18-chain-data.md)). |
| `relays` | array of string | no | URLs of the Nostr relays the mailboxes of the hub's wallets are on, where payers send the payments of notes at this hub ([15-delivery.md](15-delivery.md)). Left out when empty. |
| `contracts` | object | no | Present only when the hub opens recovery contracts: what it offers (below). |
| `urls` | array of string | no | The base URLs the hub says it is reached at. Left out when empty. Not part of the identity. |
| `proof` | `hex(64)` | no | The hub's signature of its identity ([The hub identity](#the-hub-identity)). Absent while the hub has no lock checkpoint. |
| `features` | array of string | no | What the hub takes beyond this version of the protocol, by name ([Versions and features](#versions-and-features)). Left out when empty. Not part of the identity. |
| `keeping` | object | no | Present only when the hub keeps payments in its inbox: what it asks for it ([15-delivery.md](15-delivery.md)). Not part of the identity nor of the fees. |
| `max_outputs` | `u32` | no | The most outputs the hub accepts in a branch of a spend, offer or lock ([Versions and features](#versions-and-features)). Not part of the identity. |
| `backups` | object | no | Present only when the hub keeps backup objects: what it asks for it ([17-backups.md](17-backups.md)). Not part of the identity. |

A client MUST read as unknown each optional field that is absent. Which optional fields a reference hub fills, and when:

- `contracts` is present when the hub runs the contracts' routes, and `keeping` and the feature `note` when it runs the inbox routes, and `backups` when it runs the backups routes. A client calls those routes only when the field says the hub serves them.
- `tweaks` is present once the hub's tweak index has chosen its first block, which can be before it holds a block. The route exists from the start of the index and answers `unavailable` ("no tweaks indexed yet") until the first block is chosen.
- `nostr` is always present at a reference hub. `proof` is present once it has a lock checkpoint, and `locks` once it has a checkpoint and has scanned the chain.
- In `contracts` the reference hub always states `funds` and `windows`, and `full` only when it is `true`. In `range` it states `year_blocks` only when it is not 52560, `own_setup_fee` only when it opens contracts under holders' own setups, and `own_setup_bls12_381` only when it is `true`.
- `relays` and `urls` are the operator's: the relays the hub's wallets use, and the URLs the operator announces and its onion service's once that runs.

### `software`

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `name` | string | yes | The software's name. The reference hub says `licash-hub`. |
| `version` | string | yes | Its major version alone, such as `0`. |
| `revision` | string | no | The revision it was built of, only if its operator asks it to be told: a revision tells anyone which hubs a flaw found in it is in. |

### `locks`

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `checkpoint` | `hex` | yes | The bytes of the checkpoint new locks name ([11-statement.md](11-statement.md)). Its network is the hub's. |
| `height` | `u32` | yes | The block height the hub scanned to. |
| `window` | `u32` | yes | A lock's expiry, depth and `reaction` fit within `window` blocks of the height the hub admits it at. |
| `reaction` | `u32` | yes | Blocks the hub needs to produce and confirm a response. |
| `min_depth` | `u32` | yes | The least activation depth of a lock, in blocks. |
| `max_headers` | `u32` | yes | A lock is decided within this many blocks of its checkpoint. |
| `tx_min_depth` | `u32` | no | The least activation depth of a transaction lock. When absent, the depth is `min_depth`. A client uses at least 1 block either way. |

[06-locks.md](06-locks.md) defines how a lock's expiry and depth are checked against these. **Reference default:** `window` 144, `reaction` 6, `min_depth` 3, `tx_min_depth` 6, `max_headers` 4032.

### `contracts`

The terms a hub offers now. A hub's quote, not its info, binds a contract ([08-opening.md](08-opening.md)).

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `mock` | boolean | yes | The hub opens contracts under a mock authority, for regtest only: anyone "proves" anything and a contract protects nothing. |
| `range` | object | yes | The caps and durations a holder chooses among, and what each costs (below). |
| `funds` | `u32` | no | The most of one contract's cap the hub lends now, in satoshis: the part its holder does not fund. Absent when not known. |
| `full` | boolean | no | `true` when the hub refuses new openings now. Left out when `false`. |
| `windows` | object | no | The windows of a recovery without the hub, as it quotes them now. Absent from a hub before they were chosen by each hub. |

`range`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `min_cap` | `u32` | yes | The least cap of a contract, in satoshis. |
| `max_cap` | `u32` | yes | The most cap of a contract, in satoshis. |
| `min_blocks` | `u32` | yes | The least number of blocks from a contract's opening to its close. |
| `max_blocks` | `u32` | yes | The most such blocks. |
| `per_coin` | `u32` | yes | A contract's cap is at most this many times the value of the coin its holder deposits. Hubs now state `4294967295`, which is no bound, and enforce none. |
| `reserve` | `u64` | yes | The holder's reserve, from her deposit, returned as the contract closes, in satoshis. |
| `fee` | `u64` | yes | The hub's fixed fee for an opening, from her deposit, in satoshis. |
| `ppm_year` | `u32` | yes | Millionths of the part of the cap the hub funds charged for each year of blocks the contract lasts, rounded down. |
| `ppm_year_funded` | `u32` | yes | The same for the part the holder funds. |
| `year_blocks` | `u32` | no | The blocks in the year the interest counts by. Left out when it is 52560 (144 blocks a day for 365 days), and read as that when absent. |
| `own_setup_fee` | `u64` | no | The fee beyond `fee`, in satoshis, for a contract whose proofs verify under its holder's own Groth16 setup. Absent when the hub opens none. |
| `own_setup_bls12_381` | boolean | no | `true` when the hub also takes holders' own setups on BLS12-381 ([08-opening.md](08-opening.md)), at their own routes and for the same `own_setup_fee`. Left out when `false`. |

For example, the range a test pins:

```json
{
  "min_cap": 131071,
  "max_cap": 134217727,
  "min_blocks": 432,
  "max_blocks": 26280,
  "per_coin": 4294967295,
  "reserve": 20000,
  "fee": 3000,
  "ppm_year": 10000,
  "ppm_year_funded": 0
}
```

`windows`, all in blocks:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `response` | `u32` | yes | Blocks the hub has to respond to her request in, at least. |
| `contest` | `u32` | yes | Blocks she has to contest its response in. |
| `assert` | `u32` | yes | Blocks from its response to its assertion's deadline. |
| `challenge` | `u32` | yes | Blocks she has to challenge its assertion in. |
| `answer` | `u32` | yes | Blocks it has to answer her challenge in. |

### `keeping`

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `min_fee_msat` | `u64` | yes | A spend's public fee, in all, must be at least this for the hub to keep its payment for the payee. A payment paying less is released all the same and not kept. |
| `kept_for_secs` | `i64` | no | How long the hub keeps a payment, in seconds, from its release. When absent: 126230400 (four years and a day). |

[15-delivery.md](15-delivery.md) defines the inbox.

### `backups`

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `price_msat` | `u64` | yes | What a write pays the hub beyond the fee the spend itself owes. |
| `kept_for_secs` | `i64` | yes | How long the hub keeps an object, in seconds, from its write or renewal. |

For example, the terms a test pins: `{"price_msat":2000,"kept_for_secs":7776000}`. [17-backups.md](17-backups.md) defines the objects.

### `relays`

A client reads the first 8 URLs of the list and ignores the rest, so that a hub cannot lead its wallets, or payers to them, to any number of relays. A wallet reaches a relay a hub names only if it is `wss://` of a public host, or `ws://` or `wss://` of an onion service, and holds no credentials. On regtest, whose relays run on the machine itself, it reaches any. Of these, the relays of the mailboxes of the hub's wallets are those the payer sends to ([15-delivery.md](15-delivery.md)).

### The hub identity

A hub is known by its `address`. Its identity binds the network, the address, the Nostr key and the keysets together, so that a payer who knows a hub by its address alone can tell the keysets of that hub from those another server says under the same address.

The identity is $`\mathrm{TH}(\texttt{"licash/hub/identity/v1"}, \mathit{network}, \mathit{address}, \mathit{named}, \mathit{nostr}, \mathit{count}, \mathit{id}_1, \ldots, \mathit{id}_n)`$: the tag's 22 ASCII bytes followed by these fields in this order, with nothing between them:

| Field | Size | Value |
| --- | --- | --- |
| `network` | 1 | The byte of the hub's network: `0` Bitcoin, `1` regtest, `3` signet, `4` Mutinynet ([01-primitives.md](01-primitives.md)). `2` is unassigned. |
| `address` | 99 | $`B_s \mathbin{\Vert} B_v \mathbin{\Vert} B_h`$ as in `address`. |
| `named` | 1 | `0x01` if the info has `nostr`, else `0x00`. |
| `nostr` | 32 | The x-only key of `nostr`, or 32 zero bytes if absent. |
| `count` | 4 | `BE32`, the number of keysets. |
| `ids` | 32 each | The identifier of each keyset, in the order of `keysets`. |

The bytes hashed are the tag's 22, then 137 for the fields before `ids`, then 32 for each id: $`159 + 32n`$ for $`n`$ keysets. The identifier of a keyset is the one [02-notes.md](02-notes.md) gives it, 32 bytes. A `nostr` that is not 32 bytes of hexadecimal makes the identity undefined: a client that verifies a `proof` refuses such an info. Of the info's fields, only the network, `address`, `nostr` and `keysets` are in the identity: not `fees`, `locks`, `urls`, `features`, `relays`, `tweaks`, `keeping`, `max_outputs`, `backups`, `contracts`, `protocol` and `software`.

`proof` is a BIP340 signature, 64 bytes, of the 32-byte identity as the message, by the x-only key of $`B_s`$, the first point of `address`. A client verifies it so:

1. It knows its network. It refuses a hub whose `locks.checkpoint` names another network.
2. It computes the identity from the info as above, with its own network byte.
3. It verifies `proof`, which MUST be 64 bytes, as a BIP340 signature ([01-primitives.md](01-primitives.md)) of the identity under the x-only key of $`B_s`$. A `proof` that is not 64 bytes or does not verify makes the whole info refused: it is another identity's, whoever made it. Since the network byte is in the identity, a proof the hub made on another network does not verify under the client's.
4. A hub with no `proof` is not proved. The reference wallet keeps nothing that a hub says without one, and takes no hub new to it without one.

The proof says which keysets are the hub's. It does not say that the hub holds their keys or uses no other: each grant and issuance proves that itself ([05-payments.md](05-payments.md), [03-note-proofs.md](03-note-proofs.md)). A swap provider that tells of the hubs it works with states the hub's keysets by their identifiers with the hub's own `proof` and `nostr`, at most 64 identifiers, and a verifier computes the same identity from them ([12-swaps.md](12-swaps.md)).

**Reference default:** the reference wallet takes into its wallet only a hub that lists exactly one keyset, which every user of the hub shares. It keeps the keysets a hub first proved for good: a hub that later shows other keysets under the same address is kept as a dispute, and the wallet adds it no more.

### Several URLs of one hub

`urls` and every URL a client reaches the hub at are not in the identity, so nothing binds one to the hub by itself. A client MUST therefore:

- take a URL from `urls` only from a hub it already trusts;
- read `GET /v1/info` at a URL it learned another way, and take the hub there as the known hub only when the info proves the same `address` as the hub it knows.

The reference wallet treats the `https://` form of the URL it knows a hub at as that hub when it shows the same keysets, and it uses an onion URL from `urls` as in [Base URLs](#base-urls).

## Versions and features

**Reference:** `crates/licash-api/src/lib.rs` (`PROTOCOL`, `Info::features`, `Info::outputs_allowed`, `FEATURE_REFUND_RELEASED`, `FEATURE_LOCK_VOID`, `FEATURE_TX_LOCKS`, `FEATURE_POINT_LOCKS`, `FEATURE_SIGNATURE_LOCKS`, `FEATURE_DUST_DONATIONS`, `FEATURE_FORCED_DISPUTES`); `crates/licash-api/src/inbox.rs` (`FEATURE_NOTE`); `crates/licash-hub/src/lib.rs` (`Hub::advertise`, `Hub::max_outputs`, `Reads`); `apps/hub/src/lib.rs` (`info`); `apps/contracts/src/hub/outputs.rs` (`allowed`).

### Protocol version

- `protocol` is `2`. It covers the JSON bodies of the hub API, the notes they carry, the messages that open a contract, and the contracts' transactions and programs.
- It is raised with a change that a side speaking the version before cannot take. A change both sides take, such as a field the other may leave out or a feature named, leaves it. Version 1 had notes of fixed denominations; version 2 has value notes of any amount.
- A hub that does not tell `protocol` predates it, and its version is not known. A client reads it so and does not refuse it for that alone.
- The reference wallet does not refuse a hub that tells another version. When such a hub refuses one of its requests, the wallet appends both versions to the message. A client SHOULD tell its user that a hub speaks another version when a request is refused.

### Features

`features` is a set of strings: its order means nothing, and a client MUST ignore a name it does not know. A client MUST use what a feature gates only at a hub that names it, and a hub that names a feature MUST serve what it promises.

| Feature | The hub promises | A client may, only when it is named |
| --- | --- | --- |
| `refund-released` | It serves `POST /v1/refund/released`, the refund of a lock before it expires, on the release of its Pay outputs by their owners ([06-locks.md](06-locks.md)). | Ask for that early refund. Hubs before it have no such path. |
| `lock-void` | It serves `POST /v1/lock/void`, which issues the refund branch of a lock request it never admitted ([06-locks.md](06-locks.md#voiding-a-lock-request-post-v1lockvoid)). | Ask that refund of a refused lock request. Hubs before it have no such path. |
| `tx-locks` | It admits locks of a transaction's terms (the `transaction` field of `POST /v1/lock`, decided at `POST /v1/lock/{id}/decide`): every one of its contracts reads them ([06-locks.md](06-locks.md)). | Make a transaction lock there. |
| `point-locks` | It admits point locks: timed locks paid by the scalar of a point rather than a preimage, which every one of its contracts reads ([06-locks.md](06-locks.md)). | Make a point lock there, and a swap of notes between hubs that both name it ([12-swaps.md](12-swaps.md)). |
| `signature-locks` | It admits signature locks: timed locks paid by the signature of a key over the lock's own proposal id, which the graph it quotes reads (22 or later), and serves `POST /v1/lock/accept` ([06-locks.md](06-locks.md)). | Make a signature lock there, which returns the payee's signed receipt. |
| `dust-donations` | It takes a dust donation ([Dust donations](#dust-donations)). | Give it a balance too small to pay out. |
| `note` | It keeps the sealed note of a payment with it ([15-delivery.md](15-delivery.md)). Hubs before it drop one. | Send a note with a payment to be kept there. |
| `inbox-batches` | It serves [shared inbox batches](15-delivery.md#shared-inbox-batches). | Read the binary head and numbered batches. |
| `forced-disputes` | It disputes a contract's claim on its holder's request though the claim is owed whole, and serves `POST /v1/contracts/openings/{id}/dispute` ([10-recovery.md](10-recovery.md)). It is named only by a hub built for tests of disputes, on a test network. | Ask it, to try its wallet's contest of a false response. |

`cosign` is a feature of swap providers, not of hubs ([13-swaps-onchain.md](13-swaps-onchain.md)).

When the reference hub names them:

- `dust-donations`, `refund-released` and `lock-void` always.
- `note` and `inbox-batches` while it runs its inbox.
- `forced-disputes` while it is built and told to dispute on request.
- `tx-locks` while every contract it has not ended reads transaction locks (is of a graph that does) and the hub quotes such a graph. A hub with no contracts never names it.
- `point-locks` while every contract it has not ended reads point locks and the hub quotes a graph that does. A hub with no contracts never names it.
- `signature-locks` while the hub quotes a graph that reads signature locks (22 or later), whatever the graphs of its live contracts. A hub with no contracts never names it. The holder of a contract of an earlier graph can claim no signature lock on Bitcoin, and its program can't read a signature lock the holder paid, so such a holder can claim again notes it spent into one: on a test network the hub accepts that loss, up to the contract's cap.

### Limits the info states

- `max_outputs`: the most outputs of a branch of a spend, offer or lock the hub accepts. A hub accepts 16 outputs always, and states `max_outputs` only when it accepts more. A client reads an absent `max_outputs` as 16, and reads a stated one as it is, at most 64, the protocol's most: a stated value below 16 (even 0) stays as stated and does not become 16. The hub refuses a branch of more outputs than it states as `invalid`.
- **Reference default:** the reference hub accepts 64 while every contract it has not ended reads such spends and it quotes a graph that does, and 16 otherwise, so that it could always cite a spend against a claim of its notes.
- `relays`: a client reads the first 8 ([`relays`](#relays)).
- A proposal spends at most 64 inputs.

## Fees

**Reference:** `crates/licash-api/src/lib.rs` (`Fees`, `SpendFee`, `NoteFee`, `Fee`, `DUST_DONATION_MOST`); `crates/licash-hub/src/lib.rs` (`Hub::offer_held`, `Hub::is_dust_donation`, `Hub::pays_hub`); `crates/licash-hub/src/locks.rs` (`Hub::check_fees`); `crates/licash-wallet/src/lib.rs` (`agreed_fees`); `crates/licash-wallet/src/dust.rs` (`hub_dust`); `apps/contracts/src/holder/fees.rs` (`SANE`, `agree`).

A hub never sees the amounts of notes, so it charges flat: a number of msat that does not depend on the amount. Each fee is public in the branch it is paid in, as that branch's public fee ([05-payments.md](05-payments.md), [06-locks.md](06-locks.md)).

### `fees` in the info

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `spend` | object | no | The fee of a spend. |
| `lock` | object | no | The fee of a lock's pay branch. |
| `refund` | object | no | The fee of a lock's refund branch. |
| `output_msat` | `u64` | no | Charged besides, in msat, for each output a spend or a branch of a lock makes. Left out when 0. |

`spend`, `lock` and `refund` are each `{"base_msat": u64}` with `base_msat` required. A field of `fees` that is absent is read as 0, so that the info of a hub before locks reads. A fee in `base` rather than `base_msat` is no fee: it is refused, so that a fee of a hub counting whole satoshis is never read as msat.

For example, fees of 100, 200 and 300 msat with 100 msat for each output:

```json
{
  "spend": {"base_msat": 100},
  "lock": {"base_msat": 200},
  "refund": {"base_msat": 300},
  "output_msat": 100
}
```

### What a branch must pay

For a branch that makes $`n`$ outputs, the hub's fee is the sum of the base of the branch and $`\mathit{output\_msat} \times n`$, in msat, saturating at $`2^{64} - 1`$. There is no rounding: every number is a whole msat.

| Branch | Fee due |
| --- | --- |
| A spend | $`\mathtt{spend.base\_msat} + \mathit{output\_msat} \times n`$, $`n`$ the outputs of the spend. |
| A lock's pay branch | $`\mathtt{lock.base\_msat} + \mathit{output\_msat} \times n`$, $`n`$ the outputs of the pay branch. |
| A lock's refund branch | $`\mathtt{refund.base\_msat} + \mathit{output\_msat} \times n`$, $`n`$ the outputs of the refund branch. |

With the fees above, a spend of 4 outputs owes 500 msat, a pay branch of 5 outputs 700 msat, and a refund branch of 5 outputs 800 msat. A branch MUST pay at least its due, and MAY pay more.

The hub refuses, before it verifies any witness, and after it refuses a branch of more outputs than `max_outputs` as `invalid`:

- a spend whose public fee is below its due, as `fee`, unless it is a dust donation;
- a lock whose pay branch or refund branch pays below its due, as `fee`, the pay branch checked first.

A lock the hub admitted already is answered with its certificate again, whatever the fees are now.

A hub that keeps payments in its inbox asks, besides, a least fee for the payment it keeps ([`keeping`](#keeping)); a payment that pays less is released and not kept, and no `fee` problem is answered.

### Fees that rise

- A hub MAY change its fees at any time, and a client reads them afresh from the info. A spend or lock made on the fees a client last read may be refused as `fee`.
- **Reference default:** the reference wallet holds, for each hub it trusts, ceilings for the four numbers (`spend.base_msat`, `lock.base_msat`, `refund.base_msat`, `output_msat`) that its owner agreed to. While the info states any one of them above its ceiling, payments and locks at that hub are refused until the owner approves the new fees. The comparison is by each number alone, not by sums. A wallet may also refuse a payment whose fee passes a maximum its user stated.
- **Reference default:** the reference wallet with recovery contracts sets the ceilings to the least of each number among the contracts that protect its notes at the hub, as the hub charged when each contract opened or as its owner approved since. It opens no contract unasked at a hub that charges more than 10 sat for a spend, for a lock's pay branch, or for a lock's refund branch, or more than 1 sat for each output.

### Dust donations

A hub that names `dust-donations` takes a spend below its due when it is a dust donation: the hub counts it as income, and a wallet so empties a balance too small to pay out ([05-payments.md](05-payments.md)).

- The spend has exactly one output.
- That output is a note of the hub's own address `address`, at position 0, whose amount is 0 msat.
- Its public fee is more than 0 and below its due. The inputs' whole value is the fee, since the witness proves the spend balanced. A fee of 0 is no donation.
- A lock is never a dust donation.

The hub still verifies the spend's witness and proofs as for any spend ([05-payments.md](05-payments.md)).

A wallet SHOULD offer to donate a balance only when it is no more than the due of a spend of one output (with the least fee a hub asks to keep a payment, if the wallet asks it to) and no more than a small fixed amount, so that a hub raising its fees cannot turn real balances into dust. **Reference default:** that amount is 10 sat (`DUST_DONATION_MOST`); no hub checks it ([05-payments.md](05-payments.md#dust-donations)).

### The other fee shape

Swap providers, and the Lightning and deposit services they run, see the amount they move and so state a fee of two numbers, in their own info ([12-swaps.md](12-swaps.md), [13-swaps-onchain.md](13-swaps-onchain.md)):

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `base_msat` | `u64` | yes | The fixed part, in msat. |
| `ppm` | `u64` | yes | Parts per million of the amount moved. |

The fee on moving $`\mathit{amount}`$ msat is $`\mathit{base\_msat} + \lceil \mathit{amount} \times \mathit{ppm} / 1000000 \rceil`$, the product computed without overflow (128 bits), a quotient that does not fit a `u64` making the whole fee $`2^{64} - 1`$, and the sum saturating at $`2^{64} - 1`$. On whole satoshis the fee on $`\mathit{sat}`$ satoshis is the fee on $`\mathit{sat} \times 1000`$ msat, rounded up to a whole satoshi, and there is none if $`\mathit{sat} \times 1000`$ does not fit a `u64`. For example, `{"base_msat":100,"ppm":100}` owes 101 msat on 10 sat, and 2 sat on 10000 sat. A hub does not use this shape.

## Routes

**Reference:** `apps/hub/src/lib.rs` (`router`, `responding`, `info`); `crates/licash-api/src/lib.rs` (route constants); `crates/licash-api/src/inbox.rs`; `crates/licash-api/src/backups.rs`; `apps/contracts/src/lib.rs` (route constants); `apps/contracts/src/setup.rs`; `apps/contracts/src/hub.rs` (`router`).

Every route a hub serves, in its API version 1. A route under a condition that the table names is served only then: a client reads the condition in the info ([The info document](#the-info-document)). A route not served answers 404.

| Method and path | Request | Answer | Served | Chapter |
| --- | --- | --- | --- | --- |
| `GET /v1/info` | none | The info document. | Always. | This chapter |
| `POST /v1/offer` | `proposal`, `witness`, optional `holds` | `grant` | Always. | [05-payments.md](05-payments.md) |
| `POST /v1/release` | `keyset`, `signed`, `witness`, optional `keep` | `unlock`, and `kept: true` when the hub keeps the payment | Always. A hub that keeps no payments ignores `keep`. | [05-payments.md](05-payments.md), [15-delivery.md](15-delivery.md) |
| `POST /v1/inquire` | `keyset`, `at`, `notes` of `{note, signature}` | `evidence`, an array of `hex` | Always. | [05-payments.md](05-payments.md) |
| `POST /v1/lock` | `keyset`, `signed`, `witness`, optional `transaction` | `certificate` | Always. Refused `unavailable` while the hub follows no chain or is behind; a `transaction` needs `tx-locks`, a point lock needs `point-locks`, a signature lock needs `signature-locks`. | [06-locks.md](06-locks.md) |
| `GET /v1/lock/{id}` | none | `proposal`, `certificate`, `settled` and `preimage` (each `null` until known), and when it has them `signatures`, `checkpoint`, `kind`, `decision`, `acceptance` | Always. | [06-locks.md](06-locks.md) |
| `POST /v1/settle` | `lock`, `preimage` | `issuances` | Always. | [06-locks.md](06-locks.md) |
| `POST /v1/lock/accept` | `lock`, `signature` | `issuances` | Always. For signature locks: any other is refused `preimage`. | [06-locks.md](06-locks.md#post-v1lockaccept) |
| `POST /v1/lock/notices` | `id`, `ephemeral`, `sealed`, `signature` | `{}` | Always. A notice is kept only of a point or signature lock the hub admitted. | [15-delivery.md](15-delivery.md#the-lock-notice-feed) |
| `GET /v1/lock/notices?after={seq}` | query | `entries` of `{seq, notice}`, at most 32 | Always. | [15-delivery.md](15-delivery.md#the-lock-notice-feed) |
| `POST /v1/refund` | `lock` | `issuances` | Always. | [06-locks.md](06-locks.md) |
| `POST /v1/lock/{id}/decide` | none | `branch`, `issuances` | Always. For transaction locks. | [06-locks.md](06-locks.md) |
| `POST /v1/refund/released` | `lock`, `releases` | `issuances` | The feature `refund-released`. | [06-locks.md](06-locks.md) |
| `POST /v1/lock/void` | `keyset`, `signed`, `witness`, optional `transaction` (ignored) | `issuances` | The feature `lock-void`. | [06-locks.md](06-locks.md#voiding-a-lock-request-post-v1lockvoid) |
| `GET /v1/inbox?after={seq}` | query | The feed after `seq` | The hub keeps payments (`keeping`). | [15-delivery.md](15-delivery.md) |
| `GET /v1/inbox/head` | none | Binary recent entries | `inbox-batches` | [15-delivery.md](15-delivery.md#shared-inbox-batches) |
| `GET /v1/inbox/batches/{number}` | none | Binary entries in the numbered range | `inbox-batches` | [15-delivery.md](15-delivery.md#shared-inbox-batches) |
| `POST /v1/inbox/take` | `payments` of `{seq, key}` | `payments` | The hub keeps payments. | [15-delivery.md](15-delivery.md) |
| `POST /v1/inbox/ack` | `acks` of `{key, ack}` | `acked` | The hub keeps payments. | [15-delivery.md](15-delivery.md) |
| `POST /v1/inbox/acks` | `keys` | `acks` | The hub keeps payments. | [15-delivery.md](15-delivery.md) |
| `GET /v1/backups/{id}` | none | `object`, `kept_until` | The hub keeps backups (`backups`). | [17-backups.md](17-backups.md) |
| `POST /v1/backups/{id}` | `payment`, `object` | `kept_until` | The hub keeps backups. | [17-backups.md](17-backups.md) |
| `GET /v1/chain/tweaks?from={height}&count={n}` | query | An array of `{height, hash, tweaks}` | The hub runs a tweak index. | [18-chain-data.md](18-chain-data.md) |
| `GET /v1/contracts/quote?cap=&blocks=` (and `funded=`, `setup=`) | query | The Offer, bytes | The hub opens contracts (`contracts`). | [08-opening.md](08-opening.md) |
| `POST /v1/contracts/open` | The Opening, bytes | Frames, bytes, or 202 while the hub works | The hub opens contracts. | [08-opening.md](08-opening.md) |
| `POST /v1/contracts/openings/{id}` | One envelope of the holder's next message, bytes | As `open` | The hub opens contracts. | [08-opening.md](08-opening.md) |
| `POST /v1/contracts/openings/{id}/instances` | One Instance envelope, bytes | Frames, bytes | The hub opens contracts. | [08-opening.md](08-opening.md) |
| `POST /v1/contracts/openings/{id}/fold` | Her nonce and signature, bytes | The FoldOffer, bytes | The hub opens contracts. | [08-opening.md](08-opening.md) |
| `POST /v1/contracts/openings/{id}/fold/claim` | The ask and her signature, bytes | The FoldOffer, bytes | The hub opens contracts. | [08-opening.md](08-opening.md) |
| `POST /v1/contracts/openings/{id}/fold/sign` | Her partial signature (and the filing of her claim), bytes | The signed fold, bytes | The hub opens contracts. | [08-opening.md](08-opening.md) |
| `POST /v1/contracts/openings/{id}/funded` | The FundedAsk, bytes | The FundedIssued, bytes; 409 until the hub issues her funded notes | The hub opens contracts. | [08-opening.md](08-opening.md) |
| `POST /v1/contracts/openings/{id}/evidence` | Her 64-byte signature, bytes | Bytes | The hub opens contracts. | [10-recovery.md](10-recovery.md) |
| `POST /v1/contracts/openings/{id}/proof` | Her 64-byte signature, bytes | Bytes | The hub opens contracts. | [10-recovery.md](10-recovery.md) |
| `POST /v1/contracts/openings/{id}/dispute` | Her 64-byte signature, bytes | Nothing | The hub is built for tests of disputes. It names `forced-disputes` while it disputes on request. | [10-recovery.md](10-recovery.md) |
| `GET /v1/contracts/setups/{digest}` | none | The setup's status, JSON | The hub opens contracts. Answers 404 unless it opens contracts under holders' own setups (`own_setup_fee` in `contracts.range`). | [08-opening.md](08-opening.md) |
| `POST /v1/contracts/setups/{digest}/paid` | A `Release`, JSON | The setup's status, JSON | As the setup's status. | [08-opening.md](08-opening.md) |
| `PUT /v1/contracts/setups/{digest}/{part}` | The part's bytes | The setup's status, JSON | As the setup's status. | [08-opening.md](08-opening.md) |
| `GET /v1/contracts/setups-bls12-381/{digest}` | none | The setup's status, JSON | The hub opens contracts. Answers 404 unless it takes setups on BLS12-381 (`own_setup_bls12_381` in `contracts.range`). | [08-opening.md](08-opening.md) |
| `POST /v1/contracts/setups-bls12-381/{digest}/paid` | A `Release`, JSON | The setup's status, JSON | As the status of a setup on BLS12-381. | [08-opening.md](08-opening.md) |
| `PUT /v1/contracts/setups-bls12-381/{digest}/{part}` | The part's bytes | The setup's status, JSON | As the status of a setup on BLS12-381. | [08-opening.md](08-opening.md) |
| `GET /health` | none | The text `ok` | Always. | [Health](#health) |

Every JSON body of the table is specified in the chapter of its row, with the field names given there. A route of `/v1/contracts/` that the table marks bytes carries the bytes that chapter lays out, with no JSON, and answers an error as a status with a plain-text reason ([Answers that are no problem](#answers-that-are-no-problem)). `{id}` of a lock is its proposal's identifier, 32 bytes (`notices` and `accept` are not ids: `GET /v1/lock/notices` and `POST /v1/lock/accept` are the paths of the table, and a lock's state is read only at an `{id}` of 64 hexadecimal digits); `{id}` of a backup is 32 bytes the wallet chooses; `{id}` of an opening (the contract's identifier) and `{digest}` of a setup (the digest of its verifying key) are 32 bytes each, in hexadecimal of 64 digits, written lowercase and read in either case; and `{part}` is `phase1` or `phase2` ([08-opening.md](08-opening.md)). A hub serves no Lightning: swap providers do ([12-swaps.md](12-swaps.md)).

## Health

**Reference:** `apps/serve/src/shed.rs` (`HEALTH`, `shed`); `apps/hub/src/lib.rs` (`health`, `responding`).

- `GET /health` answers 200 with the body `ok` while the hub serves. It answers 503, as a problem `unavailable` with the message "the hub halted", once the hub halted because its database changed under it.
- It reads no body, takes no authentication, and is never shed: it answers while the hub is too busy to serve other requests.
- **Reference default:** a copy of the hub that answers contracts' disputes and does not lead its ledger serves only `GET /health`, so that it forks no ledger of the one that does. A client of a hub MUST NOT expect the other routes of such a copy.
