# Protocol summary

State machines and the check each step makes. Arguments are in the
[paper](../paper/licash.pdf), note cryptography in
[value-notes.md](value-notes.md), and the bytes of every message in the
[specification](spec/README.md). Where this page and the code differ, the
code is right.

## Assumption on Bitcoin

A statement sees Bitcoin as headers only. Forging an exit takes `work_depth`
blocks (6, up to 144 more if the hub asks) mined for nobody, so it costs at
least the rewards given up: about 3 BTC a block now, 18 BTC for six, a lower
bound. One forged chain serves every open dispute, so what counts is the sum
of a hub's live caps: below about 10 BTC the floor is enough, above it ask
for more work and do your own research. The bound halves with the subsidy.
Nothing enforces it; the mainnet defaults (32 contracts, 2^28 - 2 sat each)
allow about 85 BTC.

## Open

```text
QUOTE   holder checks: trusted program and setup, keyset, price within her
  |     ceiling, windows within floor..week (floors of her checkpoint's
  |     network), work and funding depth at floor, forced close affordable
  |     (graphs 16, 17), Base valid (header budget past close included)
OPEN    keys, funded-note outputs (sum = her part), one-time keys for b and E
  |     hub: deposit is a confirmed coin signed by the Open's signer
GARBLE  N instances; hub keeps some, holder opens the rest; both check
  |
SIGN    both rebuild the graph from Base digest D; presignatures verified;
  |     F's fee within the quote's rate ceiling
  |
FUND    holder signs her deposit into F first; hub signs its inputs last,
  |     once its state is durable; F confirms deep
  v
LIVE
```

Each step stores state before anything leaves. Wrong before F costs nothing.

## Payment

```text
payer                    hub                            payee
  | spend S ------------> | inputs issued (MAC), unspent
  |                       | outputs in range, sum(in) >= sum(out) + fee
  | <-- grant: outputs sealed under T = tG
  | verify every seal, sign (id(S), grant) per input owner
  | --------------------> | retire inputs, record S, release t
  | S, grant, t --------------------------------------> | tG = T, open seals,
  |                                                     | recompute C and mask
```

Hub withholds `t`: inputs stay recoverable, or citing the spend publishes `t`.

## Lock

```text
LOCK  owner signatures, proofs, known checkpoint, synced scan,
  |   expiry in window, depth >= hub's, fee on each branch -> certificate
  |
  +-- z before expiry (SHA256(z) = h, or zG = T) ------> PAY once
  +-- signature under K before expiry, binding the
  |   proposal id and application commitment ---------> PAY once
  +-- expiry + depth, no activation -------------------> REFUND once
  +-- all pay owners release --------------------------> REFUND now
  +-- tx lock: X buried in (start, expiry) -> PAY; buried conflict -> REFUND;
               neither by expiry + depth -> PAY (never REFUND by expiry)

e_in > e_out + depth + reaction + confirm + span + detect + margin
span = w_H + w_P from graph 17, w_H + w_X + w_A before
```

A [signature lock](spec/06-locks.md#signature-terms) separates who approves from who gets paid. For a receipt the recipient signs. For escrow a third party or a signing group can approve the same fixed payment. A release by all Pay output owners instead gives the payer an early refund at a cooperating hub. Expiry is a block height chosen per lock within the hub's window and the wallet's recovery limits. A timely Bitcoin activation can secure Pay even if the hub withholds settlement.

## Recovery

```text
R (b, E)  one-time signed, confirms by request_height
  |   hub silent w_H --------------------------------> b
  v
P  claim in R's slot's spend, within w_P (else hub reclaims, claim void)
  v
respond b' < b + disclose every secret its evidence uses
  |   (<= w_P after the response, from graph 17)
  |   holder recomputes owed from her filing, the evidence, the chain
  +-- owed <= b' and disclosed, w_X ------------------> b'
  +-- else contest
        +-- hub silent w_A ---------------------------> b + hub reserve
        +-- assert proof
              +-- valid, delta2 ----------------------> b'
              +-- invalid: challenge
                    +-- kept instance opens, delta1 --> b'
                    +-- no answer --------------------> b + hub reserve
```

The proof states: the claim is owed at most `b'` and the disclosure holds
what the evidence uses. It checks:

```text
headers from the checkpoint, each within target, work_depth on the last block
R, P, response, disclosure in those blocks
R's one-time signatures under the keys Base binds
claim hashes to E; context binds D and the cap; two E under one key: owed 0
each item: issuance proof (or funded / lock output) opens C; hold signature Q
evidence = owner signature, second claim, or lock resolution; a granted spend
  only with its unlock (tG = T)
owed <= b' <= b, disclosure in time
```

Including spent notes from a stale backup does not itself incur a penalty:
only what is still unspent is paid. This assumes a single claim per
contract. Signing two different claim digests with the same one-time key
can void the entire claim, even if only one request confirms. A backup
made before recovery started cannot establish that the key is unused.
Managed backup restores therefore hold a new recovery for confirmation.
Other copies can only check the chosen node's or Esplora's pending
transactions, which cannot prove that no earlier request exists elsewhere.

## Swap

```text
A -> B, point locks         client            provider
  client draws t, d; stores both          | lock T = tG at A (amount + fee)
  swap request with tweak d  ------------> | checks: lock certified, unsettled,
                                           |   pays amount + fee, both hubs name
                                           |   point-locks, room before expiry
  <-------- lock T + dG at B, expires earlier
  client reveals t + d to B  ------------> | reads t + d, claims A's lock with t

Lightning / Bitcoin: hash lock h; provider pays under h, its leg times out
  before the client's lock expires; the revealed preimage claims the lock.

several hubs: one lock per hub under T + e_i G; one outgoing leg; claim all;
  provider's lock expires before the soonest part
```

Provider margin: `confirm` 33 + detect 1 + `margin` 12 + grace 2 beyond the
hub's span. Wallet refuses more than span + 72 (a week at most) and reveals a
point scalar only with 15 blocks left where its contract guards the lock.
