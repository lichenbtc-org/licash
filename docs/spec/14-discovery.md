# Discovery on Nostr

This chapter specifies how a hub, a swap provider or a bridge announces itself on Nostr relays, how a client reads and filters what it finds, and how it binds an announcement to the service at the announced URL before using it. A reader needs [01-primitives.md](01-primitives.md) for the notation, and knows Nostr events as NIP-01 defines them (id, BIP340 signature, tags, filters); the info documents named below are specified in [04-hub-api.md](04-hub-api.md), [12-swaps.md](12-swaps.md) and [19-bridge.md](19-bridge.md). Test vectors for this chapter are in [vectors/14-discovery.json](vectors/14-discovery.json) and [vectors/14-discovery-hub.json](vectors/14-discovery-hub.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `apps/nostr/src/lib.rs` (module summary), `apps/nostr/src/announce.rs` (`Announcement`, `Role`, `Found`)

A service announces itself by publishing one Nostr event, signed by a key of its own, that lists the URLs it answers at and the Bitcoin network of its locks. A client asks relays for the events of one role, reads them, and gets a list of candidate services.

| Party | Does |
| --- | --- |
| Hub, swap provider, bridge | Publishes its announcement and renews it every 30 minutes. |
| Wallet or other client | Asks relays for the announcements of a role, reads them, then binds each to the service at its URLs. |
| Relay | Stores and serves the events. It is not trusted: everything it serves is checked by the client. |

An announcement proves one thing: the holder of the announcing key signed these URLs at that time. It does not prove that the service at a URL holds that key, nor that the service is honest, nor that the network is the one it says. Anyone can announce any URL, including another service's. A client therefore uses a URL only after the binding of [Binding](#binding): the service at the URL names the announcing key in its own info document.

Discovery is a convenience. Wallets reach services that they are given directly by URL without it.

## The event

**Reference:** `apps/nostr/src/announce.rs` (`KIND`, `LIFETIME`, `Role`, `Announcement`, `event`)

An announcement is a NIP-01 event of kind `38338`, in the addressable range: a relay keeps only the newest event for each combination of kind, author key and `d` tag, so a key keeps one announcement per role. The author is the announcing key ([Keys](#keys)).

### Tags

An event carries exactly these three tags, in this order. The role selects the values of the first two.

| Tag | Value for a hub | Value for a swap provider | Value for a bridge | Meaning |
| --- | --- | --- | --- | --- |
| `d` | `hub` | `swaps` | `bridge` | The role (NIP-01 identifier). |
| `t` | `licash-hub` | `licash-swaps` | `licash-bridge` | The topic a client filters on. |
| `expiration` | the decimal string of $`\mathit{created\_at} + 7200`$ | the same | the same | NIP-40: the event expires 2 hours (7200 seconds) after it was signed. |

`created_at` is the time of signing, in seconds since the epoch. A reader takes the first `d` tag and the first `expiration` tag of an event. A reader does not check the `t` tag: relays filter on it.

### Content

The content is a JSON object, serialized compactly (no whitespace between tokens), at most 8192 bytes.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `urls` | array of strings | yes | Where the service answers. 1 to 4 URLs, each at most 256 bytes: see [URLs](#urls). |
| `network` | string | yes | The Bitcoin network of the service's locks: `bitcoin`, `signet`, `mutinynet` or `regtest`. A client compares it to its own network by exact string equality. |
| `name` | string | no | A name to show. Readers drop its control characters and the Unicode text direction marks and overrides (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069), then cut it to its first 64 characters (Unicode scalar values). |

A reader ignores fields it does not know. A writer emits the fields in the order above and leaves `name` out when it has none. The network names are those of the networks in [01-primitives.md](01-primitives.md).

### Example

A hub on signet, signed at `created_at` 1800000000. The `id`, `pubkey` and `sig` are placeholders for values computed as NIP-01 says: the key of the hub as 64 lowercase hex digits, the id from the other fields, the BIP340 signature over the id as 128 hex digits.

```json
{
  "id": "<64 hex digits: NIP-01 event id>",
  "pubkey": "<64 hex digits: x-only announcing key>",
  "created_at": 1800000000,
  "kind": 38338,
  "tags": [
    ["d", "hub"],
    ["t", "licash-hub"],
    ["expiration", "1800007200"]
  ],
  "content": "{\"urls\":[\"https://hub.example\"],\"network\":\"signet\",\"name\":\"Example hub\"}",
  "sig": "<128 hex digits: BIP340 signature of the id>"
}
```

## Publishing

**Reference:** `apps/nostr/src/announce.rs` (`Announcement::check`, `check_announced`, `event`, `EVERY`, `LIFETIME`), `apps/nostr/src/relays.rs` (`Announcer`), `apps/hub/src/announce.rs`, `apps/swaps/src/lib.rs` (`announce`), `apps/bridge/src/main.rs` (`announce`)

A service MUST check its own announcement before it signs it, and MUST NOT publish one that fails a check:

- It names 1 to 4 URLs.
- Each URL is at most 256 bytes, starts with `https://` or `http://` (lowercase scheme), and contains no Unicode white space character.
- Each URL parses as a URL and is `https://`, or `http://` of an onion service, except on `regtest`, where any such URL passes.

The content MUST be at most 8192 bytes. The reference does not check this when it writes (its URLs and `name` are the only parts that can make the content large, and it does not limit `name`), but a reader drops an event whose content is larger (check 5 of [Checks](#checks)), so such an event is never read. A writer SHOULD keep `name` within 64 characters, since readers cut it there.

A URL of a host that is not public ([URLs](#urls)) passes these checks off regtest but is dropped by every reader, so a service SHOULD announce public hosts only. A service that checks its configured URLs before it knows its network applies the same rules, except that an `http://` URL passes there when its host is not public, as a service on `regtest` has.

A service signs a new event with `created_at` set to the current time, the three tags of [The event](#the-event) and the content, and sends it to its relays. It publishes at start and then every 30 minutes, signing a new event each time rather than sending the old one again. An event expires 2 hours after it was signed, so a service that stops renewing disappears from relays within 2 hours.

A publication succeeds when at least one relay accepts the event. The reference publishes to every relay it is configured with.

**Reference default:** after a publication that no relay accepted, the reference tries again after 60 seconds. It waits 10 seconds for relays to connect and answer directly, and 60 seconds through a proxy or Tor. A hub starts announcing once it knows its network, and announces that network.

## Reading

**Reference:** `apps/nostr/src/announce.rs` (`filter`, `named_filter`, `read`, `newest`, `MAX_EVENTS`, `MAX_KNOWN`, `MAX_AHEAD`, `MAX_NAME`), `apps/nostr/src/relays.rs` (`discover`, `discover_known`, `reachable`), `apps/nostr/src/watch.rs` (`Watch`), `crates/licash-api/src/host.rs` (`public_host`, `public_ip`)

### Filters

A client sends each relay a NIP-01 `REQ` with this filter, `ROLE` and `TOPIC` being the values of [Tags](#tags):

```json
{"kinds": [38338], "#d": ["ROLE"], "#t": ["TOPIC"], "limit": 500}
```

A client that knows keys of services of the role (the keys of services it uses already, say) SHOULD also send a second filter, apart from the first, naming them, so that a flood of newer announcements by other keys, filling the first answer, hides none of theirs:

```json
{"kinds": [38338], "#d": ["ROLE"], "#t": ["TOPIC"], "authors": ["KEY1", "KEY2"], "limit": 2}
```

The `authors` are x-only keys in hex, and `limit` is their number. Keys that are not hex keys are left out, and no second filter is sent when none is left. The client collects the stored events each relay returns until the relay signals the end of them, and reads the events of all relays together.

**Reference default:** the first filter asks 500 events from each relay (`MAX_EVENTS`), and the second names at most 500 keys (`MAX_KNOWN`).

### Checks

A client reads an event as an announcement of a role for its network, at the time `now`, by these checks, in this order. An event that fails any is ignored; the others are not affected.

1. The kind is `38338`.
2. The first `d` tag has the value of the role.
3. The event is not expired: it has no `expiration` tag, or the first `expiration` tag's value is not less than `now`. A first `expiration` tag whose value is missing or is not a decimal unsigned integer counts as no tag.
4. `created_at` is at most 900 seconds (15 minutes) after `now`: an event dated further ahead would outlast, and stand in for, the announcements its key makes in time.
5. The content is at most 8192 bytes.
6. The id is the NIP-01 hash of the event's other fields and the signature verifies under the key in `pubkey`.
7. The content is a JSON object of the form of [Content](#content): `urls` is an array of strings, `network` a string, and `name`, if present, a string (`null` reads as absent).
8. `network` equals the client's network.
9. After the URL rules below, at least one URL is left.

Then `name`, if present, has its control characters (Unicode category Cc) and U+061C, U+200E, U+200F, U+202A to U+202E and U+2066 to U+2069 dropped, and is cut to its first 64 characters. The result is a candidate: the key (`pubkey`, as 64 lowercase hex digits), the announcement and `created_at`.

The reader does not require an `expiration` tag (an event without one never expires by check 3) and does not check the `t` tag.

### URLs

The client applies these rules to each URL of `urls`, in order, and keeps the URLs that pass, the first 4 of them at most:

1. It is at most 256 bytes, starts with `https://` or `http://` (lowercase scheme), and contains no Unicode white space character.
2. It parses as a URL (WHATWG URL Standard). Its scheme is `https`, or `http` with an onion host: a host that, with trailing dots removed and lowercased, ends with `.onion`. On `regtest` any scheme that rule 1 admits passes.
3. Its host is public, except on `regtest`.

A host, as the URL parser reports it (a domain in lowercase, an IPv4 address in dotted decimal, an IPv6 address in square brackets), is public unless it is one of. An IPv4 address written another way (`0x7f.1`, say) is already dotted decimal by then, so a reader MUST apply the test to the parsed host, not to the text of the URL:

- A name: with trailing dots removed, it is empty, has no dot, is `localhost`, or ends with `.localhost`, `.local`, `.internal`, `.lan` or `.home.arpa`. A `.onion` name passes.
- An IPv4 address in `0.0.0.0/8`, `10.0.0.0/8`, `100.64.0.0/10`, `127.0.0.0/8`, `169.254.0.0/16`, `172.16.0.0/12`, `192.0.0.0/24`, `192.0.2.0/24`, `192.168.0.0/16`, `198.18.0.0/15`, `198.51.100.0/24`, `203.0.113.0/24`, `224.0.0.0/4` or `240.0.0.0/4` (which includes the broadcast address).
- An IPv6 address that is `::`, `::1`, in `ff00::/8`, `fc00::/7`, `fe80::/10`, `fec0::/10`, `2001:db8::/32` or `64:ff9b:1::/48`; or an IPv4-mapped address (`::ffff:0:0/96`) or one in `64:ff9b::/96`, whose embedded IPv4 address is not public.

The rule exists so that an announcement, which anyone can make, cannot lead a client to its own machine or network. On `regtest` the services run on the machine itself, so hosts are not filtered. The rule on schemes exists because a client sends notes and payments to the URL: in clear, anyone on the way could read them and answer for the service.

A client MAY apply stricter rules and MUST NOT apply looser ones off `regtest`.

### Several events of one key

A client keeps, of the candidates of one key, the one with the greatest `created_at`. Two with the same `created_at` are equal: the client keeps either. A key announces each role in its own event, so the events of one key and role are replacements of each other, and an older one never stands in for a newer. The reference keeps the first it reads of two equal ones, and lists the kept candidates newest first, those of one time by key in ascending order of the hex text.

### Limits

**Reference default:** a client that keeps announcements for a long time keeps at most 2000 keys (4 times the 500 events of one filter), forgetting expired ones first and then the oldest; it keeps each until it expires, 2 hours after its `created_at`. A client that keeps relays connected subscribes to new announcements with the first filter of [Filters](#filters) and `limit` 0, and asks for them all again every 30 minutes, in case it missed a push.

**Reference default:** the reference wallet asks at most 64 announced hubs, 64 bridges and 32 swap providers in one look, picked in an order of its own when more were found. It asks 32 services at once, and 30 seconds is the most it waits on one service for all its URLs together. Once one relay has answered, it waits for the others as long again as the first took, at least 1 and at most 4 seconds, and fails only if no relay answered. It waits 10 seconds for a relay to connect and answer directly, and 60 seconds through a proxy or Tor.

## Binding

**Reference:** `apps/nostr/src/announce.rs` (`Found::named_by`), `apps/nostr/src/wallet.rs` (`answering`, `hubs_found`, `providers_found`, `bridges_found`), `apps/web/core/src/found.rs` (`answering`), `crates/licash-api/src/lib.rs` (`Info::nostr`), `crates/licash-api/src/swaps.rs` and `crates/licash-api/src/bridge.rs` (`Info::nostr`), `crates/licash-wallet/src/swaps.rs` (`swap_quote`, `provider_info`), `crates/licash-swaps/src/chain.rs` (`learn_peers`, `refresh_peers`)

A client MUST NOT send a note, a payment, a signed request or a registration to an announced URL, nor take anything from it other than its info document, until the binding of that URL has succeeded. To bind a URL, the client fetches the service's info document from it by an unauthenticated `GET`, and compares the key the document names to the key that announced the URL. The URL is bound if and only if the document names a key, and the key equals the announcing key when both are read as hex ignoring ASCII case. A service that answers with another key, with none, with a status other than `200`, or with no valid document is not bound at that URL.

| Role | Fetch | Field compared | Notes |
| --- | --- | --- | --- |
| Hub | `GET /v1/info` ([04-hub-api.md](04-hub-api.md)) | `nostr`, an optional hex string | A hub that names no key is never bound. |
| Swap provider | `GET /v1/swaps/info` ([12-swaps.md](12-swaps.md)) | `nostr`, an optional hex string | A provider that names no key is never bound. |
| Bridge | `GET /v1/bridge/info` ([19-bridge.md](19-bridge.md)) | `nostr`, a required hex string | The key is also the one its Nostr Wallet Connect service answers as. |

The paths are relative to the announced URL. The info document of a swap provider is the only thing a wallet takes from an unbound provider URL: the quote or offer a wallet computes of a provider (a swap, a payout, a payment through it, a deposit, a donation address) is made from that document, fetched from the URL by `GET /v1/swaps/info` with no body, and its `nostr` is the field compared. It is not a second way to bind: a client MAY bind a provider with the very document it judges the provider's terms by, so one fetch serves both, but the document must come from the URL being bound, and what the client sends the provider after that is sent only to a bound URL. A swap provider that looks for peers on Nostr binds each announced URL the same way before it pays through the peer. A hub's `nostr` is also part of its identity, which the hub's `proof` signs with its spend key ([04-hub-api.md](04-hub-api.md)), so the key a hub names is covered by that proof.

A service announces up to 4 URLs. A client binds each URL on its own and uses a URL only if it is bound. A client MAY ask the URLs in any order or at once, and MUST use only a URL whose own answer named the key: the answer of one URL says nothing about another. The reference wallet asks the URLs in the order announced, uses the first that is bound, and does not ask the rest; a URL that fails to answer, answers as another key or is unreachable is skipped and the next is tried. Services whose URLs are all skipped are left out. The reference command-line wallet, when it lists services, asks every URL at once and shows each URL that is bound, in the order announced.

**Reference default:** a client without Tor or a proxy does not ask the onion URLs of a service, nor a service whose URLs are all onion services. The reference web wallet asks the clearnet URLs first, unless its page is itself an onion service, and does not ask an onion URL that failed before.

A bound service is then used as its own chapter says: a hub is [04-hub-api.md](04-hub-api.md)'s, a swap provider [12-swaps.md](12-swaps.md)'s, a bridge [19-bridge.md](19-bridge.md)'s. The network in an announcement is a claim of the announcing key and is not proved by the binding: a client checks it against its own (check 8 of [Checks](#checks)) and relies on the service's own documents for the rest.

**Reference default:** for bridges, the reference wallet leaves out announced URLs of `http://` across a network (not an onion service, not this machine), removes trailing slashes, skips a bridge whose key belongs to a bridge it has added, and offers only a bridge whose info says it is open and on the wallet's network. A bridge the wallet adds is kept with its key, and a later answer at its URL under another key is refused ([19-bridge.md](19-bridge.md)). For hubs, a hub that the wallet knows already is not offered again, and one hub announced under two keys is offered once. A bridge announces its public URLs in the form its signed requests are addressed to ([19-bridge.md](19-bridge.md)).

## Keys

**Reference:** `crates/licash-hub/src/lib.rs` (`Hub::open`, `Hub::nostr_secret`, `nostr_key`), `crates/licash-api/src/lib.rs` (`Info::nostr`, `Info::identity`), `crates/licash-swaps/src/lib.rs` (`Provider::nostr_secret`), `apps/bridge/src/lib.rs` (`Bridge::keys`)

The announcing key is any secp256k1 key that the service names in its info document. It is used with BIP340 signatures as Nostr uses them, and named by its x-only public key as 64 hex digits, written in lowercase and compared ignoring case. A client assumes nothing of it beyond the binding of [Binding](#binding).

The announcing key and the `nostr` of the service's info document MUST be the same key.

**Reference default:** the reference hub derives its key from its seed: the secret key is $`\mathrm{TH}(\texttt{"licash-hub/nostr"}, \mathit{seed})`$, with $`\mathit{seed}`$ the hub's 32 bytes, and the key is invalid (and the hub refuses to start) in the negligible case that this value is zero or not below $`n`$. The hub names the x-only public key of that secret in `nostr`. The reference swap provider and bridge use a random 32-byte secret chosen once when they are created; the bridge announces under the key its Nostr Wallet Connect service answers as.

## Relays

**Reference:** `apps/nostr/src/lib.rs` (`DEFAULT_RELAYS`, `default_relays`, `onion`), `apps/nostr/src/relays.rs` (`client`, `reachable`, `Route`), `apps/wallet-cli/src/main.rs` (`discovery_relays`), `crates/licash-api/src/lib.rs` (`Info::mailbox_relays`), `crates/licash-api/src/host.rs` (`remote_relay`)

A service announces on the relays its operator names, and a client reads from the relays it knows. The chosen relays only need to store addressable events of kind `38338` and return them for the filters of [Filters](#filters). A relay MAY drop an event after its `expiration` (NIP-40).

Announcing and reading use no authentication: the client sends no NIP-42 `AUTH` response, so a relay that asks for it before storing or serving these events does not serve them. The mailbox of [15-delivery.md](15-delivery.md) is where NIP-42 is used.

Relay URLs are `wss://` for relays on the Internet and `ws://` for onion relays, which Tor authenticates. A client that has neither Tor nor a SOCKS5 proxy does not connect to onion relays and fails when none other is left; a client behind a proxy reaches onion relays through it.

**Reference default:** the relays a client looks on, in order of preference: those the user names; else those the wallet's hubs name in their info (`relays`, the first 8 of each, each once, in the order of the hubs; on `regtest` all of them, off it only the `wss://` ones of a public host, and the `ws://` or `wss://` ones of an onion service, none with a user name or password in the URL); else these public relays, the last two of which are onion relays used only through Tor or a proxy.

```text
wss://relay.primal.net
wss://relay.snort.social
wss://relay.ditto.pub
wss://nostr.azzamo.net
wss://relay.angor.io
wss://nostr.oxtr.dev
ws://gnostr2jnapk72mnagq3cuykfon73temzp77hcbncn4silgt77boruid.onion
ws://oxtrdevav64z64yb7x6rjg4ntzqjhedm5b5zjqulugknhzr46ny2qbad.onion
```

On `regtest` there are no default relays, because regtest services run on the machine itself: the operator and the client name a relay. The URL rules of [URLs](#urls) let any scheme and any host pass on `regtest`, and a client does not filter hosts there. A service's announcement on `regtest` is subject to the same event and content rules as on any network.
