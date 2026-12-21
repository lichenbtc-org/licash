# Licash protocol specification

This directory specifies the Licash protocol at the level of bytes on the wire and on Bitcoin, so that wallets, hubs, swap providers and other services can be written independently of the code in this repository and still work with it.

It describes the protocol as this repository implements it, protocol version 2 (`PROTOCOL` in `crates/licash-api/src/lib.rs`, see [04-hub-api.md](04-hub-api.md)). Licash is in public beta on test networks and the protocol still changes: each chapter names the versions and features that gate what it describes. Where this specification and the reference implementation differ, the implementation is right and the difference is a bug in this specification: please [open an issue](https://github.com/lichenbtc-org/licash/issues/new/choose).

The arguments for why the protocol is secure and private are in the [paper](../../paper/licash.pdf), not here. [protocol.md](../protocol.md) is a one-page summary of the state machines, and [value-notes.md](../value-notes.md) introduces the note scheme that [02-notes.md](02-notes.md) and [03-note-proofs.md](03-note-proofs.md) specify.

## Parties

| Party | What it does |
| --- | --- |
| Hub | Issues value notes and retires them when they are spent, without learning their amounts. Serves locks on notes. Opens recovery contracts with holders and answers their recoveries on Bitcoin. |
| Wallet | Holds notes at one or more hubs, pays and is paid. A wallet with a recovery contract at a hub is that contract's holder. |
| Swap provider | Moves value between hubs, Lightning and onchain Bitcoin with locks at the hubs, so that no swap can be taken by the party in the middle. |
| Bridge | Holds notes for its accounts (it is custodial) and serves Nostr Wallet Connect, Lightning Addresses and zaps for them. |
| Relay | A Nostr relay: carries the announcements of hubs, providers and bridges, and the mailboxes wallets are paid at. |

## Chapters

| Chapter | Contents |
| --- | --- |
| [01-primitives.md](01-primitives.md) | Notation, the group, hashes, signatures, canonical encodings, amounts, networks. |
| [02-notes.md](02-notes.md) | Keysets, owner keys and addresses, how a note's keys and commitment are derived, the bytes of a note. |
| [03-note-proofs.md](03-note-proofs.md) | The proofs of value notes: issuance, seal, public amount, range, show, balance, and their transcripts. |
| [04-hub-api.md](04-hub-api.md) | The hub's HTTP API: transport, JSON, problems, the info document, versions and features, fees, every route. |
| [05-payments.md](05-payments.md) | A payment: proposal, witness, offer, grant, authorization, release, unlock, and what the payee checks. Inquiries. |
| [06-locks.md](06-locks.md) | Hash, point, signature and transaction locks, signed receipts, escrow, certificates, settlement, refunds, expiry and routes across hubs. |
| [07-contract.md](07-contract.md) | The recovery contract: its terms (the Base), its keys, its transactions on Bitcoin, graph versions. |
| [08-opening.md](08-opening.md) | Opening a contract: the quote, the messages between holder and hub, funding, a setup of the holder's own, and closing it together. |
| [09-claim.md](09-claim.md) | The claim a holder files: items, sources, hold signatures, the claim digest, the bytes published on Bitcoin. |
| [10-recovery.md](10-recovery.md) | A recovery on Bitcoin: request, publication, response, disclosure, evidence, what is owed, contest, deadlines. |
| [11-statement.md](11-statement.md) | The hub's statement: what it proves, its public values, the programs, the header chain and its checkpoint. |
| [12-swaps.md](12-swaps.md) | The swap provider's HTTP API: info, fees, swaps of notes between hubs, Lightning payments and receipts, donations and Lightning Addresses. |
| [13-swaps-onchain.md](13-swaps-onchain.md) | Swaps to and from onchain Bitcoin: the coins' scripts, key-path claims signed together, silent payments. |
| [14-discovery.md](14-discovery.md) | How hubs, providers and bridges announce themselves on Nostr and how a client checks what it finds. |
| [15-delivery.md](15-delivery.md) | How a payment reaches its payee: the hub's inbox, the mailbox on Nostr, payment notes. |
| [16-codes.md](16-codes.md) | Text a wallet reads and prints: the wallet seed and what it derives, payment codes, URIs, bearer notes and drops, QR codes. |
| [17-backups.md](17-backups.md) | Backups a hub keeps for wallets: the API and the sealed objects. |
| [18-chain-data.md](18-chain-data.md) | Reading Bitcoin: the hub's block tweaks for silent payments, block filters and headers, Esplora and Bitcoin Core, what is checked. |
| [19-bridge.md](19-bridge.md) | The bridge: its signed API, Nostr Wallet Connect, Lightning Addresses and zaps. |
| [A-registry.md](A-registry.md) | Every domain tag, magic prefix, Nostr kind, feature name, version and protocol constant in one place, and the outside specifications the chapters cite. |

## What to read

| To build | Read |
| --- | --- |
| A wallet that pays and is paid | 01 to 06, 14 to 17 |
| A wallet that also protects its balance with a contract | The above, 07 to 11 |
| A wallet that reaches Lightning and onchain Bitcoin | The above, 12, 13, 18 |
| A hub without contracts | 01 to 06, 14, 15, 17, 18 |
| A hub with contracts | The above, 07 to 11 |
| A swap provider | 01 to 06, 12 to 14 |
| A bridge | 01 to 06, 12, 14, 19 |

## Test vectors

[vectors/](vectors/README.md) holds test vectors for every chapter from 01 to 19: for fixed inputs, the values the reference implementation computes by a chapter's rules and the inputs it refuses, as one JSON file a chapter, or a few where crates of several workspaces compute its parts. An implementation in another language computes each output from its input and compares. The files are built by the reference's own tests, which fail when a file and the code differ, so a vector that disagrees with a chapter shows an error in the chapter. The format, the commands and the list of files are in that directory's [README](vectors/README.md).

## Conventions

The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are to be read as in [RFC 2119](https://www.rfc-editor.org/rfc/rfc2119) and [RFC 8174](https://www.rfc-editor.org/rfc/rfc8174), when in capitals.

A rule is protocol when another party can observe it or relies on it for its safety. A value the reference implementation chooses for itself, which another implementation may choose differently, is marked **Reference default**.

Each section names the code it describes on a line starting with **Reference:**, as file paths in this repository and the names of the items there.

### Notation

| Notation | Meaning |
| --- | --- |
| $`a \mathbin{\Vert} b`$ | The bytes of $`a`$ followed by the bytes of $`b`$. |
| `u8`, `u16`, `u32`, `u64` | Unsigned integers of that many bits, big-endian wherever they are bytes, unless marked `LE` (little-endian). |
| $`\mathrm{BE32}(x)`$, $`\mathrm{BE64}(x)`$, $`\mathrm{LE32}(x)`$, $`\mathrm{LE64}(x)`$ | The integer $`x`$ as 4 or 8 bytes, big-endian or little-endian. |
| $`\mathrm{SHA256}(m)`$ | SHA-256 of $`m`$, 32 bytes. |
| $`\mathrm{TH}(\mathit{tag}, m_1, \ldots, m_k)`$ | $`\mathrm{SHA256}(\mathit{tag} \mathbin{\Vert} m_1 \mathbin{\Vert} \ldots \mathbin{\Vert} m_k)`$, the tag as its ASCII bytes with no length and no terminator. This is not the tagged hash of BIP340. |
| $`\mathrm{THs}(\mathit{tag}, m_1, \ldots, m_k)`$ | $`\mathrm{TH}(\mathit{tag}, m_1, \ldots, m_k)`$ read as a big-endian integer and reduced modulo $`n`$: a scalar. |
| $`\mathrm{TH340}(\mathit{tag}, m_1, \ldots, m_k)`$ | The tagged hash of BIP340, $`\mathrm{SHA256}(\mathrm{SHA256}(\mathit{tag}) \mathbin{\Vert} \mathrm{SHA256}(\mathit{tag}) \mathbin{\Vert} m_1 \mathbin{\Vert} \ldots \mathbin{\Vert} m_k)`$: used only where a Bitcoin standard or a construction on Bitcoin's own keys calls for it. |
| $`G`$, $`n`$ | The generator of secp256k1 and its order. |
| $`kG`$, $`P + Q`$ | Scalar multiplication and point addition on secp256k1. |
| point | A point as 33 bytes, compressed. |
| scalar | A scalar as 32 bytes, big-endian, below $`n`$. |
| x-only key | The 32-byte x coordinate of a point, as in BIP340. |
| $`a \mathbin{\mathrm{AND}} b`$, $`a \mathbin{\mathrm{OR}} b`$, $`a \mathbin{\mathrm{XOR}} b`$, $`a \gg k`$, $`a \ll k`$ | Bitwise and, or and exclusive or of two unsigned integers, and the shift of $`a`$ right or left by $`k`$ bits. |
| $`\mathrm{blob}(b)`$ | $`\mathrm{BE32}(\mathrm{len}(b)) \mathbin{\Vert} b`$. |
| `hex(N)` | In JSON: a string of $`2N`$ hexadecimal digits, the bytes in order. Written in lowercase, read in either case. `hex` alone is of any length. |
| msat | An amount in thousandths of a satoshi, a `u64`. |

[01-primitives.md](01-primitives.md) defines these exactly, with their edge cases.

### Layouts

Bytes are given as tables, fields in the order they are written:

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 10 | An example: a fixed prefix. |
| `count` | 4 | `u32`, the number of entries that follow. |
| `entries` | 32 each | An example: `count` digests. |

Unless a chapter says otherwise, a reader MUST refuse bytes that are truncated, that continue past their last field, or whose prefix is not the one expected.

JSON bodies are given as tables of their fields:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `example` | `hex(32)` | yes | An example field. |

A field marked optional is left out when it has no value, not written as `null`, unless a chapter says otherwise ([04-hub-api.md](04-hub-api.md#bytes-and-numbers-in-json) lists the exceptions). A reader MUST ignore fields it does not know, unless a chapter says otherwise.

## Outside this specification

- The construction of the contract's transactions below Licash's own (tapscripts, one-time signatures, the garbled circuits and their cut-and-choose) is [Lichen](https://github.com/lichenbtc-org/lichen)'s, at the revision `crates/licash-contract/Cargo.toml` pins. [07-contract.md](07-contract.md) says what Licash fixes on top of it.
- The proof system of the hub's statement is SP1's. [11-statement.md](11-statement.md) names the programs and what they read and commit.
- How an implementation stores its state, prices its services, schedules its work or shows it to its user. The operator's references ([hub.md](../hub.md), [swaps.md](../swaps.md), [bridge.md](../bridge.md)) describe this implementation's.
- The observatory, the hub's witness, and the notification and renting helpers under `apps/`: nothing else needs to speak to them.
