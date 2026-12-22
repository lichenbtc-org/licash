# Swaps on Bitcoin

This chapter specifies how a swap provider moves value between notes and coins on Bitcoin: a payout (a chain swap, notes in and a coin out to a Bitcoin payee) and a deposit (a coin in and notes out). It gives the scripts and addresses of the coins byte for byte, the routes, the claims signed together by the key path, the sweeps, the timing, and payouts to silent payment addresses. A reader needs [01-primitives.md](01-primitives.md), the locks of [06-locks.md](06-locks.md), and the provider's info document, fees and problems in [12-swaps.md](12-swaps.md) (its sections "The info document", "Fees", "Swaps paid by several locks" and "Giving up a lock"), and reads the hub's block tweaks in [18-chain-data.md](18-chain-data.md). Test vectors for this chapter are in [vectors/13-swaps-onchain.json](vectors/13-swaps-onchain.json), in the format of [vectors/README.md](vectors/README.md).

Conventions of this chapter: $`\mathrm{TH340}(\mathit{tag}, m_1, \ldots, m_k)`$ is the tagged hash of BIP340 defined in [01-primitives.md](01-primitives.md) (Hashes); every tag named below is hashed so. $`\mathrm{lift}(k)`$ is the point $`\texttt{0x02} \mathbin{\Vert} k`$ of an x-only key $`k`$ (the even $`y`$). $`\mathrm{even}(s)`$ is the secret scalar $`s`$, negated if the $`y`$ of $`sG`$ is odd. `sat` is a whole satoshi; amounts of this chapter that are in satoshis are JSON integers, and `hash` is $`\mathrm{SHA256}(\mathit{preimage})`$ of a 32-byte preimage (the lock hash of [06-locks.md](06-locks.md)).

## Overview

**Reference:** `crates/licash-api/src/swaps.rs` (`ChainRequest`, `ChainSwap`, `DepositRequest`, `Deposits`, `Chain`), `crates/licash-swaps/src/payouts.rs` (`Provider::take_payout`), `crates/licash-swaps/src/deposits.rs` (`Provider::deposit`, `Provider::deposit_funded`), `crates/licash-wallet/src/payouts.rs`, `crates/licash-wallet/src/deposits_via.rs`

The original routes use one hash $`H = \mathrm{SHA256}(\mathit{preimage})`$ that the client draws. The coin on Bitcoin and the lock at the hub are under the same $`H`$, and whoever learns the preimage from the other leg can settle the leg it is owed. A swap provider that pays out or takes deposits names the terms `chain` or `deposits` in its info document ([12-swaps.md](12-swaps.md)) and advertises `cosign` ([Cosigned claims](#cosigned-claims)). Providers supporting [point-locked coins](#point-locked-coins) also advertise `ptlc-v1`. Neither route accepts transaction locks.

## Point-locked coins

The client uses only Bitcoin. Each provider needs the usual coverage for its own notes and point locks at the chosen hub. The following example omits fees. A, B and C fund their own payouts. Only the middle diagram represents Licash transfers.

```text
1. Bitcoin deposit
   User 1 BTC -> deposit -> ingress provider

2. Off-chain settlement
                     +-> 0.23 BTC -> A
   Ingress provider -+-> 0.46 BTC -> B
                     +-> 0.31 BTC -> C

3. Independent Bitcoin payouts
   A -> payout A -> user UTXO 1
   B -> payout B -> user UTXO 2
   C -> payout C -> user UTXO 3
```

### Confidential splits (`private-ptlc-v1`)

Use this protocol for new splits. The example shows what the client knows. Ingress sees the total and the number of masked notes. The hub certifies a single point lock. Each payout provider recognizes its own notes. All participants in the lock can recognize the shared proposal ID and point. Public liquidity changes, timing, fee estimates, network metadata, collusion and matching combinations of Bitcoin amounts can still link payments. A single recipient's total follows from the deposit total.

1. Require `private-ptlc-v1` at ingress and every payout provider, with the same hub and a mutually supported keyset. Choose independent operators. Draw a fresh nonzero scalar `s`, its compressed point `P = sG`, a separate fresh refund key and a fresh proposal ephemeral key. Use `licash_api::swaps::private::Client::from_offers` with the desired Bitcoin values. Keep `s`, refund and claim keys, `Client::secret()`, the plan inputs, fees and deposit ID locally for recovery. Never send the payment list to ingress or fall back to tickets when a feature is missing.
2. POST `Client::plan()` to `/v1/swaps/private/deposit`. Its `amount` is the total in sat including payout fees rounded up per provider. The client derives three to eight masked payment outputs for one to eight distinct providers. For fewer than three recipients it subdivides the largest payment until it has three notes. Point locks with three or more payment outputs require authorization at the provider, including on the first request. The client signs the deposit ID with the ephemeral key. The ID is the BIP340 tagged hash `licash/swaps/private/deposit/v1` of the hub address, point, x-only refund key, blocks (u32), amount (u64), ephemeral public key, keyset ID and ordered output encodings, concatenated with integers big endian. Never reuse an ephemeral key.
3. Check `Depositing` and the Bitcoin script, amount, fee and deadline locally before funding. Report `Funding` at `/v1/swaps/deposit/{hash}` using the deposit ID. Sign the provider sweep at `/v1/swaps/ptlc/deposit/{hash}` as below. Ingress stores the encrypted signature. **Reference default:** if fees rose since the quote, the provider signs a sweep that costs more than the deposit's fee while the rate is at most twice the one it recorded at the quote and the sweep could still pay for a child of its own weight. Past that, or for a deposit quoted before rates were recorded, it answers `declined` with "deposit fees do not cover the sweep": ask again once fees fall. POST an empty body to `/v1/swaps/private/deposit/{hash}/challenge`. Ingress separates change with a wallet self-payment when needed. It constructs one exact input, the client's masked payments and one refund to itself, and returns `body` (proposal commitment bytes), `d` (the shown input commitment) and `rho` (its fresh blinding). This discloses only the already agreed total plus the public lock fee to the client.
4. Check the proposal including its terms, point, expiry and outputs. POST `Client::prove()` to `/v1/swaps/private/deposit/{hash}/prove`. The body is `{"lock": hex(32), "ranges": [hex(6289)], "balance": {"e": hex(32), "s_a": hex(32), "s_b": hex(32)}}`, with no other field: `lock` is the proposal ID, `ranges` has the [range proof](03-note-proofs.md#json-forms) of each payment output in order, and `balance` is the balance proof of the payment branch. Ingress verifies the payment range proofs and balance proof, adds its own refund proofs and records the signed request before submission. A spent input requires a new challenge. Verify that `ReceiveStatus` is `locked` for that same ID before requesting any payout. Poll `/v1/swaps/deposit/{hash}` or retry after interruption.
5. At times chosen locally, POST to each provider's `/v1/swaps/private/payout` with `Client::authorize()` wrapping a `ChainRequest` for the shared lock, a fresh claim key and that provider's payout value. POST to `/v1/swaps/private/payout/{id}/status` with `request` set to JSON `null`, and `/v1/swaps/private/payout/{id}/sign` with each `PtlcSign` as `request`. Every body carries a hex `key` equal to the tagged hash `licash/swaps/private/payout/v1` of the receipt shared secret followed by the lock ID. This is a bearer capability. Send it only to that provider over authenticated confidential transport. Keep it out of URLs and logs. A provider stores a verifier with its payout and checks access before returning any saved signing result. A request about the lock without the capability, on any route, is answered as by a provider that never saw the lock, whether the payout was taken or not.
6. Verify all funding outpoints, unspent status, depth, values, scripts, timeouts, claim fees, destinations and completed signatures independently. Save **all** signed claims before broadcasting **any** of them. The first claim lets a provider recover `s`, which settles every payment output and enables ingress to sweep the entire deposit. Claim promptly with room for every confirmation before the earliest refund. If any leg is missing, withhold all claims and recover the Bitcoin deposit after timeout. Ingress recovers one aggregate Licash refund after expiry and depth. The client needs no Licash recovery contract.

**Reference** `crates/licash-swaps/tests/ptlc_payouts/confidential.rs` exercises the full exchange against the in-process chain.

### Existing ticket deposits (`ptlc-v1`)

The HTTP service only repeats quotes for existing ticket deposits. Earlier clients chose a fresh nonzero scalar `s` and compressed point `P = sG`. Keep the deposit ID and tickets private. Anyone with the ID can request the tickets while the split is locked. Ingress knows the payment list in this version.

1. POST `/v1/swaps/ptlc/deposit` with `hub`, `point` (P), `refund` (x-only), `blocks` (requested lock window), and `payments` (one to eight objects containing a payout provider's `address` and `amount` in sat including its fees). The deposit amount is their sum. Its ID is the BIP340 tagged hash of P with tag `licash/swaps/point/v1`. Verify the returned `Depositing` terms, fund the coin, and report it through the ordinary `/v1/swaps/deposit/{hash}` funding route using this ID.
2. Sign the provider's proposed sweep at `/v1/swaps/ptlc/deposit/{hash}`. The provider saves the encrypted signature, then creates independent point locks under `P_i = P + d_i G` for random nonzero offsets `d_i`. GET the same route for `expiry` and the complete ordered `tickets` array of `lock` and `offset`. Keep the offsets local. Each payout scalar is `s + d_i` modulo the group order.
3. At a time chosen locally, POST `/v1/swaps/ptlc/payout` to each payout provider with `from`, `lock`, `claim` and `value` as in `ChainRequest`. The lock must still cover the provider's margin, confirmation depth and claim time. The request names one lock and an explicit claim key. Check `ChainSwap` and follow the ordinary payout status route. Sign the claim at `/v1/swaps/ptlc/payout/{id}`.
4. Before broadcasting **any** claim, independently verify every funding outpoint, unspent status, depth, amount, script, timeout, destination, fee and completed signature. Save all the signed claims. Allow ample time for confirmation before the earliest refund. If a leg is missing, withhold every claim and recover the deposit after its timeout. Once any claim is released, its provider can learn the leg scalar and claim its notes. The ingress provider subtracts that offset and can sweep the whole deposit. A client who misses another deadline can lose that payout. Prefer staggering requests and claiming promptly.

Both coins use the sized `Htlc` tree with 32 zero hash bytes and distinct keys. The successful spend uses the tweaked aggregate key and SIGHASH_DEFAULT. The refund leaf remains available. The client signs as refund key holder on deposits and claim key holder on payouts. Each side generates a fresh single-use MuSig2 nonce. Byte fields use hex. POST `{"step":"start"}` for deposits or `{"step":"start","tx":"<unsigned claim>"}` for payouts. The `offer` gives a session token, unsigned transaction and 66-byte provider nonce. Verify the transaction locally and POST `{"step":"finish","session":"...","nonce":"...","partial":"..."}` with the client's public nonce and 32-byte adaptor partial. `signed` returns the transaction and, on payouts only, its 65-byte encrypted signature. Restart an interrupted signing session with fresh nonces. Completed retries return the saved transaction. The provider can accelerate a fixed sweep by spending its output in a higher-fee child. See `licash_onchain::ptlc` and `crates/licash-swaps/tests/payouts.rs`.

## Hash-locked coins

### Payout (notes to Bitcoin)

```text
client (wallet)                         provider                         Bitcoin
       | draw preimage, claim key c         |                               |
       | lock (value + fee) to provider     |                               |
       | at hub `from` under H              |                               |
       |===================================>| (hub certifies the lock)      |
       | POST /v1/swaps/chain               |                               |
       | {from, lock, claim=X_c, value}     |                               |
       |===================================>| check lock, draw refund key r |
       | ChainSwap                          |                               |
       | (accepted, X_r, timeout)           |                               |
       |<===================================|                               |
       |                                    | fund coin:                    |
       |                                    | Htlc(H, X_c, X_r, T)          |
       |                                    |==============================>| in a block
       | repeat POST until `funding` is set |                               |
       |<== ChainSwap (locked, funding) ====|                               |
       | check coin in a block,             |                               |
       | depth, script                      |                               |
       | claim coin: pays payee `amount`,   |                               |
       | witness shows preimage             |                               |
       |====================================+==============================>| in a block
       |                                    | reads preimage, claims        |
       |                                    | the lock at the hub           |
       |                                    | (paid, then done)             |
```

What each party can lose if the other stops:

| Step | If the other stops | Loss |
| --- | --- | --- |
| Client has locked, provider funds nothing | The lock expires and the hub refunds it. The preimage was never revealed, so the provider cannot claim it. | The client's notes are locked until the lock expires. |
| Coin funded, client never claims | The provider takes the coin back by the refund leaf once the coin's timeout height has passed. The lock expires and is refunded to the client. | The provider pays the miners of the coin and of its refund and holds the coin until the timeout. The client loses nothing. |
| Client claims, provider never claims the lock | The claim shows the preimage. The lock is refunded to the client when it expires unclaimed. | The client has paid its payee and keeps its notes. The provider loses the coin's value. The timeout is set before the lock expires so that a provider that watches the chain is never in this case. |
| Cosigning (the client sends the preimage first) | The provider may claim the lock at once, but it cannot take the coin before its timeout, and the client's claim by the script leaf stays valid. | None, if the client's claim confirms before the timeout. |

### Deposit (Bitcoin to notes)

```text
    wallet                              provider                         Bitcoin
       | draw preimage, refund key r        |                               |
       | POST /v1/swaps/deposit             |                               |
       | {hub, address, amount, hash,       |                               |
       | refund=X_r}                        |                               |
       |===================================>| record, draw claim key c      |
       | Depositing {address, amount,       |                               |
       | claim=X_c, timeout, fund_by}       |                               |
       |<===================================|                               |
       | check the address is               |                               |
       | Htlc(H, X_c, X_r, timeout)         |                               |
       | pay exactly `amount`               |                               |
       | to the address                     |                               |
       |====================================+==============================>| in a block
       |                                    |                               | by fund_by
       | wait `depth` confirmations         |                               |
       | POST /v1/swaps/deposit/{hash}      |                               |
       | {txid, vout, height}               |                               |
       |===================================>| check the coin in the block   |
       |                                    | lock `amount` notes to        |
       |                                    | the wallet at the hub under H |
       |<== ReceiveStatus (locked, lock) ===|                               |
       | claim the lock with the preimage   |                               |
       | (the hub shows it to the provider) |                               |
       | POST .../cosign, POST .../sweep    |                               |
       | (cooperative close, optional)      |                               |
       |                                    | claims the coin (key path)    |
       |                                    | or by the script leaf         |
       |                                    |==============================>| in a block
       |                                    |                               | before timeout
```

| Step | If the other stops | Loss |
| --- | --- | --- |
| Wallet has not told the provider | The provider locks nothing. The wallet refunds the coin after the timeout. | The wallet's coin is out of its hands until the timeout, and it pays the refund's miners. |
| Provider told but never locks (or cancels) | The wallet refunds the coin after the timeout. | As above. |
| Lock made, wallet never claims it | The lock is refunded to the provider when it expires. The wallet refunds the coin after the timeout. | The wallet pays the refund's miners. |
| Wallet claimed the notes, provider never claims the coin | The wallet could take the coin back after the timeout. An honest wallet MUST NOT, once its notes were received. | The provider loses the coin. The provider claims it `sweep` blocks before the timeout so that this does not happen. |

## The coins

**Reference:** `crates/licash-onchain/src/deposit.rs` (`Htlc`, `Htlc::claim_script`, `Htlc::refund_script`, `Htlc::spend_info`, `Htlc::address`, `Htlc::claim_tx`, `Htlc::refund_tx`, `Htlc::key_claim_exact`, `Htlc::claimed_by`, `Htlc::spent_by_key`), `crates/licash-onchain/src/key_agg.rs` (`key_agg`), `crates/licash-onchain/src/lib.rs` (`network`)

Payouts and deposits use one construction, a taproot output (BIP341) of two script leaves, called an `Htlc`. Its terms are:

| Term | Size | Meaning |
| --- | --- | --- |
| `hash` | 32 | $`\mathrm{SHA256}(\mathit{preimage})`$. |
| `claim` | 32 | The x-only key $`X_c`$ that claims. In a payout it is the client's key. In a deposit it is the provider's key. |
| `refund` | 32 | The x-only key $`X_r`$ that takes the coin back. In a payout it is the provider's key. In a deposit it is the wallet's key. |
| `timeout` | u32 | A block height below 500,000,000. The refund confirms in block $`\mathit{timeout} + 1`$ at the earliest. |
| `sized` | flag | Whether the claim leaf checks the preimage's size. A payout's coin is sized. A deposit's coin is not. |

### Claim leaf

| Order | Bytes | Meaning |
| --- | --- | --- |
| 1 (sized only) | `0x82 0x01 0x20 0x88` | `OP_SIZE`, a push of the one byte `0x20` (32), `OP_EQUALVERIFY`. |
| 2 | `0xa8` | `OP_SHA256`. |
| 3 | $`\texttt{0x20} \mathbin{\Vert} \mathit{hash}`$ | A 32-byte push of `hash`. |
| 4 | `0x88` | `OP_EQUALVERIFY`. |
| 5 | $`\texttt{0x20} \mathbin{\Vert} \mathit{claim}`$ | A 32-byte push of the x-only claim key. |
| 6 | `0xac` | `OP_CHECKSIG`. |

The unsized leaf is 69 bytes (1 + 33 + 1 + 33 + 1). The sized leaf is 73 bytes (the four bytes of row 1 first).

### Refund leaf

| Order | Bytes | Meaning |
| --- | --- | --- |
| 1 | $`\mathrm{push}(\mathit{timeout})`$ | The minimal script number push of `timeout`: `OP_0` (`0x00`) for 0, `OP_1` to `OP_16` (`0x51` to `0x60`) for 1 to 16, else a length byte and the little-endian bytes of `timeout` with the least length, one `0x00` byte appended when the top bit of the last byte is set (1 to 4 bytes; a height from 32,768 to 8,388,607 takes 3, one from 8,388,608 to 499,999,999 takes 4). |
| 2 | `0xb1` | `OP_CHECKLOCKTIMEVERIFY`. |
| 3 | `0x75` | `OP_DROP`. |
| 4 | $`\texttt{0x20} \mathbin{\Vert} \mathit{refund}`$ | A 32-byte push of the x-only refund key. |
| 5 | `0xac` | `OP_CHECKSIG`. |

### Internal key

The internal key is the x-only key of the BIP327 `KeyAgg` of two keys in this order: $`\mathrm{lift}(\mathit{claim})`$, then $`\mathrm{lift}(\mathit{refund})`$. The keys are not sorted (BIP327's `KeySort` is not applied) and the order is the same for every coin. Neither party holds its secret whole. A spend of the coin by either leaf counts as an input of silent payments (BIP352), which payouts to silent payment addresses rely on, and the same aggregate is the key of the cosigned key path.

| Value | Definition |
| --- | --- |
| $`L`$ | $`\mathrm{TH340}(\texttt{"KeyAgg list"}, \mathrm{lift}(\mathit{claim}) \mathbin{\Vert} \mathrm{lift}(\mathit{refund}))`$, 66 bytes hashed. |
| Coefficient of `claim` | $`a_c = \mathrm{reduce}(\mathrm{TH340}(\texttt{"KeyAgg coefficient"}, L \mathbin{\Vert} \mathrm{lift}(\mathit{claim})))`$, where $`\mathrm{reduce}`$ reads the 32 bytes as a big-endian integer and subtracts $`n`$ once if it is at least $`n`$. |
| Coefficient of `refund` | $`a_r = 1`$, because it is the first key that differs from the first key of the list (BIP327's second key shortcut). If the two keys were equal, neither would be the second key, and both would take a hashed coefficient. |
| $`P`$ | $`a_c \cdot \mathrm{lift}(\mathit{claim}) + a_r \cdot \mathrm{lift}(\mathit{refund})`$. A reader refuses a result that is the identity. $`P`$ may have an odd $`y`$. |
| Internal key | The x coordinate of $`P`$, 32 bytes (the key BIP341 then reads as the point of even $`y`$). $`g_P`$ is $`-1`$ if $`P`$ has an odd $`y`$ and $`+1`$ otherwise. |

### Tree, output key and address

| Value | Definition |
| --- | --- |
| Leaf version | `0xc0` (tapscript) for both leaves. |
| Leaf hash | $`\mathrm{TH340}(\texttt{"TapLeaf"}, \texttt{0xc0} \mathbin{\Vert} \mathrm{compact\_size}(\mathrm{len}(\mathit{script})) \mathbin{\Vert} \mathit{script})`$, for each leaf. |
| Tree | Both leaves at depth 1. The root is $`\mathrm{TH340}(\texttt{"TapBranch"}, \min(h_c, h_r) \mathbin{\Vert} \max(h_c, h_r))`$, the two leaf hashes sorted as byte strings. |
| Tweak | $`t = \mathrm{TH340}(\texttt{"TapTweak"}, \mathit{internal\_key} \mathbin{\Vert} \mathit{root})`$, read as a scalar. |
| Output key | The x-only key of $`\mathrm{lift}(\mathit{internal\_key}) + tG`$, which is $`g_P \cdot P + tG`$. Its $`y`$ parity $`q`$ is 0 for even, 1 for odd. |
| Script of the output | $`\texttt{0x51 0x20} \mathbin{\Vert} \mathit{output\_key}`$, 34 bytes. |
| Address | The witness version 1 address (bech32m, BIP350) of the output key: human-readable part `bc` on mainnet, `bcrt` on regtest, `tb` on signet and Mutinynet ([01-primitives.md](01-primitives.md#networks), Networks). |

### Spending paths

| Path | Witness, in stack order from the bottom | When |
| --- | --- | --- |
| Claim leaf | `sig(64)`, `preimage(32)`, `claim_leaf_script`, `control` (four items) | Any time. The input has nLockTime 0 and sequence `0xfffffffd`. |
| Refund leaf | `sig(64)`, `refund_leaf_script`, `control` (three items) | The transaction has nLockTime `timeout`, sequence `0xfffffffd`, and so confirms in a block above `timeout`. |
| Key path | `sig(64)` (one item) | Any time, signed by both keys together ([Cosigned claims](#cosigned-claims)). |

- Every signature is a BIP340 signature with the default sighash type (64 bytes, no sighash byte). The leaf paths sign the BIP341 script path sighash of that leaf (leaf version `0xc0`). The key path signs the BIP341 key path sighash and verifies under the output key.
- The control block is 65 bytes: one byte $`\texttt{0xc0} \mathbin{\mathrm{OR}} q`$, the internal key (32), then the hash of the other leaf (32).
- Every spend of the reference has version 2, one input, one output, and an empty script signature.
- A claim by the leaf path signs with the key `claim` ($`\mathrm{even}`$ of its secret), a refund with `refund`.

## Paying out to Bitcoin

**Reference:** `crates/licash-api/src/swaps.rs` (`ChainRequest`, `ChainSwap`, `Share`, `State`), `apps/swaps/src/lib.rs` (`take_payout`, `payout_state`), `crates/licash-swaps/src/payouts.rs` (`take_payout`, `payout_again`, `follow_payouts`, `watch_coin`, `refund`), `crates/licash-wallet/src/payouts.rs` (`Terms::quote`, `ask_payout`, `claim_payout`, `remake_claim`, `claim_budget`)

### The client's lock

The client locks, at a hub `from` that the provider swaps at, a hash lock under $`H`$ that pays the provider's address (the `address` of its info document) the coin's value and the provider's fee, which is `chain.pays(value)` as [12-swaps.md](12-swaps.md#fees) "Fees" defines it: the value, the provider's `fee` on it and `miner`, in msat. The lock may be paid by several locks at several hubs under the one hash ([12-swaps.md](12-swaps.md#swaps-paid-by-several-locks) "Swaps paid by several locks"): then `parts` of the request lists the others, and the coin's timeout counts the soonest expiry of all of them. A lock that is a transaction lock is refused. A client MUST lock under a hash of a preimage, never under a point ([06-locks.md](06-locks.md)): the reference provider does not refuse a point lock, but it then builds the coin under the point's x coordinate taken as the hash, which no preimage matches. A client MUST draw the preimage at random and keep it secret until its claim, and SHOULD draw a fresh claim key $`c`$ for each payout.

The client's lock expiry is its own choice, bounded by what its quote allows. **Reference default:** the lock expires at the latest at the lesser of the latest expiry the hub's terms admit at depth and $`\mathtt{chain.margin} + 72`$ blocks above the hub's height (`PAYOUT_WINDOW`), and the quote is refused unless that expiry less `chain.margin` is at least the hub height plus 24 blocks (twice `CLAIM_ROOM`).

### POST /v1/swaps/chain

The body is a `ChainRequest`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `from` | hub address ([02-notes.md](02-notes.md)) | yes | The hub of the first lock. |
| `lock` | `hex(32)` | yes | The id of the client's lock at `from`. It is also the payout's id. |
| `claim` | `hex(32)` | yes | The client's x-only claim key $`X_c`$. |
| `value` | integer (sat) | yes | The value of the coin the provider funds. |
| `scan` | `hex(33)` | no | The payee's scan key blinded, for a silent payment address ([Payouts to silent payment addresses](#payouts-to-silent-payment-addresses)). |
| `parts` | list of `Part` | no | The other locks ([12-swaps.md](12-swaps.md)). Left out when empty. |

The provider's checks, in order. Each failure answers a problem of [04-hub-api.md](04-hub-api.md) with the code in the second column, and nothing is recorded.

| # | Check | Code |
| --- | --- | --- |
| 1 | The body is JSON of this shape; `lock` is 32 bytes of hex; `scan`, if present, is 33 bytes of hex and a valid point; `parts` is well formed ([12-swaps.md](12-swaps.md)). | `invalid` |
| 2 | A payout under this `lock` is recorded already: see "Repeating a request". | (see there) |
| 3 | The provider pays out on Bitcoin now (its `chain` terms are in its info). | `declined` ("no payouts on Bitcoin") |
| 4 | $`\mathtt{chain.min} \le \mathit{value} \le \mathtt{chain.max}`$ as its info says now. | `declined` |
| 5 | `claim` is 32 bytes of hex and the x-only encoding of a point. | `invalid` |
| 6 | `from` is a hub the provider swaps at, and so is each part's hub. | `declined` |
| 7 | The lock, read from its hub, is a hash lock that pays the provider, is not settled, shows no preimage, and was not given up by the provider ([12-swaps.md](12-swaps.md#giving-up-a-lock) "Giving up a lock"). A hub's refusal, a lock that pays nothing and a point lock answer `declined` (a point lock is paid by a scalar, which the preimage shown on Bitcoin is not, [12-swaps.md](12-swaps.md#what-the-provider-checks-of-an-invoice)); a transaction lock answers `invalid`. | `declined`, `invalid` |
| 8 | The locks together pay at least `chain.pays(value)` msat. | `declined` |
| 9 | $`\mathit{timeout} = \mathit{soonest\_expiry} - \mathtt{chain.margin}`$, where $`\mathit{soonest\_expiry}`$ is the least expiry of the locks, is a height below 500,000,000 and at least the tip (the greater of the chain's tip and the hubs' heights) plus the confirmations a client waits for (`payout_depth`) plus 18 blocks. | `declined` |
| 10 | The provider's operator limits and its fee estimate allow it (see the paragraph below the table). | `declined` |
| 11 | The hash $`H`$ is not under another swap, receipt or deposit of the provider, the provider holds enough on chain, and it is within its operator limits. | `declined` |

**Reference default** (checks 10 and 11, which a client sees only as `declined` or `unavailable`): payouts under way at once are bounded; payouts from one hub refunded in the last day (no-shows) are bounded; a coin may be timed out at most a number of blocks past the tip; `value` must be at least an operator's multiple of what a coin and its refund cost at the current rate for about 320 vbytes (`NO_SHOW_VSIZE`); and on mainnet a payout is declined when the chain gives no fee estimate. The `min` and `max` of `chain` in the info are already adjusted by these limits.

The provider then records the payout, draws a random refund key $`r`$, funds the coin from its own coins (the output `Htlc{hash: H, claim: X_c, refund: X_r, timeout, sized: true}` of exactly `value` sat), broadcasts it, and answers a `ChainSwap`. If it cannot pay the coin the record is `failed` and the answer says so with a `reason` (a 200 answer, not a problem).

The answer is a `ChainSwap`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `id` | `hex(32)` | yes | The lock's id. A client MUST refuse an answer with another id. |
| `state` | string | yes | One of `accepted`, `locked`, `paid`, `done`, `refunded`, `failed`. A reader treats any other as the payout under way. |
| `value` | integer (sat) | yes | The coin's value. |
| `refund` | `hex(32)` | yes | The provider's x-only refund key $`X_r`$. |
| `timeout` | integer | yes | The coin's timeout height. |
| `funding` | object | no | `{txid: string, vout: u32, height: u32}`: the coin, once the provider saw it confirmed. `txid` is the usual text of a Bitcoin transaction id. |
| `txid` | string | no | The coin's transaction once broadcast, confirmed or not. |
| `reason` | string | no | Why the payout failed. |
| `share` | object | no | `{point: hex(33), e: hex(32), s: hex(32)}`, the answer to `scan`. Present only in an answer to a POST that asked, never in a GET. |

### States

| `state` | What it means | What the client may conclude |
| --- | --- | --- |
| `accepted` | The payout is recorded. The coin is not confirmed, or not funded yet. | Nothing is claimable. The client repeats the request until `funding` is set. |
| `locked` | The coin is confirmed in the provider's view. | The coin is claimable only after the client's own checks. |
| `paid` | The preimage is known to the provider (from the claim on chain, or told by the client for a cosigned claim). | The provider will not take the coin back and claims the lock. |
| `done` | The provider claimed the lock. The provider also answers `done` for a payout it lost to a client that claimed too late for it to claim the lock. | The payout is over. |
| `refunded` | The provider took the coin back and its refund is `payout_depth` deep. | The client never claimed. Nothing was revealed. The lock is refunded when it expires. |
| `failed` | The provider did not fund a coin, or canceled it. | As `refunded`. |

A client SHOULD treat `refunded` and `failed` as final and stop. It MUST NOT reveal the preimage before it has found a coin that passes the checks below.

### Repeating a request

The same request again (same `lock`) answers where the payout stands, with a fresh `share` if `scan` is given. It is the same request when the recorded payout is a chain payout, with the same `from` hub, the same `value`, the same `parts` and the same `claim`. Any other request under that `lock` is refused `declined` ("another swap of this lock"). `GET /v1/swaps/chain/{id}` answers the `ChainSwap` of the id (64 hex digits), with no `share`; an unknown id answers `unknown_lock`, a malformed one `invalid`.

### What the client checks before it claims

A client MUST check all of this on its own view of Bitcoin, never on the provider's word:

1. In the answer: the `state` is not `failed` or `refunded`; `value` is at least the value it asked; `refund` is an x-only key; a silent payment payout also has a `share` that verifies ([Payouts to silent payment addresses](#payouts-to-silent-payment-addresses)); `timeout` is a height below 500,000,000 and not above the soonest expiry of its locks. A `failed` or `refunded` state, a lesser `value`, a missing or false `share` or a bad `timeout` ends the payout for it, nothing revealed; a `refund` that is no key leaves the answer unrecorded and it asks again later. The terms of the first answer stand: a later answer with other terms is ignored.
2. It builds the `Htlc` of $`H`$, its own `claim` key, the answered `refund` and `timeout`, sized, and (for providers older than sized coins) unsized.
3. It finds the transaction `funding.txid` in the block at `funding.height` of its own chain source (the block fetched and checked: it hashes to the source's hash for that height, and its transactions' merkle root is its header's; the work of the header and its place in the chain are not checked here), whose output `funding.vout` pays the script of one of these two coins. If it does not, it waits and does not claim.
4. The output's value is at least $`\mathit{amount} + \mathit{budget}`$ (what it asked the coin to be worth); less, it gives the payout up.
5. The coin has at least `payout_depth` confirmations ($`\mathit{tip} + 1 - \mathit{height}`$). **Reference default:** 2 on mainnet, 1 on the other networks. Fewer, it waits.
6. `timeout` is at least 12 blocks (`CLAIM_ROOM`) above the greater of the tip and the heights its hubs report. Fewer, it gives the payout up.

### The claim

The claim spends the coin by the claim leaf (or by the key path, [Cosigned claims](#cosigned-claims)) with the preimage. It has one output paying the payee's script exactly $`\mathit{amount}`$ sat, the rest of the coin being its fee, with version 2, nLockTime 0 and sequence `0xfffffffd`. The payee's output MUST NOT be dust (at Bitcoin Core's default dust rate, 330 sat for a taproot script). The claim's fee is the client's: **Reference default:** the coin is asked to be worth $`\mathit{amount} + \mathit{budget}`$, with $`\mathit{budget} = \lceil \mathit{vsize} \times \mathit{rate} \times 3 / 1000 \rceil`$, $`\mathit{vsize}`$ the size of a claim of the sized leaf paying that script, and $`\mathit{rate}`$ the greatest of the provider's `chain.rate`, 1,000 and four times the client's own estimate per kilo weight unit (sat per kvB).

The client's claim confirms before the timeout, or the provider takes the coin. **Reference default:** when the claim is in no block and the timeout nears, the client makes it again at a higher fee, paying the payee less: from the rate that its first fee implies, per `deadline::rate` ([Timing](#timing)), the payee's output lowered to $`\max(\mathit{dust}, \min(\mathit{amount}, \mathit{value} - \mathit{fee}))`$, and replaced when the new one pays more fee, a higher rate and at least 1 sat per vbyte of its own size above the old (BIP125). The reference never claims once the timeout is within 12 blocks (`CLAIM_ROOM`) of the tip at the start of the claim.

### How the provider learns the preimage

The provider scans the blocks for a spend of the coin, from the coin's own block (a claim broadcast before the coin confirmed may be mined with it). If the spend has a witness item of 32 bytes that hashes to $`H`$, it takes that as the preimage and claims the lock at its hub (`paid`, then `done`). If the spend is a single 64 or 65 byte witness item (a key path spend, with an annex ignored), it is a cosigned claim: the provider signs only after it has recorded the preimage ([Cosigned claims](#cosigned-claims)), so a key path spend with no preimage known is a payout the provider lost. Any other spend is its own refund.

The provider MUST NOT wait for a claim to be mined: one that waits for a block has shown the preimage (or, of a point, the scalar) already, and a client can keep it out of the blocks, with a child whose fee no refund outbids, until its lock is refunded, and have it mined then. While no block spends the coin, the provider asks its chain source at each round, before it makes a refund and again when one is refused, for the transaction that waits to spend it. If that shows the preimage it is `paid` and claims the lock at once, and makes and broadcasts no refund of the coin after. A source that cannot tell changes nothing else: the blocks are scanned and the refund made as below, and the operator is told of a refund that is refused. A claim the provider's source does not know of, others knowing of it, is seen only once it is mined.

A client MAY also tell the provider the preimage directly with the cosign route. **Reference default:** the provider tells the spends apart by their shape alone: it reads the preimage from any witness item of 32 bytes that hashes to $`H`$, whichever script the witness shows, and takes a spend for a key path one (`Htlc::spent_by_key`) if its witness, less an annex, is one item of 64 or 65 bytes, without verifying that item as a signature. A watcher MAY verify more (the signature, the control block).

### Refunds

When the tip is at least `timeout` and the coin is unspent, the provider takes it back by the refund leaf, to its own address, before the client's lock expires: nLockTime is `timeout`, so the refund confirms in block $`\mathit{timeout} + 1`$ at the earliest. It makes the refund again at a higher fee as the blocks left before the soonest lock's expiry (less 3) run out. It marks the payout `refunded` when the refund is `payout_depth` deep, and keeps watching until the refund is 6 blocks deep (`REORG`): if the refund leaves the chain, the payout returns to `locked`.

A refund broadcast before the provider saw the claim may be mined all the same, once the provider claimed the lock: it then holds both, and owes the client the payout. The provider watches the coin of such a payout until its spend is 6 blocks deep, and tells its operator if that is the refund. A client SHOULD claim with enough blocks left before `timeout` that no refund competes with its claim.

A coin in no block 12 blocks (`CANCEL_LEFT`) before its timeout is canceled by the provider: it spends the coin's own inputs back to itself at a rising rate, so that the coin can never confirm after the client's lock could be claimed. The payout is `failed` once the cancel is `payout_depth` deep. A coin that confirms after all is taken on as ever.

## Cosigned claims

**Reference:** `crates/licash-onchain/src/cosign.rs` (`start`, `sign_last`, `Started::finish`, `Htlc::key_sighash`, `Htlc::with_key_signature`), `crates/licash-onchain/src/key_agg.rs`, `crates/licash-api/src/lib.rs` (`FEATURE_COSIGN`, `CosignStart`, `CosignPart`, `CosignOffer`, `Cosigned`), `crates/licash-api/src/swaps.rs` (`PayoutCosign`, `CHAIN_SWAP_COSIGN`, `DEPOSIT_COSIGN`, `DEPOSIT_SWEEP`), `crates/licash-swaps/src/payouts.rs` (`cosign_payout`), `crates/licash-swaps/src/deposits.rs` (`cosign_deposit`, `deposit_swept`), `crates/licash-wallet/src/payouts.rs` (`cosign_claim`), `crates/licash-wallet/src/deposits.rs` (`cosign_deposit_claim`)

A provider that names the feature `cosign` in the `features` of its info accepts claims by the key path. A client asks for one only of a provider that names it. The claim is then a single signature of the output key on Bitcoin, which shows neither script, hash nor preimage, and weighs less.

### Key aggregation and signing

The signature is a MuSig2 signature as specified by BIP327 (the reference uses the `musig2` library, version 0.4.1) with these fixed choices within it: two signers; the keys $`\mathrm{lift}(\mathit{claim})`$, $`\mathrm{lift}(\mathit{refund})`$ in that order, not sorted; the plain `KeyAgg` of [The coins](#internal-key); one x-only tweak applied to the aggregate key, $`t = \mathrm{TH340}(\texttt{"TapTweak"}, x(P) \mathbin{\Vert} \mathit{merkle\_root})`$ of [Tree, output key and address](#tree-output-key-and-address) (so the tweaked key is the output key, and the tweak accumulator and parity are those BIP327 gives an x-only tweak of an aggregate of odd $`y`$); the message the 32-byte BIP341 key path sighash (default type) of the claim, so the challenge is BIP340's $`\mathrm{TH340}(\texttt{"BIP0340/challenge"}, R_x \mathbin{\Vert} \mathit{output\_key} \mathbin{\Vert} \mathit{message})`$; the signature 64 bytes $`R_x \mathbin{\Vert} s`$, which a verifier checks as any BIP340 signature under the output key. Public nonces are 66 bytes, $`R_1 \mathbin{\Vert} R_2`$ as two compressed points; the aggregate nonce is the sum of the two signers' $`R_1`$ and the sum of their $`R_2`$; the nonce coefficient is $`b = \mathrm{reduce}(\mathrm{TH340}(\texttt{"MuSig/noncecoef"}, R_{1,\mathrm{sum}}(33) \mathbin{\Vert} R_{2,\mathrm{sum}}(33) \mathbin{\Vert} \mathit{output\_key}(32) \mathbin{\Vert} \mathit{message}(32)))`$ and the final nonce $`R_{1,\mathrm{sum}} + b \cdot R_{2,\mathrm{sum}}`$ (the generator if that is the identity). A partial signature is a scalar of 32 bytes, big-endian. The aggregate public key MUST equal the output key of the coin's address; a signer refuses to sign otherwise. The reference departs from BIP327 only by these fixed choices (the two keys, their order, the one tweak, the 32-byte message) and by the nonce rules below.

The two signers are the holders of `claim` and `refund`. One signs first and starts with a random nonce, drawn before the claim exists. The other signs last. In the reference, a wallet always starts, and a provider always signs last. The protocol rules:

- A signer MUST use each secret nonce for one signing only. The signer that starts draws a fresh random nonce for each attempt (BIP327's `NonceGen` with the signer's secret key and the aggregate key, from 32 random bytes) and spends it as it signs.
- The signer that signs last MUST derive its secret nonce so that it differs for any other nonce of the starter and any other message, or draw it fresh. **Reference default:** BIP327's deterministic signing without its auxiliary randomness: $`k_i = \mathrm{reduce}(\mathrm{TH340}(\texttt{"MuSig/deterministic/nonce"}, d(32) \mathbin{\Vert} \mathit{theirs}(66) \mathbin{\Vert} \mathit{output\_key}(32) \mathbin{\Vert} \mathrm{BE64}(32) \mathbin{\Vert} \mathit{message}(32) \mathbin{\Vert} [i]))`$ for $`i`$ in $`0, 1`$, where $`d`$ is the signer's secret scalar negated if its x-only key's $`y`$ is odd (the secret of $`\mathrm{lift}`$ of its key), $`\mathit{theirs}`$ the starter's public nonce, $`\mathrm{reduce}`$ as in [The coins](#internal-key), and the public nonce $`k_0 G \mathbin{\Vert} k_1 G`$; a zero scalar is refused. Nothing is kept. No peer observes this derivation.
- Each signer computes the sighash itself of the transaction and the coin, never of a digest it is given. It MUST refuse a transaction that is not a spend of that coin alone (exactly one input, whose previous output is the coin). The prevout used is the coin's script and the value the signer knows for it (a payout: the value of the coin's output; a deposit: `pays`).
- The signer that signs last parses the starter's nonce as two compressed points and checks nothing else of it. The finisher MUST verify the other's partial signature (BIP327 `PartialSigVerify` with the other key, the other's public nonce and the aggregate nonce) before it gives its own, and MUST verify the final signature under the output key before it uses it. The finisher then signs its own part and aggregates (BIP327 `PartialSigAgg`).

### Payout: POST /v1/swaps/chain/{id}/cosign

The client has found the coin ([What the client checks before it claims](#what-the-client-checks-before-it-claims)) and made its claim by the leaf path, recorded it, then asks the provider to sign the same spend by the key path. The claim keeps the same txid whichever witness it has, so the witness the client broadcasts is the signed one. The client SHOULD ask before it broadcasts anything: two claims of the same txid that differ only in their witness do not replace each other once one is out.

The body is a `PayoutCosign`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `preimage` | `hex(32)` | yes | The payout's preimage. |
| `tx` | `hex` | yes | The claim, unsigned, in Bitcoin's consensus serialization with an empty witness (a spend of the coin alone). |
| `nonce` | `hex(66)` | yes | The client's public nonce. |

The provider's checks, in order:

| # | Check | Code |
| --- | --- | --- |
| 1 | `{id}` is 64 hex digits; the body is well formed (`preimage` 32 bytes, `nonce` 66 bytes); `tx` decodes as a transaction. A provider with no chain declines every request here first (`declined`, "no payouts on Bitcoin"). | `invalid` |
| 2 | A payout is recorded under `{id}`. | `unknown_lock` |
| 3 | $`\mathrm{SHA256}(\mathit{preimage})`$ is the coin's hash. | `preimage` |
| 4 | The coin is funded. | `declined` |
| 5 | `tx` spends the coin alone (the sighash can be computed). | `invalid` |
| 6 | The payout is not in hand of another request. | `unavailable` ("ask again") |
| 7 | The payout is `locked` and its coin is not timed out (the chain's tip is below the timeout) and not taken back; or it is `paid`, `done` or lost with this same preimage already (then it signs again). | `declined` |
| 8 | It signs last (the nonce is a pair of points, else `invalid`). | `invalid` |

The provider records the payout as `paid` with the preimage before it signs (so a check 8 that fails leaves it `paid`), so that it never takes the coin back afterward, and it checks nothing of the claim's outputs: told the preimage, it is owed nothing of the coin. Asking again with the same preimage signs again, with the same nonce for the same claim and starter nonce. The answer is a `CosignPart`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `nonce` | `hex(66)` | yes | The provider's public nonce. |
| `partial` | `hex(32)` | yes | The provider's partial signature. |

The client finishes, checks that the signed transaction has the same txid as its claim by the leaf path, and keeps it to broadcast in the place of that claim. If anything fails, the client broadcasts its claim by the leaf path, which shows the preimage anyway. The provider, told the preimage, can claim the client's lock at once, but cannot spend the coin before its timeout.

### Deposit: POST /v1/swaps/deposit/{hash}/cosign and /sweep

The wallet asks only after its notes were received (it has claimed the lock): the coin is the provider's from then on. **Start**, the body is a `CosignStart`, `{nonce: hex(66)}`. The provider's checks, in order:

| # | Check | Code |
| --- | --- | --- |
| 1 | `{hash}` is 64 hex digits; `nonce` is 66 bytes of hex. A provider with no chain declines every request here first (`declined`, "no deposits on Bitcoin"). | `invalid` |
| 2 | The provider takes deposits. | `declined` |
| 3 | A deposit is recorded under `{hash}`. | `unknown_lock` |
| 4 | The deposit is `open`, `locked` or `paid` in the provider's record, not over (`swept`, `canceled` or `lost` answer `declined`). | `declined` |
| 5 | The coin was told of. | `declined` |
| 6 | The coin is not timed out (the tip is below `timeout`). | `declined` |
| 7 | Its claim by the key path, made again at the rate the blocks left call for, would take the place of the claim made before (the replacement rule of [Timing](#fee-rates-against-a-deadline)), or none was made. | `declined` ("its claim is out already") |
| 8 | The sign-last step succeeds. | `invalid` |

The provider builds its own claim: one input (the coin), one output to its own address, the coin's value less the fee, and signs last. It signs for anyone who asks, since the claim pays only the provider. The answer is a `CosignOffer`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `tx` | `hex` | yes | The claim unsigned, with an empty witness. |
| `nonce` | `hex(66)` | yes | The provider's public nonce. |
| `partial` | `hex(32)` | yes | The provider's partial signature. |

The wallet, which signs as the holder of the refund key, MUST sign only a claim of the coin alone, only after its notes were received, and finishes as above. It then hands the signed claim back. **Sweep**, the body is a `Cosigned`, `{tx: hex}`, the consensus bytes of the claim with its witness. The provider answers `{}` once it keeps and broadcasts it. Its checks, in order:

| # | Check | Code |
| --- | --- | --- |
| 1 | `tx` decodes. | `invalid` |
| 2 | The deposit is not in hand of another request. | `unavailable` ("ask again") |
| 3 | As checks 2 to 5 of the start, in that order. | `declined`, `unknown_lock` |
| 4 | The first input's witness is exactly one item of 64 bytes. | `invalid` |
| 5 | The transaction spends the coin alone, and that signature is the output key's signature of its key path sighash. | `invalid` |
| 6 | The transaction has one output, to the address of the provider's own claim. | `invalid` |
| 7 | If it made a claim before, this one takes its place: a higher fee and a higher fee rate than the old, and a fee at least the old fee plus 1 sat per vbyte of the new one. | `declined` |

### When the other side does not answer

If the provider does not name `cosign`, or the cosign route fails, the client's claim by the leaf path stands, and so does the provider's. A wallet's failure to cosign a deposit leaves the provider its claim by the script leaf. **Reference default:** a provider may wait a configured grace for the wallet's cosigned claim before it claims by the script, because a claim by the script already out is not replaced by the lighter claim of the key path at the same rate. The library's grace is zero; the reference provider service sets 30 seconds (`COSIGN_GRACE`), counted from when the deposit was paid on, and does not wait once the blocks left before the timeout are no more than `sweep`.

## Payouts to silent payment addresses

**Reference:** `crates/licash-onchain/src/silent_claim.rs` (`Share`, `blind`, `claim_output`), `crates/licash-onchain/src/silent.rs` (`SpAddress`, `output_of_shared`, `tweak`, `Scanner`, `Keys`), `crates/licash-wallet/src/payouts.rs` (`payout_payee`, `proven_share`, `claim_payout`), `crates/licash-api/src/swaps.rs` (`Share`)

A payout may pay a BIP352 silent payment address: `sp1...` on mainnet and `tsp1...` on the other networks (bech32m, witness version `q`, then the scan key and the spend key as 66 bytes). As BIP352 requires, a reader also reads an address of a version from 1 to 30 with at least 66 bytes of data, taking the first 66 as the two keys, and refuses version 31 and a version 0 of any other length. The coin's claim spends one input and pays one output, which must be the output BIP352 derives for the payee's address from that input. The input's key is the coin's output key $`Q`$, whose secret no one knows whole: the client knows $`x_c`$, the provider $`x_r`$. The output needs only the shared point $`D = q \cdot B_{\mathrm{scan}}`$, which the client computes from its own secret and the provider's share of the scan key, without telling the provider the payee's scan key.

### The share

The client draws a nonzero scalar $`\rho`$ and sends $`B' = B_{\mathrm{scan}} + \rho G`$ in `scan` of the request. The provider answers, in `share`, with $`x_r = \mathrm{even}(\text{refund secret})`$:

| Value | Definition |
| --- | --- |
| $`S'`$ | $`x_r \cdot B'`$, as `share.point`. |
| $`r`$ | A nonzero scalar. **Reference default:** $`r = \mathrm{TH340}(\texttt{"licash/payout-share-nonce"}, x_r(32) \mathbin{\Vert} B'(33))`$ ($`x_r`$ as 32 bytes big-endian), so that the same proof is given each time asked. A hash of 0 or at least $`n`$ is refused (the provider then answers `invalid`). |
| $`R_1`$, $`R_2`$ | $`rG`$, $`r \cdot B'`$. |
| $`e`$ | $`\mathrm{TH340}(\texttt{"licash/payout-share"}, R_1(33) \mathbin{\Vert} R_2(33) \mathbin{\Vert} X_r(32) \mathbin{\Vert} B'(33) \mathbin{\Vert} S'(33))`$ read as a scalar, which MUST be nonzero and below $`n`$. Sent as `share.e`. |
| $`s`$ | $`e \cdot x_r + r`$ mod $`n`$, 32 bytes big-endian, as `share.s`. |

$`X_r`$ is the x-only refund key of the coin, and the points are compressed. The client verifies, with the refund key $`X_r`$ of the answer: $`e`$ and $`s`$ are nonzero scalars below $`n`$; $`R_1 = sG - e \cdot \mathrm{lift}(X_r)`$, $`R_2 = s \cdot B' - e \cdot S'`$; and the tag hash of $`R_1, R_2, X_r, B', S'`$ equals $`e`$. It MUST give the payout up, claiming nothing, if the share is missing or fails. It then unblinds $`S = S' - \rho \cdot \mathrm{lift}(X_r)`$, which is $`x_r \cdot B_{\mathrm{scan}}`$. The provider never learns $`B_{\mathrm{scan}}`$.

### The output

The client computes, with $`a_c`$ the coefficient of `claim` of [The coins](#internal-key), $`x_c = \mathrm{even}(\text{claim secret})`$, $`g_P`$ which is $`-1`$ if the aggregate $`P`$ has an odd $`y`$ and $`+1`$ if even, $`t`$ the tweak and $`g_Q`$ which is $`-1`$ if the output key has odd parity $`q = 1`$ and $`+1`$ otherwise:

```math
D = g_Q \cdot ( g_P \cdot ( a_c \cdot (x_c \cdot B_{\mathrm{scan}}) + S ) + t \cdot B_{\mathrm{scan}} )
```

and then the BIP352 output with input key $`Q = \mathrm{lift}(\mathit{output\_key})`$ and the single outpoint of the coin:

| Value | Definition |
| --- | --- |
| $`\mathit{input\_hash}`$ | $`\mathrm{TH340}(\texttt{"BIP0352/Inputs"}, \mathit{outpoint}(36) \mathbin{\Vert} Q(33))`$ as a scalar that MUST be nonzero and below $`n`$. $`\mathit{outpoint}`$ is the consensus serialization: the txid in internal byte order, then `vout` as little-endian 32 bits. |
| $`t_0`$ | $`\mathrm{TH340}(\texttt{"BIP0352/SharedSecret"}, (\mathit{input\_hash} \cdot D)(33) \mathbin{\Vert} \mathrm{BE32}(0))`$ as a scalar that MUST be nonzero and below $`n`$. |
| Output key | The x-only key of $`B_{\mathrm{spend}} + t_0 \cdot G`$, $`B_{\mathrm{spend}}`$ the spend key of the payee's address (as labeled, if the address is). |
| Output script | $`\texttt{0x51 0x20} \mathbin{\Vert} \mathit{output\_key}`$. The key is used as is, with no taproot tweak. |

The claim has the coin as its only input and this one output, of `amount` sat, with the rest as its fee (it is the same claim as above, with this payee script). It MUST pay the payee no other output. The provider checks none of this.

### What the payee's wallet scans for

The claim is a BIP352 transaction: it has a taproot output, and its one input spends the taproot coin whether by the leaf path or by the key path (a leaf path counts because the internal key is not the BIP341 NUMS point; the input's key is the output key $`Q`$ either way). Its tweak is $`\mathit{input\_hash} \cdot Q`$ for the $`\mathit{input\_hash}`$ above, which the hub serves in its block tweaks. The payee's wallet derives the candidate outputs from that tweak, finds the output and spends it as [18-chain-data.md](18-chain-data.md) ("From a tweak to candidate output scripts", "Finding the outputs on chain") and BIP352 say; the output of a payout is the $`k = 0`$ output of that derivation, for the payee's address without label or with the label of the address used. The wallet that receives on a plain taproot address from a payer that sends no silent payments uses the fallback outputs of [18-chain-data.md](18-chain-data.md) ("Fallback outputs").

## Deposits

**Reference:** `crates/licash-api/src/swaps.rs` (`Deposits`, `DepositRequest`, `DEPOSITS`, `DEPOSIT_STATE`, `FORGOTTEN_AFTER`), `crates/licash-api/src/lib.rs` (`Depositing`, `Funding`, `ReceiveStatus`, `ReceiveState`), `apps/swaps/src/lib.rs` (`take_deposit`, `deposit_state`, `deposit_funded`), `crates/licash-swaps/src/deposits.rs` (`deposit`, `deposit_funded`, `deposit_expiry`, `sweep_deposit`), `crates/licash-wallet/src/deposits_via.rs` (`deposit_through`, `check_terms_via`, `find_deposit_payment`, `advance_deposit_via`), `crates/licash-wallet/src/deposits.rs` (`make_refund`, `deposits_to_refund`)

### The terms in the info

The `deposits` term of the provider's info ([12-swaps.md](12-swaps.md#the-info-document) "The info document") has these fields that this chapter uses: `fee`, `miner` (sat), `min`, `max` (sat), `depth` (confirmations needed before the provider locks), `window` (blocks from the request within which the coin must confirm) and `timeout` (blocks from the request to the coin's timeout, at most). The coin pays $`\mathrm{pays}(\mathit{amount}) = \mathit{amount} + \mathrm{ceil\_sat}(\mathtt{fee.due}(\mathit{amount})) + \mathit{miner}`$ sat, where $`\mathrm{ceil\_sat}`$ is the ceiling of [01-primitives.md](01-primitives.md#whole-satoshis) "Whole satoshis" and $`\mathtt{fee.due}`$ is that of [12-swaps.md](12-swaps.md#fees) "Fees".

### POST /v1/swaps/deposit

The wallet draws a random preimage and a random refund key $`r`$ for each deposit (neither is derived from anything it could lose, so a wallet that loses its file cannot find the deposit again nor take its coin back). The body is a `DepositRequest`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `hub` | hub address | yes | The hub where the provider locks the notes. |
| `address` | wallet address ([02-notes.md](02-notes.md)) | yes | The address the notes are locked to. **Reference default:** a one-time address of the wallet for each deposit. |
| `amount` | integer (sat) | yes | The notes the wallet receives. |
| `hash` | `hex(32)` | yes | $`H`$. |
| `refund` | `hex(32)` | yes | The wallet's x-only refund key $`X_r`$. |

The provider's checks, in order:

| # | Check | Code |
| --- | --- | --- |
| 1 | The provider takes deposits. | `declined` |
| 2 | `hash` and `refund` are 32 bytes of hex, and `refund` is an x-only key. | `invalid` |
| 3 | A deposit under `hash` is recorded: the same hub, address, amount and refund key answer the recorded terms; another answers `declined` ("another deposit under this hash"); one canceled before it was told a coin answers `declined`. | `declined` |
| 4 | $`\mathtt{deposits.min} \le \mathit{amount} \le \mathtt{deposits.max}`$. | `invalid` |
| 5 | `address` is not the address of a hub. | `invalid` |
| 6 | `hub` is a hub the provider swaps at now and locks to. | `declined` |
| 7 | $`\mathit{window} + \mathit{depth} + 12 + \mathit{lead} + \mathit{sweep} + 3 \le \mathtt{deposits.timeout}`$ (the blocks the coin needs, [Timing](#timing)). | `declined` |
| 8 | The provider holds at least `amount` at that hub now. | `declined` |
| 9 | `hash` is not under another swap, donation or receipt of the provider. | `declined` ("a hash taken before") |
| 10 | Deposits under way are below its bound, and those from this source asked and not told a coin are below its bound. | `unavailable` |

The provider draws a random claim key $`c`$, records the deposit and sets $`\mathit{timeout} = \mathit{tip} + \mathit{window} + \mathit{depth} + 12 + \mathit{lead} + \mathit{sweep} + 3`$ and $`\mathit{fund\_by} = \mathit{tip} + \mathit{window}`$, where $`\mathit{tip}`$ is the chain's tip. Asking again with the same body answers the same terms. The answer is a `Depositing`:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `address` | string | yes | The address of the coin, [The coins](#tree-output-key-and-address), for `Htlc{hash, claim: X_c, refund: X_r, timeout, sized: false}`. |
| `amount` | integer (sat) | yes | What the coin must pay exactly: $`\mathrm{pays}(\mathit{amount})`$. It is not the request's `amount`. |
| `claim` | `hex(32)` | yes | The provider's x-only claim key $`X_c`$. |
| `timeout` | integer | yes | The coin's timeout height. |
| `fund_by` | integer | yes | The last block the coin may confirm in. |

### What the wallet checks before it pays

A wallet MUST pay nothing unless all of these hold, on a fresh read of the provider's info and of the hub's height; else it cancels the deposit, having paid nothing:

1. The provider's info has `deposits`, and the hub follows the chain.
2. `claim` is an x-only key.
3. The wallet builds `Htlc{hash: H, claim: X_c, refund: its own X_r, timeout: timeout, sized: false}`; `address` is an address of the wallet's network whose script is the script of that coin, byte for byte ([The coins](#tree-output-key-and-address)).
4. `amount` equals $`\mathrm{pays}(\text{its request's amount})`$ by the info's terms.
5. `timeout` is at most the hub's height plus `deposits.timeout` plus 6 blocks (`TIP_MARGIN`), and $`\mathit{fund\_by} + \mathit{depth} \le \mathit{timeout}`$.
6. A wallet that protects itself by a contract ([07-contract.md](07-contract.md)) also checks that the deposit is protected until $`\mathit{timeout} + \mathit{depth}`$; it cancels the deposit otherwise.

### Telling the provider: POST /v1/swaps/deposit/{hash}

The wallet pays exactly `amount` to `address` in one output, in a block at or below `fund_by`, and waits `depth` confirmations. It finds its payment by looking in the blocks from the hub's height at its request less 6 up to the lower of `fund_by` and the block `depth` deep, for an output paying the address's script exactly `amount` sat. It then tells the provider with a `Funding` body:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `txid` | string | yes | The transaction id of the payment, as Bitcoin writes it. |
| `vout` | u32 | yes | The output. |
| `height` | u32 | yes | The block that confirmed it. |

The provider's checks, in order:

| # | Check | Code |
| --- | --- | --- |
| 1 | The path's hash is 32 bytes of hex; the body is well formed. | `invalid` |
| 2 | The provider takes deposits. | `declined` |
| 3 | The deposit is not in hand of another request. | `unavailable` ("ask again") |
| 4 | A deposit is recorded under `{hash}`. | `declined` |
| 5 | `txid` is a transaction id. | `invalid` |
| 6 | If it was told a coin already: the same coin answers the status; another coin answers `declined`. If it was not told and the deposit is no longer open, it answers the status. | `declined` |
| 7 | $`\mathit{height} \le \mathit{fund\_by}`$. | `declined` |
| 8 | $`\mathit{tip} + 1 \ge \mathit{height} + \mathit{depth}`$: the coin is `depth` deep. | `invalid` |
| 9 | The block at `height` of the provider's own chain source (fetched and checked: it hashes to the source's hash for that height, and its transactions' merkle root is its header's) holds `txid`, whose output `vout` pays the coin's script and exactly $`\mathrm{pays}(\mathit{amount})`$ sat. A failure to read the block answers `unavailable`. | `invalid` |

The wallet reads an `invalid` as "not found where I found it, or not deep enough": it forgets the payment it found and looks again; any other refusal cancels the deposit. Check 4 answers `declined` ("no such deposit") for an unknown hash, while `GET /v1/swaps/deposit/{hash}` answers `unknown_lock` for it ("no deposit under this hash"). The answer is a `ReceiveStatus`, which `GET /v1/swaps/deposit/{hash}` also answers:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `state` | string | yes | `open`, `locked`, `settled` or `canceled`; any other is read as under way. |
| `lock` | `hex(32)` | no | The id of the lock at the hub, in `locked` and `settled`. |

| `state` | What it means |
| --- | --- |
| `open` | Not told of, or the lock is not certified yet. |
| `locked` | The provider's lock at the hub is certified. The wallet claims it with the preimage. |
| `settled` | The preimage is out. The provider claims or has claimed the coin, or lost it to the wallet's refund. |
| `canceled` | Nothing was locked, or the lock was refunded. A wallet that was told `canceled` after it paid refunds the coin after the timeout. |

A provider forgets a deposit that was canceled, never told of a coin, after 30 days (`FORGOTTEN_AFTER`, 2,592,000 seconds): it answers `unknown_lock` for it, and a wallet whose deposit is older than that reads it as canceled.

### The lock

The provider locks only after it was told of the coin, never on finding it. It locks `amount` (not `pays`) to the wallet's `address` at `hub`, under the hash $`H`$, to expire at

```math
\mathit{expiry} = \min(\mathit{timeout} - \mathit{sweep} - \mathit{lead}, \mathrm{latest\_expiry}(\mathit{hub}, \mathit{depth}))
```

where $`\mathit{lead}`$ is the margin the provider needs to learn the preimage from the hub (forced out on Bitcoin if the hub keeps it) and $`\mathrm{latest\_expiry}`$ is the latest expiry the hub's locks terms admit at depth ([06-locks.md](06-locks.md)). It locks nothing, and cancels, if $`\mathit{expiry}`$ is below the greater of the tip and the hub's height plus 6 blocks (`MIN_ROOM`), or if it holds too little at the hub by then. It records the expiry before it locks, so that a stop never makes a second lock. The wallet claims the lock with the preimage ([05-payments.md](05-payments.md), [06-locks.md](06-locks.md)); the hub shows the preimage to the provider, which claims the coin.

### The provider's claim and the wallet's way out

The provider claims the coin with the preimage and its key `claim`, to its own address, by the claim leaf (unsized, so any preimage that hashes to $`H`$ works), at the rate that the blocks left before `timeout` call for ([Timing](#timing)), all of the coin but dust at most, made again as the rate rises. The deposit is done when its claim is `depth` deep. If the coin was spent by the refund leaf after the lock was claimed, the provider records the deposit as lost. **Reference default:** a spend counts as the provider's claim if the leaf script in its witness equals the claim script (`Htlc::claimed_by`, which looks at no preimage, signature or control block) or it has the shape of a key path spend above; any other spend of the coin counts as the payer's refund.

The wallet's own way out is the refund leaf. After the chain's tip is at least `timeout`, a wallet whose deposit is canceled, or open with no lock ever seen, builds the refund with `refund`: nLockTime `timeout`, sequence `0xfffffffd`, one output to an address it chooses, witness $`\mathit{sig} \mathbin{\Vert} \mathit{refund\_leaf} \mathbin{\Vert} \mathit{control}`$, which confirms in block $`\mathit{timeout} + 1`$ at the earliest. It makes the refund again at a higher fee to replace it (BIP125). It MUST NOT refund a coin whose notes it received. **Reference default:** a refund made with no one asked is at the chain's estimate, its fee at most 5% of the coin (`REFUND_SHARE`) and at least the least relayed rate.

## Timing

**Reference:** `crates/licash-swaps/src/payouts.rs` (`PAYOUT_ROOM`, `CANCEL_LEFT`, `REORG`), `crates/licash-swaps/src/deposits.rs` (`DepositTerms`, `TIP_SLACK`), `crates/licash-swaps/src/receives.rs` (`RECEIVE_BLOCKS`), `crates/licash-wallet/src/payouts.rs` (`CLAIM_ROOM`, `PAYOUT_WINDOW`, `payout_depth`, `REORG`), `crates/licash-wallet/src/deposits.rs` (`TIP_MARGIN`), `crates/licash-wallet/src/locks.rs` (`CLAIM_MARGIN`), `crates/licash-wallet/src/swaps.rs` (`SWAP_ROOM`), `crates/licash-onchain/src/deadline.rs`

All counts are blocks, the same on every network ([01-primitives.md](01-primitives.md#networks), Networks).

| Name | Value | Kind | Meaning |
| --- | --- | --- | --- |
| Payout `margin` | `chain.margin` of the info | protocol | The coin's `timeout` is this many blocks before the client's soonest lock expires, at least. The client relies on $`\mathit{timeout} \le \text{soonest expiry}`$; the provider relies on the margin to claim the lock after seeing the claim. |
| Payout `timeout` | below 500,000,000, a height | protocol | A time (at least 500,000,000) would be refundable at once; both parties refuse it. |
| Coin depth before claim | 2 mainnet, 1 others (`payout_depth`) | Reference default | Confirmations the client waits for before it claims, and for its claim before the payout is done. The same depth counts the provider's refund and cancel. |
| `CLAIM_ROOM` | 12 | Reference default | Blocks of the coin's timeout the client leaves at least, after its tip, to claim. |
| `PAYOUT_ROOM` | 18 | Reference default | The provider's check 9: the coin leaves this many blocks past the client's depth before its timeout. |
| `PAYOUT_WINDOW` | 72 | Reference default | The client asks its lock to expire at most this many blocks past the hub's height plus `chain.margin`. |
| `CANCEL_LEFT` | 12 | Reference default | The provider cancels a payout's coin not in a block this many blocks before its timeout. |
| `REORG` | 6 | Reference default | Blocks a coin's spend and a refund are watched past, after they were first seen, both parties. |
| `CLAIM_MARGIN` | 3 | Reference default | Blocks before a lock's expiry after which a wallet no longer claims it (the hub pays a claim only before expiry); the provider's refund fee counts from it. |
| Deposit `depth` | `deposits.depth` of the info (3) | protocol | Confirmations before the provider locks and the wallet tells it. |
| Deposit `window` | `deposits.window` of the info (12) | protocol | $`\mathit{fund\_by} = \mathit{tip} + \mathit{window}`$. |
| Deposit `timeout` | $`\mathit{timeout} = \mathit{tip} + \mathit{window} + \mathit{depth} + \mathit{RECEIVE\_BLOCKS} + \mathit{lead} + \mathit{sweep} + \mathit{TIP\_SLACK}`$, at most `deposits.timeout` (1,008) | protocol | The wallet checks it is at most the hub's height plus `deposits.timeout` plus `TIP_MARGIN`, and at least $`\mathit{fund\_by} + \mathit{depth}`$. |
| `RECEIVE_BLOCKS` | 12 | Reference default | The wallet's time to claim the lock after it is certified. |
| `sweep` | 24 | Reference default | Blocks before the timeout within which the provider's claim of the coin confirms once it holds the preimage. |
| `lead` | the hub's terms and the provider's configuration | Reference default | Blocks by which the wallet's lock outlives the provider's need: forced publication of the preimage on Bitcoin if the hub keeps it. |
| `TIP_SLACK` | 3 | Reference default | The provider's and the wallet's heights may differ by this many blocks. |
| `TIP_MARGIN` | 6 | Reference default | The hub's tip may move this much between its info and its answer. |
| `MIN_ROOM` (`SWAP_ROOM`) | 6 | Reference default | The least that the provider's lock leaves before it expires. |
| Forgetting | 30 days (2,592,000 s) | protocol | `FORGOTTEN_AFTER`, [Deposits](#deposits). |

### Fee rates against a deadline

Every transaction that races a deadline is made again at each block in which it is not mined, at a rate that rises, and replaces the one before when it pays more (`deadline.rs`). This is **Reference default**, except the replacement rule, which is relayed by nodes (BIP125 with an increment of 1 sat/vB of the new transaction's size) and which a provider enforces when it keeps a wallet's cosigned claim:

- $`\mathrm{target}(\mathit{left}) = \mathrm{clamp}(\mathit{left} / 2, 1, 144)`$: the blocks the chain is asked to estimate for, $`\mathit{left}`$ the blocks before the deadline.
- $`\mathrm{rate}(\mathit{estimate}, \mathit{floor}, \mathit{left})`$: $`\mathit{base} = \max(\mathit{estimate}, \mathit{floor})`$, $`\mathit{steps} = \lceil \max(12 - \mathit{left}, 0) / 3 \rceil`$, $`\mathit{factor} = \min(2^{\min(\mathit{steps}, 8)}, 16)`$, and the rate is $`\mathit{base} \times \mathit{factor}`$. So the estimate holds while 12 blocks or more are left, and doubles for each 3 fewer, to 16 times.
- A new spend replaces an old one only when its fee is higher, its fee per weight is higher (cross multiplication), and its fee is at least the old fee plus its own size in vbytes.

## Reading Bitcoin

**Reference:** `crates/licash-wallet/src/payouts.rs` (`first_spend`, `block_at`, `checked_block`), `crates/licash-wallet/src/deposits_via.rs` (`find_deposit_payment`), `crates/licash-swaps/src/payouts.rs` (`funding_height`, `watch_coin`), `crates/licash-swaps/src/deposits.rs` (`deposit_funded`)

What each side observes on chain, and what it relies on:

| Who | Observes | Depth it relies on |
| --- | --- | --- |
| Client, payout | The coin: the transaction `funding.txid` in the block at `funding.height`, found on its own view of the chain, with the output of the checked script and value. | `payout_depth` (2 mainnet, 1 others) before it claims. |
| Client, payout | The spend of the coin from the coin's block: its own claim, the provider's refund (the payout is lost), or a spend by the key path. | `payout_depth` for its claim before the payout is done; watched until `REORG` (6) deep, and made again if the claim leaves the chain. |
| Provider, payout | Its own coin in a block, the spend of the coin (the preimage in a leaf path witness; a single 64 byte item is a key path spend). | One block to take the coin as `locked`; `payout_depth` for its refund (`refunded`) and its cancel (`failed`); `REORG` (6) to forget a refund. |
| Wallet, deposit | The payment: an output paying the address's script exactly $`\mathrm{pays}(\mathit{amount})`$ in a block between its start height (the hub's height less 6) and the lower of `fund_by` and the block `depth` deep. | `deposits.depth`. |
| Provider, deposit | The payment, in the block at `height` that the wallet names, checked against its hash, and the spend of the coin. | `deposits.depth` before it locks (and to call its own claim done). |
| Both | The tip height, to compare with `timeout`, `fund_by` and expiries. | None; a view behind the chain sees more room than there is, so the client counts the greater of its tip and its hub's height. |

A party that reads blocks matches a script against a block's BIP158 filter (when its source serves one) and fetches only the blocks that match, checking each block against the hash its source gives for that height and the merkle root of its transactions against its header (`checked_block`). The work of the header and the link to its predecessor are not checked by this read. The coin's spend is searched from the coin's own block. A light client gets the headers and filters of [18-chain-data.md](18-chain-data.md); a payee of a silent payment address also gets its tweaks there. A payout's claim and a deposit's coin are ordinary outputs and spends of Bitcoin: no other node or index of Licash is needed to read them.
