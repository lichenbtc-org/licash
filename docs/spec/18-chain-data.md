# Reading Bitcoin

This chapter specifies the one chain-data route a hub serves, `GET /v1/chain/tweaks` (the silent payment tweaks of blocks), and states what a wallet and a service read from Bitcoin, from which kinds of source (a Bitcoin Core node, an Esplora server, a block-dn server) and with which checks. Read [04-hub-api.md](04-hub-api.md) first for the transport, the problems and the info document, and [01-primitives.md](01-primitives.md) for points. [BIP352](https://github.com/bitcoin/bips/blob/master/bip-0352.mediawiki) (silent payments) and [BIP158](https://github.com/bitcoin/bips/blob/master/bip-0158.mediawiki) (block filters) are not restated: this chapter names what Licash takes from them and every choice it makes on top. Esplora, Bitcoin Core's JSON-RPC and block-dn are external interfaces: only the endpoints and calls the reference uses, and what it checks of their answers, are listed. Test vectors for this chapter are in [vectors/18-chain-data.json](vectors/18-chain-data.json), in the format of [vectors/README.md](vectors/README.md).

Two notations are used here. $`\mathrm{ser}(P)`$ is the 33-byte compressed encoding of a point $`P`$ ([01-primitives.md](01-primitives.md)). $`\mathrm{TH340}(\mathit{tag}, m_1, \ldots, m_k)`$ is the tagged hash of BIP340, which BIP352 uses ([01-primitives.md](01-primitives.md#hashes)): it is not $`\mathrm{TH}`$. A hash read as a scalar $`s`$ is refused when $`s`$ is 0 or at least $`n`$.

## Overview

**Reference:** `crates/licash-wallet/src/silent.rs` (`Blocks`), `apps/chain-client/src/lib.rs` (`Source`), `crates/licash-blockdn/src/lib.rs`, `apps/web/core/src/esplora.rs` (`Esplora`), `apps/mobile/core/src/chain.rs` (`ChainSource`)

Bitcoin is read by wallets, hubs and swap providers. None of them needs a full node of its own, and each source is trusted only as far as the checks below bound it.

| Party | What it learns from Bitcoin | For | Sources |
| --- | --- | --- | --- |
| Wallet | The best chain's height and block hashes, the blocks that may pay it, and whether its coins are spent. | Finding silent payments and fallback payments (this chapter). Its other reads of Bitcoin are those of [13-swaps-onchain.md](13-swaps-onchain.md) and [10-recovery.md](10-recovery.md). | Esplora, Bitcoin Core, block-dn beside an Esplora, a hub's tweaks, and on the phone its light client. |
| Hub | Its best chain, each block's transactions with the scripts their inputs spend. | The tweak index (this chapter). Its reads for locks and contracts are [06-locks.md](06-locks.md)'s, [07-contract.md](07-contract.md)'s and [11-statement.md](11-statement.md)'s. | Bitcoin Core or Esplora. |
| Swap provider | Block hashes and transactions, fee rates, whether a transaction is held. | [13-swaps-onchain.md](13-swaps-onchain.md). | Bitcoin Core or Esplora. |
| Any of them | Transactions to broadcast, and whether the source holds one. | [Broadcasting](#broadcasting). | Bitcoin Core or Esplora (the phone's light client hands a transaction to Bitcoin peers). |

The trust each source is given:

- A chain source (Bitcoin Core or Esplora) is trusted for which blocks are the best chain, and for the scripts that a block's inputs spend. The reference does not check the proof of work of the headers it reads from a chain source in these paths: the header rules of the statement are [11-statement.md](11-statement.md)'s. What it does check is that the data it asks for is the data it gets: a block hashes to the hash asked for and its transactions are its header's ([Esplora and Bitcoin Core](#esplora-and-bitcoin-core)).
- A block-dn server is trusted no more than the chain source beside it ([Block filters and headers from block-dn](#block-filters-and-headers-from-block-dn)). A lying filter can hide a payment from a wallet, as a lying chain source can. It cannot make the wallet believe in a payment, because the wallet reads the block and finds the payment in it. The reference's Rust readers (hub, desktop, web) do not verify the filters against BIP157 filter headers: the filter that decides whether a block is read is trusted, and only a block read on a match is checked against it.
- The phone's light client (a BIP157 and BIP158 client over Bitcoin's peer-to-peer network, which the wallet reads through `ChainSource`: height, hash, header and time at a height, a filter, a block, a transaction to hand to peers, and the unconfirmed transactions that peers relayed for a script, which are hints) is trusted for the best chain, and does its own checking: the interface states that a filter is checked against the chain's filter headers, and the light client's documentation that it takes block and filter headers from peers, except that a release may pin a deep block of each network: its header files (block and filter headers, from genesis to that block) are then imported from a block-dn server, and each must match the pinned length, SHA-256 and last entry. It checks each filter of a block-dn file against the filter headers it holds (from peers, or from the pinned import) before it caches the file. The wallet does not repeat those checks, and checks every block it reads against its hash and merkle root ([Finding the outputs on chain](#finding-the-outputs-on-chain)).
- A hub's tweaks are trusted to be complete, not to be honest ([The hub's block tweaks](#the-hubs-block-tweaks)). A hub that withholds or forges tweaks hides payments. It can never take them.

## The hub's block tweaks

**Reference:** `crates/licash-api/src/lib.rs` (`TWEAKS`, `MAX_TWEAK_BLOCKS`, `TweaksQuery`, `BlockTweaks`, `Info`), `apps/hub/src/lib.rs` (`chain_tweaks`, `few_answers`, `IMMUTABLE_DEPTH`, `TWEAK_ANSWERS`), `apps/hub/src/tweaks.rs`, `crates/licash-onchain/src/silent.rs` (`tweak`, `input_key`), `apps/chain-client/src/lib.rs` (`taproot_spends`, `follow`)

A tweak lets a light wallet find the payments to its silent payment address without downloading blocks: for each transaction of a block that may pay a silent payment, the hub serves one point, from which the wallet derives the output keys that a payment to it would use and looks for those in the block's compact filter.

### Advertising

A hub that runs a tweak index mounts the route and states in its info document ([04-hub-api.md](04-hub-api.md)) the field `tweaks`, a `u32`: the height of the first block whose tweaks it serves. The field is present once the index has chosen its first block, which it does in its first round after it has found the chain source to be of the hub's own network and read the chain's tip (so it can be present before the index holds any block, and a route answers 503 until it is), and the block is never later changed: the hub serves every block from it up to the newest block it has indexed, without a gap. The field is omitted, not `null`, while it is not present. A hub that runs no index does not mount the route: a request answers 404, and the info has no `tweaks`. A wallet MUST NOT ask a hub for tweaks unless the info names `tweaks`, and MUST NOT ask for blocks below it.

**Reference default:** an operator names the first block when the index is created, else it is the chain's tip at that round. The reference hub indexes only the chain of its own network: a chain source of another network indexes nothing.

### The route

`GET /v1/chain/tweaks?from={from}&count={count}` is public and answers JSON.

| Query | Type | Required | Meaning |
| --- | --- | --- | --- |
| `from` | `u32`, decimal | yes | The height of the first block asked for. |
| `count` | `u32`, decimal | yes | How many blocks, from `from` on: 1 to 144 (`MAX_TWEAK_BLOCKS`). |

The answer is a JSON array of objects, one for each block from `from` on that the index holds, in increasing height, up to `count` of them:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `height` | `u32` | yes | The block's height. |
| `hash` | string | yes | The block's hash as Bitcoin shows it: 64 lowercase hexadecimal digits, the double SHA-256 of the header written with its bytes reversed. |
| `tweaks` | array of `hex(33)` | yes | The block's tweaks ([How a block's tweaks are computed](#how-a-blocks-tweaks-are-computed)), each a compressed point, in the order of the transactions that they belong to. Empty when no transaction qualifies. |

The array holds the blocks `from`, $`\mathit{from} + 1`$, ... without a gap, up to the lower of $`\mathit{from} + \mathit{count} - 1`$ and the newest block indexed. A `from` above the newest block indexed answers an empty array with status 200. A hub never answers a block it does not hold, and a reader MUST NOT read a shorter array than asked for as an error: it means the index ends there.

### Refusals

The checks are made in this order. The problem codes are those of [04-hub-api.md](04-hub-api.md#problems).

| Check | Status | Code | Message of the reference |
| --- | --- | --- | --- |
| Fewer than 4 tweak answers are held at once | 503 | `unavailable` | "too many tweak requests now: later" |
| `from` and `count` are present, and unsigned decimal integers that fit a `u32` | 400 | `invalid` | The parser's text. |
| `count` is 1 to 144 | 400 | `invalid` | "count: 1 to 144 blocks" |
| The index can be read | 503 | `unavailable` | "the hub cannot serve now" |
| The index has a first block | 503 | `unavailable` | "no tweaks indexed yet" |
| `from` is not below the first block | 400 | `invalid` | "tweaks are served from block {first} on" |

A request is a read: a client MAY repeat it, and MUST repeat one that answers `unavailable` only later ([04-hub-api.md](04-hub-api.md#retries)). The same request can answer differently later: a range at the index's end grows, and a reorganization replaces blocks.

**Reference default:** at most 4 answers are held at once, each from its reading until its body is sent or 120 seconds pass.

### Caching

A successful answer carries a `Cache-Control` header:

| Condition | Value |
| --- | --- |
| The answer holds all `count` blocks, and the last block asked for, $`\mathit{from} + \mathit{count} - 1`$, is at least 144 blocks below the newest block indexed (`IMMUTABLE_DEPTH`) | `public, max-age=31536000, immutable` |
| Otherwise | `no-cache` |

A hub MUST NOT mark an answer immutable on any other condition. The 144 blocks are the depth below which the reference treats no reorganization as possible ([Depths and reorganizations](#depths-and-reorganizations)). A cache in front of a hub can serve the settled ranges to every wallet. The refusals carry no such header.

### How a block's tweaks are computed

A block's tweaks are the tweaks of its transactions, in the order the transactions are in the block, for those that have one. The coinbase transaction (the first) has none. A transaction has a tweak when the following all hold, as BIP352 requires of an index server's data, and with these exact rules of the reference.

**What the hub needs.** For each transaction of the block but the coinbase that has at least one output whose script is a taproot output (34 bytes: `0x51`, `0x20`, then 32 bytes: the shape alone, the 32 bytes are not checked to be a point), the hub needs the script of the output each of its inputs spends, in input order. It reads them from its chain source ([Esplora and Bitcoin Core](#esplora-and-bitcoin-core)) and does not check them against the transaction that made the outputs. It checks of each answer that it names the transaction at that place in the block and has as many scripts as the transaction has inputs. A transaction whose inputs' scripts the source does not give (or gives otherwise) leaves its block unindexed: the hub does not skip it, it tries the block again.

**Which inputs count.** The key of an input, from the input and the script it spends, is the first row that applies:

| Spent script | The input's key |
| --- | --- |
| P2PKH (25 bytes: `OP_DUP OP_HASH160 <20> OP_EQUALVERIFY OP_CHECKSIG`) | The 33 bytes in the `script_sig` that are the last such window (from the end of the `script_sig` backwards, the first window of 33 bytes found) whose `HASH160` is the 20 bytes of the script, and that are a valid compressed point. None if there is none. |
| P2SH (23 bytes) | Only if the `script_sig` is 23 bytes and its last 22 bytes are a P2WPKH script (`0x00 0x14 <20>`): the last witness item, if it is 33 bytes and a valid compressed point. Otherwise none. BIP352 requires the first byte of the `script_sig` to be `0x16`: the reference does not check it. |
| P2WPKH (22 bytes) | The last witness item, if it is 33 bytes and a valid compressed point. None if there is no witness. The key is not checked against the script's 20-byte hash (consensus ensures it for a confirmed transaction). |
| P2TR (34 bytes) | See below: the point with the script's 32-byte key as its x coordinate and an even `y`. |
| Any other | None: the input adds no key, and the transaction still counts. |

For a P2TR input the witness stack is read as BIP341 does: if it has more than one item and the last item starts with `0x50`, that last item is the annex and is dropped. The input has no key when the stack is then empty. When more than one item is left, the last is a control block: the input has no key if its length is below 33, above $`33 + 32 \times 128`$, or not 33 plus a multiple of 32, or if its bytes 1 to 32 are the BIP341 NUMS point `50929b74c1a04954b78b4b6035e97a5e078a5a0f28ec96d547bfee9ace803ac0`. When one item is left (a key-path spend), the input has a key. The key is the script's 32 bytes as an x-only key with an even `y`, and the input has none if they are not the x coordinate of a point.

**Which transactions.** A transaction has no tweak when any of these holds, in this order:

1. None of its outputs is a taproot output.
2. An input spends an output whose script is a witness program of version 2 to 16 (as BIP352 says): a script of 4 to 42 bytes whose first byte is `OP_0` or `OP_1` to `OP_16`, whose second byte is a direct push of 2 to 40 bytes, and whose length is that push plus 2. Versions 0 and 1 do not exclude.
3. No input has a key.
4. The sum of the inputs' keys is the identity (the keys cancel).
5. The input hash below is 0 or at least $`n`$.

**The tweak.** Let $`A`$ be the sum of the points of the inputs that have a key, in any order. Let $`\mathit{outpoint}_L`$ be the smallest of the outpoints of all the inputs, with or without a key, comparing the 36-byte serializations as byte strings, where an outpoint is its transaction id in the order the bytes are hashed (the reverse of how Bitcoin shows it), then the output index as $`\mathrm{LE32}`$. Then:

```math
\begin{aligned}
\mathit{input\_hash} &= \mathrm{TH340}(\texttt{"BIP0352/Inputs"}, \mathit{outpoint}_L \mathbin{\Vert} \mathrm{ser}(A)) \quad \text{(read as a scalar)} \\
\mathit{tweak} &= \mathit{input\_hash} \cdot A \quad \text{(written as } \mathrm{ser}(\mathit{tweak})\text{)}
\end{aligned}
```

The tweak is the BIP352 tweak data of the transaction, 33 bytes: the hub serves the summed key times the input hash, not the summed key. Where Licash chooses within or beyond BIP352: the hub indexes every transaction with a taproot output, though BIP352 lets an index skip those with no unspent one; it does not check that a transaction is consensus-valid, which its chain source has vouched for by putting it in a block; it takes the scripts the inputs spend as the source tells them; it does not check the first byte of the P2SH `script_sig`; and it gives the P2PKH window rule above. It is not tied to a transaction by the answer: a wallet that wants the transaction reads the block.

### How a hub follows the chain

A hub indexes its chain source's best chain, one block at a time, from its first block. For each block it reads the source's hash at the height, fetches the block, checks that it hashes to that hash and that its transactions are its header's merkle root, and stores the block's hash and tweaks. It stores the block only if the block's header names the newest stored block as its previous block. When it does not, the hub forgets its newest stored block and tries again. At the source's tip, when the source's hash at the newest stored height (or at its own tip height, if lower) is not the stored one, the hub forgets the stored blocks from that height up. So what a hub holds is a chain of linked blocks, and a block's hash is the one the hub's source gave for its height when it was read. An index can lag a reorganization until its next round.

**Reference default:** a round at an interval the operator sets. A round that fails is repeated after a wait that doubles up to 5 minutes (or the interval, if longer), and the operator is alerted when the index has not moved on for 30 minutes.

### What a wallet MUST check

A wallet asks for at most the lower of 144, the blocks it still wants and the blocks up to the chain's height, from the block after the last it looked in. It MUST refuse (and treat as an `unavailable` hub) an answer in which:

- the block at index $`i`$ of the array does not have `height` equal to $`\mathit{from} + i`$;
- a `tweaks` item is not a valid point (the identity is not a tweak). A hub MUST write each tweak as its 33-byte compressed point ([01-primitives.md](01-primitives.md)). **Reference default:** the reference wallet reads each item with its secp256k1 library, which also accepts a 65-byte uncompressed point, so it does not refuse one; another wallet MAY refuse an item that is not 33 bytes;
- a block's `hash`, compared as text with the hash of its own best chain at that height (as 64 lowercase digits in Bitcoin's order), differs.

An array longer than `count` is read as its first `count` blocks. An array shorter than `count` ends the batch: the wallet scans up to the last block it was given and asks again later. A wallet that asks several hubs for the same blocks leaves out of the batch a hub that fails a check above, and takes for each block the union of the tweaks of the hubs that served it.

**Reference default:** a wallet that asks several hubs at once waits 10 seconds for the others after one answers the whole range.

### What a hub that omits or invents can cause

- A hub that omits a tweak (or a block's whole tweaks) hides the payments of that transaction from a wallet that has only this hub: the wallet looks for no output of it, and the payment is never found by this scan. The wallet can find it by scanning again with another hub that serves the block, or without tweaks (below).
- A hub that gives a tweak that no transaction has, or a wrong one, makes the wallet derive output keys that no transaction pays. It costs the wallet at most the block's filter check and, if the filter matches, one block fetched. It cannot make the wallet find a payment: a payment is found only in a block the wallet fetched and checked against its header ([Finding silent payments with tweaks](#finding-silent-payments-with-tweaks)).
- A hub that names another block than the chain's at a height is passed over. A hub whose index lags a reorganization is passed over until it catches up: a wallet cannot tell it from a hub that lies, and does not need to.
- A hub cannot take a coin: the tweak does not carry any secret, and a coin is the wallet's by the keys the wallet derives.
- A hub learns which blocks a wallet asks for. The answer does not depend on who asks.

## Finding silent payments with tweaks

**Reference:** `crates/licash-onchain/src/silent.rs` (`Scanner`, `candidates`, `scan`, `fallback`, `K_MAX`, `CHANGE`), `crates/licash-wallet/src/silent.rs` (`scan_with`, `look`, `unwind`, `union`, `tweaks_of`, `fallbacks`)

A wallet has a silent payment address of BIP352, from a scan secret $`b_{\mathrm{scan}}`$ and a spend key $`B_{\mathrm{spend}}`$, and looks for the label 0 (`CHANGE`, the label of the change of its own spends) always and any other labels it hands out. The reference wallet hands out no other label: it looks for the unlabeled address and label 0 only. The address's text is BIP352's (bech32m, `sp` on mainnet and `tsp` on test networks, version 0, the 33-byte scan key then the 33-byte spend key, which is $`B_m`$ for a labeled address). For a label $`m`$, $`\mathit{label}_m = \mathrm{TH340}(\texttt{"BIP0352/Label"}, b_{\mathrm{scan}} \mathbin{\Vert} \mathrm{BE32}(m))`$ read as a scalar, and $`B_m = B_{\mathrm{spend}} + \mathit{label}_m \cdot G`$. The reference derives the keys from the BIP32 master key of the wallet's 32-byte seed, taken as the BIP32 seed ([16-codes.md](16-codes.md#what-the-seed-derives) has the seed), at `m/352'/c'/0'/1'/0` (scan) and `m/352'/c'/0'/0'/0` (spend), with $`c`$ 0 on mainnet and 1 on the test networks, as BIP352 says.

### From a tweak to candidate output scripts

For a tweak $`T`$ of a block:

```math
\begin{aligned}
\mathit{ecdh} &= b_{\mathrm{scan}} \cdot T \\
t_k &= \mathrm{TH340}(\texttt{"BIP0352/SharedSecret"}, \mathrm{ser}(\mathit{ecdh}) \mathbin{\Vert} \mathrm{BE32}(k)) \quad \text{(read as a scalar)} \\
P_k &= B_{\mathrm{spend}} + t_k \cdot G
\end{aligned}
```

The candidate output keys of $`T`$ are the x-only keys of $`P_0`$ and of $`P_0 + \mathit{label}_m \cdot G`$ for each label $`m`$ the wallet looks for (that is $`B_m + t_0 \cdot G`$), in this order: unlabeled, then the labels in increasing order of $`m`$. A labeled candidate that is the identity is left out. A candidate is the output script `0x51 0x20` followed by the x-only key (a taproot output, `OP_1 <key>`). A payment to the wallet always has an output at $`k = 0`$, so the candidates for $`k = 0`$ are all the wallet needs to know which blocks to read. A tweak for which $`t_0`$ is not a valid scalar, or $`P_0`$ is the identity, has no candidates.

### Fallback outputs

A payer that does not send silent payments pays a plain taproot address the wallet derives from the same keys:

```math
\begin{aligned}
\mathit{tweak}_i &= \mathrm{TH340}(\texttt{"licash/silent/fallback"}, b_{\mathrm{scan}} \mathbin{\Vert} \mathrm{BE32}(i)) \quad \text{(read as a scalar, refused if 0 or not below } n\text{)} \\
\mathit{output}_i &= \text{x-only key of } B_{\mathrm{spend}} + \mathit{tweak}_i \cdot G
\end{aligned}
```

The address is the taproot output $`\texttt{0x51 0x20} \mathbin{\Vert} \mathit{output}_i`$, as is (the key is not tweaked again for taproot). The key $`b_{\mathrm{spend}} + \mathit{tweak}_i`$ signs for it. Indexes start at 0. A wallet watches no fallback index until it hands one out (or starts watching from index 0 after a restore). Then it watches every index from 0 to $`\max(h, p) + \mathit{FALLBACK\_GAP}`$, where $`h`$ is the highest index handed out and $`p`$ is one more than the highest index found paid (0 if none), so that a wallet restored from its seed finds what a copy of it was paid. It hands out the index $`\max(h, p)`$: the one handed out last until it is paid, then the next. A script found to be a watched fallback script is a coin whatever tweaks the block has.

**Reference default:** the gap is 20.

### Finding the outputs on chain

For each block in a batch of tweaks, the wallet makes the set of scripts: the candidates of each tweak of the block, the scripts of its unspent coins found earlier (so that it sees them spent), and the watched fallback scripts. If the set is empty the block is not read.

1. If the chain source serves the block's filter, the wallet asks BIP158 whether the filter holds any of the scripts (`match_any`, keyed by the block's hash). If it holds none, the block is looked in no further. If the source serves no filter, the block is read.
2. A block that is read MUST be checked against its hash: it hashes to the hash the wallet has for the height, and its transactions are its header's merkle root. Otherwise the scan fails.
3. The wallet runs through the block's transactions in order. An input that spends a coin of the wallet marks it spent in this block. The wallet then reads the outputs of the transaction: it takes the taproot outputs whose 32 bytes are a point, and for each tweak of the block whose candidates include one of those keys (and for the tweak the wallet computes itself for a transaction that spends only its own coins) it scans.
4. A scan of tweak `T` over a transaction's taproot output keys goes $`k = 0, 1, 2, \ldots`$: for each $`k`$, the unlabeled $`P_k`$ and each label's $`P_k + \mathit{label}_m \cdot G`$ are compared with the output keys by x coordinate (the parity of the point does not matter). The first of them that is an output key (the unlabeled one first, then labels in increasing order) is a payment; the output is taken out of the set and the scan goes on with $`k + 1`$. The scan stops at the first $`k`$ with no match, at a $`k`$ for which $`t_k`$ is not a valid scalar or $`P_k`$ is the identity, or after $`\mathit{K\_MAX} = 2323`$ outputs ($`k`$ up to 2322). The spend key of a found output is $`b_{\mathrm{spend}} + t_k`$ for an unlabeled one and $`b_{\mathrm{spend}} + t_k + \mathit{label}_m`$ for a labeled one; the output key is signed for as is.
5. Each output of the transaction with a script equal to a found key (a transaction may pay one key twice) is a coin: outpoint, value and the key. An output whose script is a watched fallback script is a coin too.

A wallet that scans without a hub's tweaks has no candidates: it reads only the blocks whose filters hold its coins' scripts or its fallback scripts (any block, where the source serves no filter and the set is not empty), and finds the change of its own spends by the tweak it computes. It looks again, with tweaks, at the blocks it scanned without them once it scans with a hub that serves them.

**Reference default:** a scan records each batch of up to 144 blocks whole, so that an interrupted scan goes on from the last batch. It keeps the hashes of the last 288 blocks it looked in.

### Reorganizations

A wallet MUST look for a reorganization before each scan. The reference keeps the heights and hashes of the 288 blocks it last looked in (`KEEP_BLOCKS`). Before it scans it reads the chain's hash at each of them, newest first, and takes the newest whose hash is the chain's: every block after it left the best chain, so the coins found in them and the spends seen in them are forgotten, and the scan begins again at the block after it. When the chain's height is below the newest block it looked in, it does nothing and waits for the chain. When no kept block is the chain's, the reorganization is deeper than the wallet remembers: it stops with an error and the owner starts a scan from an earlier block. Tweaks fetched ahead for a scan are checked again against the chain's hashes before they are used.

## Block filters and headers from block-dn

**Reference:** `crates/licash-blockdn/src/lib.rs` (`Status`, `holds_outputs`, `parse_file`, `default_source`, `chain_name`, `REORG_SAFE`, `FILE_FROM`, `MAX_FILE`, `MAX_SHORT`, `MAX_FILTER`), `crates/licash-blockdn/src/headers.rs` (`parse`, `link`, `PER_FILE`, `RUN`, `HEADER`), `apps/chain-client/src/blockdn.rs` (`BlockDn`), `apps/web/core/src/filters.rs` (`Filters`)

A block-dn server (block-dn.org) serves, beside an Esplora, the BIP158 basic filters and the block headers of one chain. A wallet uses it to read only the blocks whose filter matches, and to learn the hashes of many blocks in one request. It is read over HTTP with GET. A node serves its own filters and takes no block-dn server. A regtest has no default one.

**Reference default:** `https://block-dn.org` (mainnet), `https://signet.block-dn.org` (signet) and `https://mutinynet.block-dn.org` (Mutinynet). The base URL is `http` or `https` with no credentials, query or fragment, and no trailing `/`.

### What is read

| Request | Used for | Accepted answer |
| --- | --- | --- |
| `GET /status` | Which chain, how far, how big its files. | Status 200, at most 1 MiB, JSON with `chain_name` (string), `best_filter_height` (`u32`) and optionally `entries_per_filter_file` (`u32`, taken as 2000 when absent or 0). Other fields are ignored. |
| `GET /filters/{start}` | The filters of a file. | Status 200, at most 32 MiB. |
| `GET /filters/single/{height}` | The filter of one block. | Status 200, 1 byte to 1 MiB (the reference reads at most 1 MiB of the answer, so its own 4 MiB bound on one filter only binds inside a file). Status 404 means not indexed yet. |
| `GET /headers/{start}` with `Range: bytes={a}-{b}` | A run of headers. | Status 206, no more bytes than asked for. |

- `chain_name` MUST be `mainnet`, `signet`, `mutinynet` or `regtest` for the wallet's network (Bitcoin, signet, Mutinynet, regtest of [01-primitives.md](01-primitives.md)). A server of another chain is not used again.
- A file `/filters/{start}` has `start` the height rounded down to a multiple of `entries_per_filter_file`. Its body is the filters of the blocks `start`, $`\mathit{start} + 1`$, ... back to back, each as a Bitcoin CompactSize length then that many bytes. A reader MUST refuse a file with a length of 0 or above 4 MiB, a filter cut short, more filters than `entries_per_filter_file`, or a length cut short.
- A file `/headers/{start}` has `start` the height rounded down to a multiple of 100,000 (`PER_FILE`), and the header of block $`\mathit{start} + j`$ is at bytes $`80j`$ to $`80j + 79`$, the 80-byte serialization of a block header. A reader asks for a range of at most 2,000 headers (`RUN`) within one file, and MUST refuse a body that is not a whole number of headers.
- The status says the newest block the server has the filter of (`best_filter_height`): a filter of a block above it is not asked for.

**Reference default:** a status is kept, and read again (at most every 10 seconds on the desktop, once per scan slice in the web wallet) when a block above it is wanted. Blocks at least 100 below the chain's height (`FILE_FROM`) are read by file, those nearer by `/filters/single`. Of a file, the filters of blocks from the wanted height up to 6 below the chain's height (`REORG_SAFE`, block-dn's own depth for sealing blocks into its files) are kept for the next blocks; those nearer are asked singly and never kept. A server that does not answer is left alone for 30 seconds (the web wallet doubles this at each failure up to 10 minutes).

### What bounds the server

1. **Each block read on a match is checked against the filter that matched it.** The filter MUST hold every output script of the block but the empty ones and the `OP_RETURN` ones (`match_all`, keyed by the block hash). A block with none of those is not checked. A server whose filter fails the check is not used again in the session, and what it served is dropped. The check says nothing about a filter that does not match what the wallet wants (the block is then not read), or about the scripts of inputs.
2. **Headers must link.** The run of headers' hashes is each header's own block hash. Each header's previous-block hash MUST be the hash of the header before it, and the first MUST be the last hash of the run verified before it when the run follows that one directly. A run that does not link is refused whole.
3. **A run's last hash MUST be the chain source's.** The reference asks the Esplora for the hash at the height of the run's last header and uses the run only if it is the same. Then every hash of the run is the chain source's. A run that is not (or whose last height the source does not answer) is not used, and the hashes are read from the chain source.
4. **The chain.** A status for another chain is refused (see above).
5. A server that is behind, cannot be reached, or answers otherwise than the table says is not used for that block or run: the wallet reads the block, or the hashes, from the chain source.

Together: a block-dn server can make a wallet miss a payment by a filter that does not match (as an Esplora can by not serving a block), and can make it fetch blocks it did not need. It cannot make it believe in a payment, nor in a hash the chain source does not give.

What this leaves, plainly: the reference's hub, desktop and web readers make no BIP157 check of the filters (no filter header chain, no comparison with filters from other sources). A filter that is wrong in a way that matches nothing the wallet looks for is never detected, because the block is then not read and check 1 never runs. Check 1 catches a wrong filter only for a block that is read, and then only when the filter lacks some output script of the block. A reader that needs more (the phone does: [Overview](#overview)) must verify filters against filter headers itself.

## Esplora and Bitcoin Core

**Reference:** `apps/chain-client/src/lib.rs` (`Source`), `apps/web/core/src/esplora.rs` (`Esplora`), `crates/licash-onchain/src/lib.rs` (`already_had`)

The reference reads a chain through a source, named by a URL: `http(s)://[user:pass@]host:port[?cookie=PATH]` for Bitcoin Core's JSON-RPC (HTTP basic authentication, with a password or the node's cookie file) or `esplora+http(s)://host[:port][/path]` for an Esplora's REST API. The web wallet reads an Esplora only. A source is asked at its URL alone: a redirect is an error. A request has 30 seconds.

### Reads

JSON-RPC calls are made as a POST of `{"jsonrpc":"1.0","id":"licash","method":...,"params":[...]}`. An answer with an `error` member is a failure, as is status 401.

| Read | Bitcoin Core call | Esplora request | What the reference checks |
| --- | --- | --- | --- |
| The best chain's tip | `getblockchaininfo`, fields `blocks` and `bestblockhash` | `GET blocks/tip/height` (decimal text), then the hash at that height | The height parses as a `u32` and the hash parses. |
| The hash at a height | `getblockhash [height]` | `GET block-height/{height}` (text) | Parses as a block hash. |
| A header | `getblockheader [hash, false]` (hex) | `GET block/{hash}/header` (hex) | Decodes as an 80-byte header that hashes to `hash`. |
| A block | `getblock [hash, 0]` (hex) | `GET block/{hash}/raw` | At most 4,000,000 bytes (Esplora). Decodes as a block that hashes to `hash`, and whose transactions' merkle root is the header's. A block read on a block-dn filter is then checked against it. |
| A block's filter | `getblockfilter [hash, "basic"]`, field `filter` (hex). An error of "Index is not enabled" means none. | None (Esplora serves no filters) | Nothing: a node is trusted for its filters. |
| The spends of a block | `getblock [hash, 3]`, each input's `prevout.scriptPubKey.hex` (Bitcoin Core 23 or later) | `GET block/{hash}/txs/{start}` (`start` 0, 25, 50, ...: a page of 25 transactions), each input's `prevout.scriptpubkey`, and `GET tx/{txid}` for a transaction a page does not tell whole | The transaction's `txid` is the block's transaction at that place, it has as many inputs as the block's, and each input has a script. Only the transactions that need them are read ([How a block's tweaks are computed](#how-a-blocks-tweaks-are-computed)): of an Esplora, only the pages holding one. A page of more transactions than asked for is refused. Not checked: that a script is the one the input spends. |
| A transaction waiting | `getrawtransaction [txid, false]` | `GET tx/{txid}/raw` | At most 4,000,000 bytes, and the decoded transaction's id is `txid`. |
| The transaction waiting to spend a coin | `gettxspendingprevout [[{"txid": ..., "vout": ...}]]`, field `spendingtxid` (Bitcoin Core 24 or later; its mempool only), then that transaction as above | `GET tx/{txid}/outspend/{vout}`, fields `spent` and `txid` (its mempool or its chain), then that transaction as above | The transaction's id, and that it spends the coin. None proves nothing: others may know of one. |
| Whether the source has a transaction | `getmempoolentry [txid]` (error code -5: no; its mempool only) | `GET tx/{txid}` (404: no; its mempool or its chain) | Nothing (a status other than 404 or success is an error). |
| Which network | `getblockhash [0]`, and `[1]` when the tip is above 0 | `GET block-height/0` and `/1` | The two hashes are those of the network Licash knows ([01-primitives.md](01-primitives.md)): Bitcoin, regtest, signet or Mutinynet. Any other chain is refused. |
| A checkpoint's headers | Headers of 11 blocks to a height, and the first of its retarget period | The same | Each header names the one before as previous block. The rules of the checkpoint are [11-statement.md](11-statement.md)'s. |
| A fee rate | `estimatesmartfee [blocks]`, field `feerate` (BTC per 1000 vB) | `GET fee-estimates`, or `GET v1/fees/recommended` on a 404 (mempool's backend) | An estimate above 1,000 sat/vB is refused. None for a rate that is not a positive number. Of an Esplora's table of targets (blocks) to rates (sat/vB), the rate of the largest target not above the one asked for, else of the smallest target. |
| Unspent outputs of an address | `scantxoutset ["start", [{"desc":"addr({address})"}]]` | `GET address/{address}/utxo` | Confirmed outputs only (Esplora: those with a `status.block_height`). |

The web wallet (an Esplora only) also reads `GET blocks/{height}` (the listing of the 10 blocks from there down, with each block's `id` and `height`, taken as the Esplora gives them) for the hashes of blocks, `GET block/{hash}/header` for a block's time, and `GET address/{address}/txs/mempool` and `GET tx/{txid}/raw` for the transactions waiting at an address, which are hints (a transaction is kept only if its id is the one listed).

- An answer that is larger than a limit is refused as soon as it is known to be (the reference: 64 KiB for a short answer, 4,000,000 bytes for a block, 128 MiB for anything else; the web wallet: 1 MiB for a short answer).
- **Reference default:** the reference's chain client (`apps/chain-client`) asks an Esplora again after a GET it answers with 429 or 503 (but for the fee and presence reads), after the wait it names in `Retry-After` as a number of seconds, else after 1 second doubling to 30, for 120 seconds at most. Its POSTs are not repeated.
- mempool's backend serves fewer transactions in a block's page than asked for, and for some inputs of a transaction a null `prevout`. The reference then asks for each such wanted transaction alone with `GET tx/{txid}`, and refuses it if that gives a null `prevout` too.
- A node, unlike an Esplora, serves a block's spends only from a version that has `getblock` verbosity 3, and `scantxoutset` scans its whole set of outputs.

## Depths and reorganizations

**Reference:** `apps/hub/src/lib.rs` (`IMMUTABLE_DEPTH`), `crates/licash-api/src/lib.rs` (`MAX_TWEAK_BLOCKS`), `crates/licash-blockdn/src/lib.rs`, `crates/licash-wallet/src/silent.rs` (`KEEP_BLOCKS`, `FALLBACK_GAP`), `crates/licash-onchain/src/silent.rs` (`K_MAX`)

The depths and sizes this chapter relies on, in blocks unless marked:

| Value | What it is | Owner |
| --- | --- | --- |
| 144 | Most blocks of one tweaks request. | [The route](#the-route). |
| 144 | Depth below the newest indexed block below which a tweaks range is answered immutable. | [Caching](#caching). |
| 288 | Blocks a wallet remembers to find a reorganization. | [Reorganizations](#reorganizations). |
| 6 | Depth from which a filter of a file is kept (`REORG_SAFE`). | [Block filters and headers from block-dn](#block-filters-and-headers-from-block-dn). |
| 100 | Depth from which filters are read by file (`FILE_FROM`). | The same. |
| 2,000 | Headers asked in one request (`RUN`), and the default filters of a file. | The same. |
| 100,000 | Headers of a file. | The same. |
| 20 | Fallback indexes watched past the highest handed out. | [Fallback outputs](#fallback-outputs). |
| 2323 | Most outputs to one receiver in one transaction (`K_MAX`). | [Finding the outputs on chain](#finding-the-outputs-on-chain). |

The depths of locks, of the contract, of recovery and of the statement are in the chapters that own them: the lock depths in the info's `locks` ([04-hub-api.md](04-hub-api.md#the-info-document), [06-locks.md](06-locks.md)), the contract's windows in [07-contract.md](07-contract.md) and [10-recovery.md](10-recovery.md), and the header chain in [11-statement.md](11-statement.md).

## Broadcasting

**Reference:** `apps/chain-client/src/lib.rs` (`broadcast`, `broadcast_package`, `submit_package`, `holds`), `apps/web/core/src/esplora.rs` (`broadcast`), `crates/licash-onchain/src/lib.rs` (`already_had`), `crates/licash-wallet/src/silent.rs` (`record_silent`)

| Source | Single transaction | Package of a parent and its child, child last |
| --- | --- | --- |
| Bitcoin Core | `sendrawtransaction [hex]` | `submitpackage [[hex, ...]]` (Bitcoin Core 28 or later) |
| Esplora | `POST {base}/tx` with `Content-Type: text/plain` and the transaction in hexadecimal as the body (mempool's backend reads nothing else) | `POST {base}/txs/package` with a JSON array of hexadecimal transactions |

- A refusal that says the source has the transaction already is a success. The reference reads a refusal as that when its text, with backslashes removed, contains `txn-already-known`, `txn-already-in-mempool`, `already in the mempool`, `already in block chain`, `already in utxo set` or `already known`, or carries the code -27 (`"code":-27` followed by `,` or `}` once white space is removed, or ending with `(-27)`). Any other refusal is an error. An Esplora's answer to a POST counts as success on any 2xx status.
- The answer's text is not read for the transaction id: the reference returns the id it computes itself.
- The phone's light client hands the transaction to Bitcoin peers (`ChainSource`); no call or request is specified for it.
- A package is a success only when the answer says `package_msg` is `success`. When the source takes no package or refuses it, the reference broadcasts each transaction in turn, parent first, and the first refusal that is not "had already" is the error.

A broadcast whose outcome is not known (no answer, a timeout, or a refusal that is not a clear one) is ambiguous: the source may have relayed the transaction. A wallet MAY repeat the broadcast of the same bytes: a source that has the transaction answers "had already", which is a success. A wallet can ask whether a source holds a transaction ([Reads](#reads), `getmempoolentry` or `GET tx/{txid}`). The reference wallet keeps its own spends of silent payment coins until a scan sees them in a block: when a scanned block spends one of the coins by another transaction, the wallet gives its own spend up and its other coins are free again.
