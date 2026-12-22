# Codes and text forms

This chapter specifies every text a wallet shows, scans or pastes: the payment code and its `licash:` URI, codes to pay on Bitcoin, donation codes with their LNURL and Lightning Address, bearer notes, bearer drops, signed receipt offers and proofs, references and memos, and the wallet seed with the derivations these codes rest on. Read [01-primitives.md](01-primitives.md) for the notation, amounts in text and the networks, and [02-notes.md](02-notes.md) for the address and owner keys. Test vectors for this chapter are in [vectors/16-codes.json](vectors/16-codes.json) and [vectors/16-codes-words.json](vectors/16-codes-words.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash-wallet/src/code.rs` (`PaymentCode`, `LicashCode`), `crates/licash-wallet/src/bearer.rs` (`BearerNote`), `crates/licash-wallet/src/bearer_drop.rs` (`BearerDrop`), `crates/licash-wallet/src/lnurl.rs` (`pay_target`)

| Form | Starts with | Carries | Made by | Read by |
| --- | --- | --- | --- | --- |
| Payment code | `licash1q` (mainnet), `tlicash1q` (other networks) | An address, the hubs it is paid at, where to reach them, a mailbox key | The payee's wallet | A payer's wallet |
| Payment URI | `licash:` then a payment code | A payment code, an amount, a reference, a memo | The payee's wallet | A payer's wallet |
| Bitcoin payment URI | `bitcoin:` | A Bitcoin address, a silent payment address, an amount | The payee's wallet | Any Bitcoin wallet |
| Donation LNURL | `LNURL1` | The URL where a swap provider serves donations to a payment code | The payee's wallet | Any Lightning wallet |
| Lightning Address | `name@domain` | A name derived from a payment code, at a swap provider's domain | The payee's wallet, the provider | Any Lightning wallet |
| Bearer note | `licash:licashbearer1`, `licash:tlicashbearer1` | A seed and the notes paid to it: money | The sender's wallet | The taker's wallet |
| Bearer note frames | `ur:licash-bearer/` | The bytes of a bearer note, as an animated QR code | The sender's wallet | The taker's wallet |
| Bearer drop | `licash:licashdrop1`, `licash:tlicashdrop1` | The key to a bearer note left on Nostr relays, and the relays | The sender's wallet | The taker's wallet |
| Receipt offer | `licash:licashreceipt1`, `licash:tlicashreceipt1`; legacy `licash-receipt:` | An invoice, or an order and the lock paying it | The payee's wallet (an invoice), the payer's wallet (an order) | The other party's wallet |
| Receipt proof | `licash:licashproof1`, `licash:tlicashproof1`; legacy `licash-proof:` | A signature and the offer it signs | The payer's wallet | Anyone |
| Recovery words | 24 words | The wallet seed | The wallet | The wallet, to restore |

After the scheme `licash:` the text is a payment code, a bearer note, a bearer drop, a receipt offer or a receipt proof, told apart by the prefix of the bech32 text that follows (`licash1`, `licashbearer1`, `licashdrop1`, `licashreceipt1`, `licashproof1`, each with a `t` in front on test networks). A reader of one form refuses the others by that prefix. A bech32 text is read in all lowercase or all uppercase, and one with both cases is refused: the bech32 library the reference uses checks the case of the whole text, its prefix included, for payment codes, silent payment addresses, LNURLs, bearer notes and bearer drops alike. The case of the scheme `licash:` and of a URI's parameters is independent of the case of the bech32 text. A writer writes lowercase except for a QR code ([The QR form of a URI](#the-qr-form-of-a-uri)). The limits on the length of a bech32 text (1,023 characters for a payment code or a drop, 8,192 for a bearer note, 1,805 for a receipt offer or proof) count the whole text: prefix, separator `1`, data and checksum.

A reader MUST refuse a code of another network than its own: a payment made on another chain is lost to its payee. The networks are those of [01-primitives.md](01-primitives.md#networks). Mutinynet and the default signet share the prefix `tlicash`, and only the network byte inside the code tells them apart.

## The wallet seed

**Reference:** `apps/wallet-cli/src/restore.rs` (`words_of`, `seed_of`), `apps/mobile/core/src/wallet/backup.rs` (`seed_of`, `backup_phrase`), `apps/web/core/src/metadata.rs` (`words`, `seed_of`), `crates/licash-wallet/src/code.rs` (`CodeKeys::from_seed`), `crates/licash/src/address.rs` (`OwnerKeys::from_seed`), `crates/licash/src/note.rs` (`HoldRoot::from_seed`), `crates/licash-onchain/src/silent.rs` (`Keys::from_seed`, `Scanner::fallback`), `crates/licash-wallet/src/codes.rs` (`code_seed`), `crates/licash-wallet/src/receive_owners.rs` (`owner_keys`), `crates/licash-wallet/src/bridges.rs` (`bridge_secret`), `crates/licash-wallet/src/checkpoint.rs` (`Keys::new`)

A wallet has a seed of 32 bytes. Every key of the wallet that must come back after a restore is derived from it, so that the same words restore the same wallet in another implementation.

### The words

The seed is the entropy of a BIP39 mnemonic of 24 English words ([BIP39](https://github.com/bitcoin/bips/blob/master/bip-0039.mediawiki)): 256 bits of entropy and the 8 checksum bits BIP39 appends. It is not the 64-byte seed BIP39 derives with PBKDF2, and there is no passphrase. The command line, the mobile app and the browser app all write and read the words this way.

- A writer writes the 24 words of the 32 seed bytes in lowercase, as the BIP39 list has them, separated by single spaces.
- A reader splits the text on whitespace, joins the words with single spaces, parses them as a BIP39 English mnemonic (every word in the list, the checksum right) and takes the entropy as the seed. It MUST refuse a mnemonic whose entropy is not 32 bytes, that is, of any length but 24 words. The reference readers do not fold case: a word with a capital letter is not in the list, and is refused.
- The words restore keys only. Notes, hubs and contracts come back from the backups of [17-backups.md](17-backups.md) and from contract files, which the words cannot rebuild.

### What the seed derives

**Reference default:** the derivations below are the reference wallet's. A wallet may draw its keys any way it likes, but another implementation restores the same wallet from the same words only if it derives the same values, and the codes, the mailbox and the one-time owners below then match. Each $`\mathrm{TH}`$ and $`\mathrm{THs}`$ is as in [01-primitives.md](01-primitives.md#hashes), $`\mathit{seed}`$ is the 32 bytes, and $`\mathrm{BE32}(n)`$ is a number of 4 bytes.

| Name | Formula | Used in |
| --- | --- | --- |
| Spend root $`b_s`$ | $`\mathrm{THs}(\texttt{"licash/root/spend/v2"}, \mathit{seed})`$ | [02-notes.md](02-notes.md#owner-keys-and-the-address) |
| Scan key $`b_v`$ | $`\mathrm{THs}(\texttt{"licash/root/scan/v2"}, \mathit{seed})`$ | [02-notes.md](02-notes.md#owner-keys-and-the-address) |
| Hold root $`b_h`$ | $`\mathrm{THs}(\texttt{"licash/root/hold/v2"}, \mathit{seed})`$ | [02-notes.md](02-notes.md#owner-keys-and-the-address) |
| Mailbox secret | $`\mathrm{TH}(\texttt{"licash/mailbox"}, \mathit{seed})`$, a Nostr secret key: it MUST be nonzero and below $`n`$, else the reference refuses the seed (negligible probability) | [15-delivery.md](15-delivery.md), [Receiving on a code](#receiving-on-a-code) |
| Silent payment keys | The 32 bytes of $`\mathit{seed}`$ are the BIP32 seed ([BIP32](https://github.com/bitcoin/bips/blob/master/bip-0032.mediawiki): the master key is $`\text{HMAC-SHA512}(\texttt{"Bitcoin seed"}, \mathit{seed})`$), and the BIP352 keys are its hardened and then normal children: the scan secret $`b_{\mathrm{scan}}`$ at `m/352'/c'/0'/1'/0`, the spend secret $`b_{\mathrm{spend}}`$ at `m/352'/c'/0'/0'/0`, with $`c`$ 0 on mainnet and 1 on regtest, the default signet and Mutinynet. The reference refuses a seed for which this derivation fails (negligible probability) | [13-swaps-onchain.md](13-swaps-onchain.md), [Codes to pay on Bitcoin](#codes-to-pay-on-bitcoin) |
| Fallback output $`i`$ of the silent payment keys | $`B_{\mathrm{spend}} + f_i \cdot G`$ with $`f_i`$ the BIP340 tagged hash of `licash/silent/fallback` over $`b_{\mathrm{scan}} \mathbin{\Vert} \mathrm{BE32}(i)`$, as [18-chain-data.md](18-chain-data.md#fallback-outputs) specifies | [Codes to pay on Bitcoin](#codes-to-pay-on-bitcoin) |
| Contract seed | $`\mathrm{TH}(\texttt{"licash/contract/seed"}, \mathit{seed})`$ | [07-contract.md](07-contract.md) |
| Extra codes root | $`\mathrm{TH}(\texttt{"licash/codes/seed"}, \mathit{seed})`$ | [Receiving on a code](#receiving-on-a-code) |
| Seed of extra code $`n`$ | $`\mathrm{TH}(\texttt{"licash/code/seed"}, \text{extra codes root}, \mathrm{BE32}(n))`$, whose owner keys are those of [02-notes.md](02-notes.md#owner-keys-and-the-address) | [Receiving on a code](#receiving-on-a-code) |
| One-time owners root | $`\mathrm{TH}(\texttt{"licash/receive/seed"}, \mathit{seed})`$ | [Receiving on a code](#receiving-on-a-code) |
| Seed of one-time owner $`n`$ | $`\mathrm{TH}(\texttt{"licash/receive/owner"}, \text{one-time owners root}, \mathrm{BE32}(n))`$, whose owner keys are those of [02-notes.md](02-notes.md#owner-keys-and-the-address) | [Receiving on a code](#receiving-on-a-code) |
| Bridges root | $`\mathrm{TH}(\texttt{"licash/bridges/seed"}, \mathit{seed})`$ | [19-bridge.md](19-bridge.md) |
| Secret at the bridge answering as the Nostr key $`k`$ | $`\mathrm{TH}(\texttt{"licash/bridge/account"}, \text{bridges root}, k)`$, with $`k`$ as 32 bytes, read as a scalar: it MUST be nonzero and below $`n`$, else there is no key at that bridge (negligible probability) | [19-bridge.md](19-bridge.md) |
| Backup seal key and id key | $`\mathrm{TH}(\texttt{"licash/checkpoint/key"}, \mathit{seed}, \mathit{network})`$ and $`\mathrm{TH}(\texttt{"licash/checkpoint/id"}, \mathit{seed}, \mathit{network})`$, with $`\mathit{network}`$ the network's name as ASCII text (`bitcoin`, `regtest`, `signet` or `mutinynet`, [01-primitives.md](01-primitives.md#networks)), and the object ids derived from the id key | [17-backups.md](17-backups.md) |

The reference refuses a seed whose spend root or hold root is zero (the reduction of a hash gives zero with negligible probability). The seed of a bearer note is not derived from the wallet seed: the sender draws it at random ([Bearer notes](#bearer-notes)). A hub keeps its own secrets, which are not a wallet's seed ([02-notes.md](02-notes.md#how-a-hub-derives-its-secrets)).

## The payment code

**Reference:** `crates/licash-wallet/src/code.rs` (`LicashCode`, `HubId`, `location`, `fes_to_bytes`, `MAX_HUBS`, `CODE_HUBS`), `crates/licash-api/src/host.rs` (`public_host`)

A payment code is one text a payer scans to pay a wallet in notes. It names the wallet's address, the hubs the wallet is paid at in order of preference, where to reach them and, if the wallet has one, the Nostr key where payments are mailed ([15-delivery.md](15-delivery.md)).

### The payload

The payload is a network byte, an address and a sequence of records:

| Field | Size | Value |
| --- | --- | --- |
| `network` | 1 | The network's tag byte ([01-primitives.md](01-primitives.md#networks)). |
| `address` | 99 | The wallet's address ([02-notes.md](02-notes.md#owner-keys-and-the-address)). |
| `records` | any | Zero or more records, as below. |

A record is a `kind` byte, a `len` byte (a `u8`, the length of the value) and `len` bytes of value.

| Kind | Value | Count | Meaning |
| --- | --- | --- | --- |
| 1 | 32 bytes | at most 1 | The mailbox: the x-only Nostr key payments are mailed to. |
| 2 | 16 bytes | at most 8 (`MAX_HUBS`) | A hub the wallet is paid at: its hub id ([The hub id](#the-hub-id)). The first is the most preferred, and a hub's position is its place among the kind 2 records, counted from 0. |
| 3 | `index` (1 byte), `scheme` (1 byte), `rest` ($`\mathit{len} - 2`$ bytes) | at most 1 for each hub | Where to reach the hub at that position ([Hub locations](#hub-locations)). |

The records are written in non-decreasing order of kind: all of kind 1, then kind 2, then kind 3. A payload has the size of 100 bytes and its records: 34 for a mailbox, 18 for each hub, and $`4 + \mathrm{len}(\mathit{rest})`$ for each location. A reader does not check that the mailbox is a valid key.

A writer writes the records in that order, at most 8 hubs, and writes a location only while the whole payload, with that location, stays within 260 bytes. The bound of 260 applies to locations only: a mailbox and 8 hubs are written whatever the size, 278 bytes, and then no location fits. **Reference default:** the reference wallet names at most 3 hubs (`CODE_HUBS`) in its codes, the first 3 hubs it is given, each once, which keeps codes short and says little of where else it holds notes. It writes the mailbox only when a hub of the code names Nostr relays it reaches ([04-hub-api.md](04-hub-api.md)).

### The text of a code

The text is the payload in bech32m ([BIP350](https://github.com/bitcoin/bips/blob/master/bip-0350.mediawiki)), as the data of a segwit address would be:

- The prefix (human-readable part) is `licash` on mainnet and `tlicash` on regtest, the default signet and Mutinynet.
- The first data character is the version, `q` (the value 0), then the payload as 5-bit groups, the last group padded on the right with zero bits. The checksum covers the version character.
- The text has at most 1023 characters, the limit of bech32m checksums.

A text always starts with `licash1q` or `tlicash1q`, `1` being the separator.

### What a reader MUST check

A reader makes these checks, in this order, and refuses the code at the first that fails:

1. The text is bech32m with a valid checksum, in one case, and within 1023 characters.
2. The prefix is `licash` or `tlicash`, in either case.
3. The first data character is `q`. A reader MUST refuse any other character, which names a later version.
4. The payload bytes are what the 5-bit groups give: the padding is fewer than 5 bits and all zero.
5. The `network` byte is a network of [01-primitives.md](01-primitives.md#networks), and at least 99 bytes follow it.
6. The `address` is valid ([02-notes.md](02-notes.md#owner-keys-and-the-address)).
7. Each record is complete (two bytes of header, then `len` bytes), and its kind is not below the kind of the record before it. This holds for records of kinds this chapter does not define too. A single byte after the last record is a record cut short.
8. A kind 1 record is the first of its kind and has `len` 32. A kind 2 record has `len` 16, and is not a ninth.
9. The prefix agrees with the network: `licash` for mainnet and `tlicash` for any other network.

A reader skips a record of a kind it does not know, and a kind 3 record it does not understand ([Hub locations](#hub-locations)), and reads the rest. It does not refuse trailing records for being unknown. The same hub id may appear twice in a code.

### The hub id

A hub id is 16 bytes: the first 16 bytes of $`\mathrm{TH}(\texttt{"licash/code/hub"}, \mathit{address})`$, where $`\mathit{address}`$ is the 99 bytes of the address in the hub's info document ([04-hub-api.md](04-hub-api.md), [02-notes.md](02-notes.md)). It names the hub and not a URL: a hub's URLs may change and differ between wallets, its address does not. [17-backups.md](17-backups.md) uses the same id.

### Hub locations

A location tells a payer a URL where the hub at position `index` may be reached. The URL is `https://` (scheme byte 0) or `http://` (scheme byte 1) followed by `rest`.

A writer writes at most one location for each position, none for a position whose hub id appeared at an earlier position, and only a URL that follows all of these rules. A reader applies the rules of the table (not the one about an earlier hub id, which it does not check) and skips a location that breaks any, without refusing the code.

| Rule | Meaning |
| --- | --- |
| Scheme | The URL starts with `https://` or `http://`. The scheme byte is any other value: skipped. |
| Rest | `rest` is 1 to 64 bytes, each a printable ASCII byte from `0x21` to `0x7e`, none of `?`, `#`, `@` and `\`: a host and a path, no credentials, query or fragment. |
| Host | The URL parses and has a host. |
| Reach | Off regtest, either the scheme is `https://` or the host is an onion service (its name ends in `.onion`, a trailing `.` ignored), and the host is public. On regtest, any host and any scheme. |
| Index | `index` is below the number of kind 2 records (which come first, so their count is known), and no valid location for that position was read before (the first valid one wins). |

A host is public when it is not a name or an address of the machine or of a network a server should not lead a wallet to: it is not `localhost` or a name under `.localhost`, `.local`, `.internal`, `.lan` or `.home.arpa`, it is not a single label, and it is not an IP address that is unspecified, loopback, private, link-local, multicast, documentation, in "this network" (`0.0.0.0/8`), shared (`100.64.0.0/10`), reserved (`240.0.0.0/4`, `198.18.0.0/15`, `192.0.0.0/24`) or the broadcast address, nor in the IPv6 ranges of the unique local (`fc00::/7`), link-local (`fe80::/10`), site-local (`fec0::/10`) and documentation (`2001:db8::/32`) addresses, nor an IPv4 address mapped or translated by NAT64 (`64:ff9b::/96`) into one of those, nor in the local-use NAT64 prefix `64:ff9b:1::/48`. The point is that a payee cannot lead its payers to their own machine or network.

### Using a code

A hub named in a code is no reason to trust it. A payer MUST pay only at a hub it already trusts, found by the hub id of its info, or at a hub reached at a location of the code whose info proves its identity ([04-hub-api.md](04-hub-api.md)), whose address gives the hub id the code names, and whose info says it takes locks ([04-hub-api.md](04-hub-api.md), [06-locks.md](06-locks.md)): the reference refuses a hub that proves no identity, that is another hub than the code names, or that takes no locks, since no swap brings notes there.

**Reference default:** a payer pays at the first hub of the code, in the code's order, that it trusts and holds enough at for the amount and the hub's fee, and passes over a hub where it holds too little. A payer that finds none may bring notes to a hub of the code with a swap ([12-swaps.md](12-swaps.md)).

## The licash: URI

**Reference:** `crates/licash-wallet/src/code.rs` (`PaymentCode`, its `Display`, `FromStr`, `qr`, `check`, `satoshis`, `bitcoins`)

A payment URI wraps a payment code with the parameters of one payment:

```text
payment-uri = "licash:" code [ "?" param *( "&" param ) ]
param       = key "=" value
```

The reader trims whitespace around the text. The scheme is read in either case. The code is the text up to the first `?`, or all of it. The query is read as `application/x-www-form-urlencoded`: pairs split at `&`, key and value split at the first `=`, `+` read as a space, `%XX` read as a byte, and a sequence that is not UTF-8 read with U+FFFD in its place. A pair with no `=` has an empty value, and an empty pair is skipped. Keys are read in either case.

| Parameter | Value | Limits |
| --- | --- | --- |
| `amount` | An amount in satoshis, as the text of [01-primitives.md](01-primitives.md#text), up to three decimals, with no unit | At most once. The satoshis, rounded up, are at most 2,100,000,000,000,000 (21 million bitcoin): `2100000000000000` is read and `2100000000000001` is refused, and so is any whole part of more digits than that. |
| `ref` | A reference ([References and memos](#references-and-memos)) | At most once. |
| `memo` | A memo ([References and memos](#references-and-memos)) | At most once. |

A reader refuses a URI in which `amount`, `ref` or `memo` appears twice, in any case, and refuses one with a parameter whose key starts with `req-`, which asks for something the reader does not know. It ignores every other parameter, such as `label`, and an unknown parameter does not break the ones it knows. A zero amount is read, not refused.

A writer writes the parameters it has in the order `amount`, `ref`, `memo`, with `?` before the first and `&` before each next one. It writes the amount as the canonical text of [01-primitives.md](01-primitives.md#text) without the unit (`1.5` for 1,500 msat), the reference as it is (its characters need no escape), and the memo percent-encoded as the WHATWG `application/x-www-form-urlencoded` serializer does: ASCII letters, digits and `*-._` as they are, a space as `+`, every other byte as `%` and two uppercase hexadecimal digits.

### The QR form of a URI

A QR code holds uppercase text in fewer modules, so the QR form of a URI is written in uppercase: the scheme, the code, the keys and the amount (`LICASH:LICASH1Q...?AMOUNT=500&REF=ORDER-8F3A`). A reader reads it as any URI, since the scheme, the keys and the bech32 text are read in either case, and a reference is read as lowercase.

A memo keeps its case, since its text carries meaning: the QR form writes the rest of the URI in uppercase and then the memo last, as `MEMO=` and the percent-encoded memo, after `&`, or after `?` when it is the only parameter.

## Codes to pay on Bitcoin

**Reference:** `crates/licash-wallet/src/code.rs` (`PaymentCode`, `Wallet::onchain_code`, `check`), `crates/licash-onchain/src/silent.rs` (`SpAddress`, `Scanner::fallback`), `crates/licash-wallet/src/silent.rs` (`Wallet::fallback_address`)

A code to pay on Bitcoin is a [BIP321](https://github.com/bitcoin/bips/blob/master/bip-0321.mediawiki) URI that any Bitcoin wallet can pay, with no Licash parameter:

```text
bitcoin:[address][?amount=<bitcoin>][&sp=<silent payment address>]
```

- `address` is an address on the network. The reference writes the wallet's fallback address, a taproot address it watches, for payers that do not pay silent payments: output $`i`$ of [the fallback derivation](18-chain-data.md#fallback-outputs) (tag `licash/silent/fallback`, from the silent payment keys of [the seed](#what-the-seed-derives)), the taproot output `OP_1 <x-only key>` with the key as it is and no taproot tweak. The chapter just linked says which index a wallet hands out and watches.
- `amount` is in bitcoin, in whole satoshis: a writer rounds an amount in msat up to whole satoshis, and writes it as a decimal with trailing zeros removed (`0.000005` for 500 sat, `1` for 100,000,000 sat).
- `sp` is the wallet's silent payment address ([BIP352](https://github.com/bitcoin/bips/blob/master/bip-0352.mediawiki), whose keys come from [the seed](#what-the-seed-derives)), under `sp` on mainnet and `tsp` on test networks: bech32m, version `q` (0), data the 33-byte compressed scan key $`B_{\mathrm{scan}}`$ then the 33-byte compressed spend key $`B_{\mathrm{spend}}`$. A reader also accepts a later version, the characters `p` to `7` (1 to 30), with at least 66 bytes of data, of which it reads the first 66, and refuses the character `l` (31), a version 0 with other than 66 bytes and a later version with fewer than 66. A payer that pays silent payments pays it and not the address.

A reader reads the scheme in either case, an address after it if there is one, and the query as pairs split at `&` and at the first `=`, with keys in either case and values as they are (it does not percent-decode them). It reads `amount` as an amount in bitcoin (digits with at most one `.` and at most 8 decimals, no sign), at most once, of at most 21,000,000 bitcoin (`amount=21000001` is refused), and `sp` as a silent payment address, at most once. It refuses a code with a `req-` key, and a code with neither an address nor `sp`. It ignores every other parameter. In particular `ref`, `memo` and `licash` have no meaning on a Bitcoin URI: they are ignored, never read as a Licash code and never written.

A reader also takes these bare forms: a silent payment address (text starting with `sp1` or `tsp1`, in either case), a payment code (`licash1` or `tlicash1`) and an address. A payer MUST refuse a code in which the address or the silent payment address is of another network than its own.

The QR form of a Bitcoin URI is its text in uppercase, unless its address is not bech32 (not starting with `bc1`, `tb1` or `bcrt1`): then it is the text as it is, since the uppercase of a base58 address is another address.

## References and memos

**Reference:** `crates/licash-wallet/src/code.rs` (`payment_reference`, `payment_memo`, `PaymentCode::note`, `MAX_REFERENCE`), `crates/licash-api/src/lib.rs` (`memo`, `MAX_MEMO`), `crates/licash-wallet/src/payment_note.rs` (`note_text`, `reorders`), `crates/licash-api/src/text.rs` (`terminal`, `remote`)

A payment URI may carry two texts, each refused when it does not fit and never cut.

| | Reference | Memo |
| --- | --- | --- |
| What it is | What the payee matches the payment by: an order number, say | What the payment is for, as the payee says it |
| Length | 1 to 64 bytes (`MAX_REFERENCE`) | 1 to 100 characters (`MAX_MEMO`), counted as Unicode scalar values |
| Characters | `a` to `z`, `0` to `9`, `-`, `.` and `_` | Any, but no control character and none of U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069 (they reorder text) |
| Case | Read as lowercase: uppercase letters are accepted and lowercased | Kept |
| Spaces | Refused (also as `%20` or `+`) | Runs of whitespace become one space, and the ends are trimmed |
| Where it travels | In the payment's note, as its text | Nowhere: it is shown to the payer and never sent |
| Who sees it | The payee, and the payer who sent it. The note is sealed under the receipt secret, so the hub that keeps the payment and a relay that mails it read nothing of it ([15-delivery.md](15-delivery.md)). | The payer's wallet |

A payer that pays a code with a reference MUST send the reference as the note's text: the text typed by the payer is empty or the same, else the payer refuses ("this payment code sets the note to its reference"), and the payer's own code in the note is kept. The memo is never in the note. A Bitcoin URI carries neither, and a note's own text is of at most 200 bytes, with the memo's rules about control and reordering characters ([15-delivery.md](15-delivery.md)).

A wallet shows text a peer supplied (a memo, a note, a hub's message) so that it cannot run terminal control sequences, reorder what it shows or hide it. **Reference default:** the reference shows control characters other than newline and tab, and the invisible or reordering characters U+061C, U+200B to U+200F, U+202A to U+202E, U+2060 to U+2064, U+2066 to U+2069 and U+FEFF, as escapes; and keeps a message of a hub with each control character and each of those characters replaced by U+FFFD, within 512 characters, the last an ellipsis when it was cut.

## Receiving on a code

**Reference:** `crates/licash-wallet/src/codes.rs` (`Wallet::add_code`, `code_seed`, `receive_at_code`), `crates/licash-wallet/src/receive_owners.rs` (`owner_keys`, `address_for_request`), `crates/licash-wallet/src/code.rs` (`Wallet::payment_code`, `code_of`, `hub_to_pay`)

A payment to a code is a payment to the address inside it ([05-payments.md](05-payments.md)). The code adds no protocol: the payee finds the payment as [02-notes.md](02-notes.md#receiving) says, with the scan key of the address. These are the addresses a wallet has.

| Address | Owner keys | Code |
| --- | --- | --- |
| The main address | The keys of the wallet seed | The main code: its hubs, and the mailbox if any hub names relays |
| Extra code $`n`$, from 1 | The keys of the seed of extra code $`n`$ ([the table](#what-the-seed-derives)) | A code with the same rules and no mailbox: it is paid at the inboxes of its hubs only |
| One-time owner $`n`$, from 0 | The keys of the seed of one-time owner $`n`$ | None: a wallet gives one to a swap provider and never shows it |

**Numbering.** A wallet numbers its extra codes `1`, `2`, `3` and so on, each the next after the greatest, so that a restore derives the same codes again, and its one-time owners from `0` the same way. A one-time owner is taken for each request the wallet makes to a provider (an invoice, a swap, a deposit), recorded with the request before the provider is asked, so that a retry sends the same address and no two requests share an owner. A payment that opens under none of the wallet's addresses is not the wallet's. **Reference default:** the reference tries the extra codes in the order of their numbers until the payment opens as one of them.

**Reference default:** each extra code is kept by a wallet of its own with the seed of that code, which takes what is paid to it and pays it on to the main address after a delay of its own between 60 seconds and 30 minutes (`SWEEP_AFTER`; none on regtest), less the hub's fee, so that the hub cannot link the payment taken and the payment made by when they came. Another implementation may keep the notes of an extra code under its keys directly.

**Choosing a hub.** The payer picks a hub as [Using a code](#using-a-code) says. The payee matches the payment to a code by the address it was made to, and to an order by its reference ([References and memos](#references-and-memos)).

## Donation codes

**Reference:** `crates/licash-wallet/src/code.rs` (`Wallet::donation_code`, `LicashCode::lnurl`, `donation_name`), `crates/licash-api/src/swaps.rs` (`donation_url`, `DONATE`, `NAMES`), `crates/licash-wallet/src/lnurl.rs` (`pay_target`, `Wallet::lnurl_pay_request`, `Wallet::lnurl_invoice`)

A donation code is a payment code with no amount, reference or memo, shown as its bare text (`licash1q...`, with no `licash:`). A swap provider that takes donations ([12-swaps.md](12-swaps.md)) serves an LNURL and a Lightning Address for it: any Lightning wallet pays them, again and again, and the provider pays the amount, less its fee, to the code's address in notes at one of the code's hubs, while the payee is offline.

**Reference default:** a wallet gives out the same donation code as long as it still pays the wallet (its network and address are the wallet's, its mailbox is absent or the wallet's, and every hub it names is one the wallet trusts), since the LNURL and the name below change with the text. It makes the code as it makes the main code ([Using a code](#using-a-code)).

### The LNURL

The LNURL is the bech32 ([BIP173](https://github.com/bitcoin/bips/blob/master/bip-0173.mediawiki), not bech32m) of a URL, with the prefix `lnurl` and the bytes of the URL as data, written in uppercase for QR codes, in at most 1,023 characters (a URL too long for that cannot be written). The URL is the provider's public URL for donations (`donations.url` of its info, [12-swaps.md](12-swaps.md)) with any trailing `/` removed, then `/v1/lnurlp/` and the text of the code, in the lowercase the code is written in. The provider serves the LNURL-pay request there ([LUD-06](https://github.com/lnurl/luds/blob/luds/06.md)): [12-swaps.md](12-swaps.md) specifies its answers.

### The Lightning Address

The Lightning Address of a donation code is `name@domain`:

- `name` is 16 lowercase hexadecimal digits: the first 8 bytes of $`\mathrm{SHA256}(\texttt{"licash donation name"} \mathbin{\Vert} \texttt{0x00} \mathbin{\Vert} \mathit{code})`$, with $`\mathit{code}`$ the bare text of the code (lowercase, with no `licash:`) as a reader that parses the code and writes it again gives it. It is the same hash as $`\mathrm{TH}(\texttt{"licash donation name}\backslash\texttt{x00"}, \mathit{code})`$. A record the reader skips is not in that text.
- `domain` is the provider's `donations.names` (a host or `host:port`), in lowercase.

The wallet registers the name with the provider ([12-swaps.md](12-swaps.md), `NAMES`), which answers a name. The wallet MUST refuse an answer that is not the name it computes, so the name names that code only. The provider makes the same name from the code it is given.

### Reading an LNURL or a Lightning Address

A payer's wallet reads, after trimming and an optional `lightning:` (in either case):

| Text | Request URL |
| --- | --- |
| `lnurl1...` (bech32 or bech32m, with the prefix `lnurl`, in either case, of at most 1,023 characters) | The URL it holds, as text |
| `lnurlp://host/path` ([LUD-17](https://github.com/lnurl/luds/blob/luds/17.md)) | `https://host/path`, or `http://` for an onion service or on regtest |
| `name@domain` ([LUD-16](https://github.com/lnurl/luds/blob/luds/16.md)) | `https://domain/.well-known/lnurlp/name`, or `http://` for an onion service or on regtest |

**Reference default:** the reference names the payee to the payer as the host the request goes to, in lower case: without its port for an `lnurl1...`, with it for `lnurlp://`, and as `name@domain` for a Lightning Address. It refuses an `lnurl1...` or `lnurlp://` URL with no host, an empty authority, or credentials.

In a Lightning Address the name is not empty and has ASCII letters, digits and `-_.+` (it is lowercased), and the domain has ASCII letters, digits and `-.:`, a host with a `.` (any host on regtest), and no leading or trailing `.`. A payer MUST ask only over HTTPS (or HTTP to an onion service, or on regtest), with no credentials in the URL, and off regtest not at an IP address that is not public. It MUST refuse an answer whose `tag` is not `payRequest`, whose callback is not at the host asked or at a public host, or whose range of amounts is empty or has a maximum below 1,000 msat. It asks the callback with `amount` in msat within the range and MUST check the invoice it gets: of its network, unexpired, asking exactly that amount, and with a description hash equal to the SHA-256 of the `metadata` the service showed, so that the service cannot swap what is paid for.

## Bearer notes

**Reference:** `crates/licash-wallet/src/bearer.rs` (`BearerNote`, `BearerGroup`, `BearerEntry`, `Long`, `MAX_BYTES`, `MAX_CHARS`, `STATIC_QR_MAX`, `UR_TYPE`), `crates/licash-wallet/src/bearers.rs` (`make_bearer`, `take_bearer`), `crates/licash-wallet/src/frames.rs` (`encode`, `FrameReader`)

A bearer note is money as text, for a payee with no wallet at the hub or none online. The sender pays notes to a throwaway address, whose owner keys are those of a 32-byte seed $`S`$ it draws at random, and writes $`S`$ and the opened notes as the note. Whoever holds the text can derive the keys of the address, spend its notes to a wallet of their own, and so take the money.

**Whoever reads a bearer note can spend it.** There is no expiry and no limit on the amount, and nothing in it names a holder. Until someone takes it, the sender holds the same seed and may take it back. The first spend at the hub wins: a second taker finds the notes spent. A reader MUST treat the text as money: not log it, not show it more than the user asks, not send it to a service. A damaged text pays nothing, since a wrong seed derives other keys, and each note is verified when it is taken.

**Making.** The sender draws $`S`$ from a secure random source, pays the amount to the address of the owner keys of $`S`$ as an ordinary payment ([05-payments.md](05-payments.md)), recorded before it pays, and writes the notes of that address that are unspent. The sender pays the hub's fee on the spend; the taker pays the hub's fee on taking.

### The bytes of a bearer note

All integers are big-endian. This is version 2.

| Field | Size | Value |
| --- | --- | --- |
| `version` | 1 | `0x02` |
| `network` | 1 | The network's tag byte ([01-primitives.md](01-primitives.md#networks)). |
| `seed` | 32 | $`S`$. |
| `hub` | 16 | The hub id ([The hub id](#the-hub-id)). |
| `scheme` | 1 | 0 for `https://`, 1 for `http://`. |
| `rest_len` | 1 | The length of `rest`, 1 to 64. |
| `rest` | `rest_len` | The rest of the hub's URL, as a location writes it ([Hub locations](#hub-locations)). |
| `keyset` | 32 | The note keyset id of the notes ([02-notes.md](02-notes.md#the-note-keyset)). |
| `group_count` | 1 | The number of groups, 1 to 255. |
| `groups` | any | `group_count` groups, as below. |

A group is the notes of one payment:

| Field | Size | Value |
| --- | --- | --- |
| `proposal` | 32 | The id of the payment's proposal ([05-payments.md](05-payments.md)). |
| `ephemeral` | 33 | The proposal's ephemeral key $`A`$, a point that is not the identity. |
| `note_count` | 1 | The number of notes, 1 to 255. |
| `notes` | any | `note_count` notes, as below. |

| Field | Size | Value |
| --- | --- | --- |
| `index` | 4 | `u32`, the derivation index of the note, with the high bit set for the refund branch ([02-notes.md](02-notes.md#paying-an-address)). |
| `amount` | 8 | `u64`, msat, not zero. |
| `tail_len` | 2 | `u16`, the length of `tail`. |
| `tail` | `tail_len` | The compact note, $`\mathit{ctx} \mathbin{\Vert} \mathit{index} \mathbin{\Vert} \mathit{issued}`$ ([02-notes.md](02-notes.md#the-compact-note)): 199 bytes with a plain issuance, 263 with an opened seal. |

The whole form is at most 5,000 bytes (`MAX_BYTES`): for example 22 notes with a plain issuance (`tail_len` 199) in one group, for any `rest_len`, and not 23. The size is $`85 + \mathit{rest\_len}`$ bytes, plus 66 for each group and $`14 + \mathit{tail\_len}`$ for each note.

A reader MUST refuse, in this order: bytes over 5,000; a version byte of 0 or 1 (a build before value notes) or of more than 2 (a later version); a network byte that is not a network; truncated bytes; a scheme byte that is not 0 or 1 or a `rest` that is not UTF-8; bytes after the last group; a URL that a location could not write for the network (the rules of [Hub locations](#hub-locations)); no group, a group with no note; the same proposal twice; an `ephemeral` that is not a valid point or is the identity; a note with amount zero; the same `index` twice in a group; the sum of the amounts above $`2^{64} - 1`$.

### The text of a bearer note

The text is `licash:` and the bech32 of the bytes, lowercase: the prefix `licashbearer` on mainnet and `tlicashbearer` on the other networks, the bytes as 5-bit groups padded with zero bits, with no version character. The checksum is the bech32m checksum (its polynomial and its constant `0x2bc830a3`) over a text of up to 8,192 characters (`MAX_CHARS`, counted after `licash:`, so prefix, separator, data and checksum), not the 1,023 of bech32m. A text of more is refused whatever its checksum. The BCH code of bech32 detects every error of up to 4 characters only in a text of 1,023 characters or fewer: a longer text may be damaged and read all the same one time in $`2^{30}`$.

A reader takes the text with or without `licash:` in either case, trims it, and reads it in one case. It MUST refuse a text whose prefix is not one of the two, whose checksum fails, whose bytes break the rules above, and a text that is not exactly what the writer writes for those bytes: a prefix of another network than the `network` byte, or padding bits that are not zero.

### The identifier

The identifier of a bearer note is $`\mathrm{TH}(\texttt{"licash/bearer/id"}, \mathit{seed})`$, 32 bytes. It names the note for whoever holds a copy and says nothing of it. It is not sent to a hub.

### Taking a bearer note

The taker (a wallet) takes the money into its own address in these steps:

1. It refuses a note of another network.
2. It finds, among the hubs it trusts, the hub whose hub id is the note's. It does not trust the hub for being in the note, and does not reach one it does not trust: the URL in the note is a hint to find the hub, and the user may trust the hub first.
3. If it knows the keyset the note names, it checks each note offline: it derives the keys of the address from $`\mathit{seed}`$ ([02-notes.md](02-notes.md#owner-keys-and-the-address)), derives each note for its `ephemeral`, `amount`, branch and position as [02-notes.md](02-notes.md#paying-an-address) says, and verifies the compact note under the keyset ([02-notes.md](02-notes.md#the-bytes-of-a-note)). A note that fails makes the bearer note invalid. If it does not know the keyset, it asks the hub for its keysets ([04-hub-api.md](04-hub-api.md)) and verifies then; a keyset the hub does not have refuses the note.
4. It asks the hub whether those notes are unspent. If none is, the note was taken by another.
5. It pays all that remains, less the hub's fee on the spend, as an ordinary payment from the keys of $`\mathit{seed}`$ to its own address, once: a payment recorded before it is made, so that an interrupted take finishes the same payment and never makes another. A note worth no more than the fee cannot be taken.
6. A hub that answers `spent` ([04-hub-api.md](04-hub-api.md)) to the spend means another got there first.

The hub learns that the notes it is asked about belong together, as they did when they were paid to one address. It learns nothing of the text.

### The QR form of a bearer note

A note whose text, in uppercase and with its `LICASH:`, is at most 600 characters (`STATIC_QR_MAX`) is shown as one QR code of that uppercase text. With the tails of this version no note is that short (the smallest, one note with a plain issuance at a hub whose `rest` is one byte, is 365 bytes and 610 characters), so every note is shown as frames; a reader MUST still read a note given as one text. A longer note is shown as the frames of an animated QR code: a [Blockchain Commons UR](https://github.com/BlockchainCommons/Research/blob/master/papers/bcr-2020-005-ur.md) of the type `licash-bearer`, whose payload is the bytes of the note as a CBOR byte string.

- The bytewords are those of the Blockchain Commons bytewords specification (BCR-2020-012) in the minimal style: two letters for each byte, with the CRC-32 the style appends.
- Bytes that fit one fragment (the CBOR byte string, header included, is at most the fragment size) are one text, `ur:licash-bearer/<bytewords>`. Larger ones are the parts of a fountain code ([BCR-2024-001](https://github.com/BlockchainCommons/Research/blob/master/papers/bcr-2024-001-multipart-ur.md)), `ur:licash-bearer/<n>-<count>/<bytewords>`. The first `count` parts are the chunks, and any part after them is the exclusive or of chunks chosen by the code, so that a part replaces any chunk a scanner missed. A writer gives the `count` chunks and as many mixed parts after them, for a display to loop through.
- Parts are written in uppercase, for the QR alphanumeric mode, and read in either case.

**Reference default:** a fragment is 150 bytes and a frame is shown for 200 milliseconds.

A reader of frames takes the parts in any order and any number of times, ignores a damaged part and a text that is not a part of its type, and starts again on a part whose count, length or checksum differs from the message under way. It reads at most 4,096 characters in a part, 4,096 parts of one message and a message of at most 64 KiB (the bearer note is read from the message with the rules above, and its own limit of 5,000 bytes). A single part read alone is a complete note only when it is the one part of a message.

## Bearer drops

**Reference:** `crates/licash-wallet/src/bearer_drop.rs` (`BearerDrop`, `drop_mailbox_secret`, `relay_parts`), `crates/licash-api/src/host.rs` (`remote_relay`)

A bearer drop is a short text for a bearer note left, encrypted, on Nostr relays, in place of the note's own text or QR frames. The sender leaves the note in the mailbox of a one-off Nostr key, on up to two relays. The drop names that key's secret and the relays, so whoever reads the drop can reach the mailbox and read the note, which nobody else can. The note stays what pays, and a drop is one more way to hand it over.

A drop is not money by itself, but it is the key to a note, so it is as sensitive as the note: whoever reads the drop can fetch the note and spend it. A reader MUST NOT log it.

### The bytes of a drop

This is version 1.

| Field | Size | Value |
| --- | --- | --- |
| `version` | 1 | `0x01` |
| `network` | 1 | The network's tag byte. |
| `secret` | 16 | The first 16 bytes of $`\mathrm{TH}(\texttt{"licash/bearer/drop"}, \mathit{seed})`$, with $`\mathit{seed}`$ the 32-byte seed of the note. |
| `relay_count` | 1 | 1 or 2. |
| `relays` | any | `relay_count` relays, as below. |

| Field | Size | Value |
| --- | --- | --- |
| `scheme` | 1 | 0 for `wss://`, 1 for `ws://`. |
| `rest_len` | 1 | The length of `rest`, 1 to 64. |
| `rest` | `rest_len` | A host, optionally a port and a path, with no trailing `/`. |

The size is $`19 + \sum (2 + \mathit{rest\_len})`$ bytes. The mailbox's secret is not in the bytes but derived: $`\mathrm{TH}(\texttt{"licash/bearer/drop/mailbox"}, \mathit{secret})`$, 32 bytes, a Nostr secret key (the mailbox key is its public key, as [15-delivery.md](15-delivery.md) uses a mailbox's).

A `rest` is written, and a reader MUST refuse one that is not, only if all of these hold: it has 1 to 64 bytes, each printable ASCII (`0x21` to `0x7e`) and none of `?`, `#`, `@` and `\`; it does not start with `/` or `:`; and the relay it makes is one a wallet may reach: on regtest any, else `wss://` of a public host or any relay of an onion service ([04-hub-api.md](04-hub-api.md); `ws://` of a public host is not allowed). A writer drops a single trailing `/` of a URL, and a reader MUST refuse a `rest` that ends in `/`. A reader MUST also refuse a version other than 1, a network that is not a network, a count other than 1 or 2, a scheme byte above 1, the same relay twice, and bytes after the last relay.

**Reference default:** the sender writes the first two relays it is given that can be written, those of onion services after the others, and refuses to write a drop for which none can be.

### The text of a drop

The text is `licash:` and the bech32m of the bytes, lowercase: the prefix `licashdrop` on mainnet and `tlicashdrop` on the other networks, no version character, the usual 1,023 characters at most. It is read as a bearer note's text is: with or without `licash:`, in either case, and only if it is exactly what a writer writes for those bytes (the prefix of the network, zero padding bits).

### Leaving and collecting

The sender sends the note's text to the mailbox key, wrapped for Nostr as [15-delivery.md](15-delivery.md) specifies for a drop. The note's seed gives the same `secret` and mailbox every time, so one note is always left at the same mailbox.

The taker reads the drop, refuses it if it is of another network, derives the mailbox secret, and fetches the messages addressed to that key from the relays the drop names ([15-delivery.md](15-delivery.md)). Of the texts it opens, it ignores each that is not a bearer note, is of another network, or whose seed does not give `secret` ($`\mathrm{TH}(\texttt{"licash/bearer/drop"}, \mathit{seed})`$ cut to 16 bytes), and takes the first that is. No such note is a refusal. It then takes the note as [Taking a bearer note](#taking-a-bearer-note) says.

## Signed receipts

**Reference:** `crates/licash-wallet/src/locks/receipts/app.rs` (`Offer`, `Offer::parse`, `Offer::parse_proof`, `Offer::details`, `Offer::verify_proof`, `Wallet::inspect_offer`, `Wallet::receipt_app_action`), `crates/licash-wallet/src/locks/receipts/code.rs` (`write`, `read`), `crates/licash/src/receipt.rs` (`ORDER_BYTES`, `INVOICE_BYTES`), `apps/ui/src/receipts-logic.ts` (`ATTRIBUTION`, `ReceiptInspection`, `ReceiptProof`)

A signed receipt ([06-locks.md](06-locks.md#signed-receipts)) travels as two texts: an offer, from the party that starts it to the party that completes it, and a proof, from the payer to anyone. Each has two forms: a legacy text, a JSON text that starts with `licash-receipt:` or `licash-proof:`, and a compact code, a bech32m text that starts with `licash:licashreceipt1` or `licash:licashproof1` ([The compact code](#the-compact-code)). A reader of a payment code or URI refuses both forms, and a reader of these refuses every other text. A wallet reads either form and keeps and mails the legacy text of an offer: the compact code is how a wallet's app shows and scans it.

### The text of an offer

The text is `licash-receipt:` followed by one JSON object, written compact, with no space, and of at most 1,518 bytes in all (the size of a notice's text, [15-delivery.md](15-delivery.md#the-lock-notice-feed)):

| Member | Type | Value |
| --- | --- | --- |
| `url` | string | The hub the payment is made at: the URL of a hub the reader trusts. |
| `id` | string or `null` | The lock's proposal id, 64 hexadecimal digits, once a payment was made. `null`, or absent, of an invoice no payment has filled. |
| `data` | string | Hexadecimal, lowercase when written, of an invoice (336 bytes, 672 digits) or an order (223 bytes, 446 digits) of [06-locks.md](06-locks.md#signed-receipts). |
| `description` | string | What the order is for, in plain text of at most 160 bytes with no control character and none of U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069 (they reorder text). |

A writer writes the members in this order. A reader MUST refuse a text without the prefix, one that is not such an object, one with another member, one of more than 1,518 bytes, an `id` that is not 64 hexadecimal digits, a `data` of another length, an order or an invoice that does not decode, a `description` of more than 160 bytes, or with a control character or one that reorders text, and one whose SHA-256 is not the order's `description`. An offer with no `id` MUST be an invoice: an order is offered with the id of the lock that pays it, as the lock holds no order. Whitespace around the text is ignored.

Its attribution is `invoice` when `data` is an invoice and `offer` when it is an order. The attribution is for the reader and for what it shows ([What a reader shows](#what-a-reader-shows)); it is not a member.

| Offer | `id` | Made by | For |
| --- | --- | --- | --- |
| Invoice | `null` | The payee | The payer, who pays it: the lock is under the invoice's point $`T`$. |
| Invoice paid | The lock | The payer | The payee, who accepts the lock that paid it. |
| Order paid | The lock | The payer | The payee, who accepts the lock or ignores it. |

An invoice is paid and an offer with an `id` is accepted: a wallet refuses to pay an offer with an `id`, and to accept one without.

### The compact code

The compact code of an offer is `licash:` and a bech32m of the bytes below, under `licashreceipt` on mainnet and `tlicashreceipt` on the other networks; that of a proof is under `licashproof` and `tlicashproof`. The checksum is bech32m's with the longer code of a bearer note ([The text of a bearer note](#the-text-of-a-bearer-note)), and a text is at most 1,805 characters in all, prefix and scheme included. All integers are big-endian.

| Bytes | Value |
| --- | --- |
| 1 | The version and variant: `0x10`, plus `0x01` if the data is an order rather than an invoice, plus `0x02` if an id follows. Any other value is refused. |
| 336 or 223 | The `data` of the offer, as bytes: an invoice's, or an order's if `0x01` is set. |
| 32 or 0 | The `id` of the offer, as bytes, if `0x02` is set. |
| 2 and 1 to 512 | The length of the hub's `url` and its UTF-8 bytes, with no control character. |
| 1 and 0 to 160 | The length of the `description` and its UTF-8 bytes. |
| 64 or 0 | The payee's signature, in a proof only. |

The reader of a code takes the offer, and the signature of a proof, it writes. It MUST refuse a text with both cases or any character not of the bech32 alphabet, with a wrong checksum, with the prefix of the other kind of code or of another network than the order's, with padding bits that are not zero (or a whole character of padding), with bytes missing or left over, with a length it does not hold, and an offer that [the text of an offer](#the-text-of-an-offer) would refuse (an offer with no `id` MUST be an invoice, and the `description` is the order's). Nothing else reads as the offer: a reader writes the offer's code again and refuses the text unless it is the same, with its scheme and in lower case. It also refuses an offer whose legacy text would be of more than 1,518 bytes, which is what it stores. The scheme `licash:` may be left out, and its case is free. A QR code of one is its text in upper case, whole.

A wallet keeps the offers it accepts, and mails them in notices, as legacy texts: a compact code it reads is turned into the legacy text of the same offer first. A proof is made of the signature and the offer, whichever text it is read from, and verified as [The text of a proof](#the-text-of-a-proof) says.

### What a reader checks

Before it pays or accepts, a reader MUST: find the hub it trusts that it knows at `url`, at any URL it knows it by, or else the one of the order's keyset, and refuse otherwise; refuse an order of another network than its own, or of a keyset that hub does not issue under; and, of an offer with an `id`, refuse one whose order is not for its own address and read the lock at the hub ([06-locks.md](06-locks.md#lock-state-get-v1lockid)): the lock's amount and expiry are the order's, and its terms are the invoice's point $`T`$ (an invoice) or a signature lock with the order's commitment (an order). The state of an offer it shows is `pending` (the lock is unsettled and its expiry not reached), `paid`, `refunded`, or `expired` (unsettled with the hub's height at or past the expiry). Then it reveals nothing before the checks of [Before revealing a secret](06-locks.md#before-revealing-a-secret).

### The text of a proof

The legacy text is `licash-proof:`, the 128 hexadecimal digits of the payee's signature (64 bytes), `:`, and the offer text of the lock that returned it: `licash-proof:<signature>:licash-receipt:{...}`. The payer makes it when the signature is known to it ([06-locks.md](06-locks.md#what-a-signature-reveals)); it is not a secret, and anyone it is shown to checks it with no hub, no chain and no wallet. A verifier MUST read the offer as above, or read the compact code of the proof, and then check:

- of an invoice, that the signature is the recipient's acceptance of the order with the invoice's nonce (BIP340 under the x-only key of $`B_s`$ over the order's acceptance digest, with the invoice's $`R_x`$ as its first 32 bytes);
- of an order, that the offer has an `id` and that the signature is the order's key's signature of the lock with that id and the order's commitment ([06-locks.md](06-locks.md#offers)).

It shows what the order says: the recipient's address (198 hexadecimal digits, to be compared with an identifier it already holds, as a proof proves nothing of whose address that is), the amount in msat, the description, the expiry, and the keyset's id. The proof's identifier is the order's `reference` (hexadecimal, 64 digits) for an invoice and the lock's id for an order. It does not show that a payment was made at `url`: the hub of the offer is not signed.

### What a reader shows

A reader that shows an offer or a proof MUST say what the signature attributes, in the words of its attribution:

| Attribution | Title | What it says |
| --- | --- | --- |
| `invoice` | Order only | The recipient's signature acknowledges this order. It does not identify a particular payment. |
| `offer` | A proposal | This payment is a proposal: the recipient may accept or ignore it until it expires. The signature, if they accept, names this payment and no other. |

The reference wallet also tells a payer, before a lock, the cost of it: the amount is locked at the hub until the payee accepts or the expiry passes, and returns to the payer only after it; and it tells a payee, before it accepts, that accepting reveals its signature to the hub and the payer, and that without a contract it trusts the hub for the payment. It shows an offer or a proof as a QR code only when its text is at most 1,800 characters, else as text alone.
