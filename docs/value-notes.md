# Value notes

A note carries any amount, hidden from the hub in a commitment the hub
signs with an algebraic MAC (µCMZ, Orrù, "Revisiting Keyed-Verification
Anonymous Credentials", ePrint 2024/1552, Figure 9). It replaces the notes
of fixed denominations, their one key per denomination and the unlink step.
The code is `crates/licash/src/value.rs`; this page is its contract.

This is a reset, as the move to SP1 was: a hub, wallet or contract of a
build before value notes is played by that build until it ends. A store of
such a build is refused, untouched, with a message naming the build that
reads it.

## Group and keys

secp256k1, `G` its generator, and `H` a point of unknown discrete log:
`hash_to_curve("licash/value/H")` (expand_message_xmd, SHA-256, the DST
`LICASH-VALUE-H\x01`), fixed, with its bytes pinned by a test.

A hub's keyset: the secret `(x0, xr, xv, xm)`, derived from its seed, and
the public parameters

    X0 = x0·H    Xr = xr·G    Xv = xv·G    Xm = xm·G

none of them the identity. The keyset id is the tagged hash
(`licash/value/keyset`) of the version byte, the range width and the four
points. A contract's terms name it; a wallet keeps one keyset per hub.

The MAC of the attributes `(v, m)` is `(U, V)` with `U ≠ 0` and
`V = (x0 + xr + v·xv + m·xm)·U`.

## A note

- `v`: its amount in msat, `0 ≤ v < 2^48`.
- `P`, `Q`: its owner and hold keys (BIP340, x-only), derived by the payer
  from the payee's address as before (`note.rs`, `address.rs`).
- `m = H_s("licash/value/m", P ‖ Q)` (tagged hash reduced mod n).
- `s`: its blinding, derived from the payer's shared secret with the payee.

Its commitment is `C = v·Xv + m·Xm + s·G`, and `P ‖ Q` (64 bytes) is its
identity: what the hub records spent, what a claim, a spend and a second
claim name it by. A wallet refuses an output whose `P ‖ Q` it ever held.

Issued, the note keeps `(U, V′)` and the hub's issuance proof, where
`V′ = x0·U + u·(C + Xr)` and `U = u·G`; its MAC is `(U, V′ − s·U)`.

## Issuance

In a spend the payer sends each output's `C` with a range proof; for a
public amount (a deposit, a mint, a contract's funded note) she sends `C`
and `v` with a proof of `(m, s)`: `C − v·Xv = m·Xm + s·G`.

The hub derives `u = H_s("licash/value/u", seed key ‖ keyset id ‖ id(S) ‖
j ‖ C)` (never random, never reused for another `C`), and answers
`U = u·G`, `V′ = x0·U + u·C″` with `C″ = C + Xr`, and

    π_is = PK{(x0, u): U = u·G ∧ X0 = x0·H ∧ V′ = x0·U + u·C″}

A grant seals it: with the spend's `T = t·G` the hub answers `Ṽ = V′ + t·U`
and

    π_seal = PK{(x0, u, t): U = u·G ∧ X0 = x0·H ∧ T = t·G ∧ Ṽ = x0·U + u·C″ + t·U}

Releasing `t` opens every output: `V′ = Ṽ − t·U`. Both proofs are
statistically sound (`X0`, `U`, `T` fix the witnesses), so anyone holding
the keyset, the opening and `(U, V′)` (or `(U, Ṽ, T, t)`) checks that the
note was issued: that is what a claim publishes.

## Range proof

For `C` and its opening: 48 commitments `B_i = b_i·Xv + ρ_i·G`, an OR-proof
that each commits to 0 or 1, and `PK{(m, s′): C − Σ 2^i·B_i = m·Xm + s′·G}`.
One challenge `e` over the whole transcript; each bit's OR-proof (Cramer,
Damgård, Schoenmakers) is `B_i, e_i0, s_i0, s_i1` with `e_i1 = e − e_i0`:
about 6.2 kB an output. The bytes
start with a version byte so that another range proof (the paper's
designated-verifier one, Example 7.8) can replace it under a new keyset.

## Spend

`S` names: the keyset id, the payer's ephemeral key, each input's `P ‖ Q`,
each output's `C`, the public fee of each branch (msat), and the lock's
terms and refund outputs. `id(S)` hashes those bytes and nothing else: the
proofs below are its witness, never hashed by the statement nor published.

Per input, the payer presents the note's MAC with `m` public (the hub
recomputes it from `P ‖ Q`). With `r, r′, r_v, ρ` random:

    U* = r·U,  V* = r·(V′ − s·U),  C_V = V* + r′·H,  C_v = v·U* + r_v·G,
    D = v·Xv + ρ·G,  U* ≠ 0

The hub computes `Z = (x0 + xr + m·xm)·U* + xv·C_v − C_V`, and the payer
proves

    PK{(v, r_v, r′, ρ): Z = r_v·Xv − r′·H ∧ C_v = v·U* + r_v·G ∧ D = v·Xv + ρ·G}

hashing `Z` into the challenge without sending it. Per branch, with
`f` its fee:

    PK{(a, b): Σ D_k − Σ C_j − f·Xv = a·G + b·Xm}

The owner signs under each input's `P` (BIP340) what she signs today: the
digest of `id(S)` and, for a granted spend, the grant's head. An output's
position `j` in `S` is the index its keys and blinding are derived at, so
the order of outputs is part of `S`. Locks are not granted, as today.
`MAX_INPUTS = 64`, `MAX_OUTPUTS = 16`; a note holds at most `2^48 − 1`
msat (about 2,814 BTC, far above a contract's cap).

The hub checks the witness before it grants or records a spend, and need
not keep it: no dispute reads it. The fee each branch names replaces the
outputs a spend paid to the hub.

## Transcripts

Every challenge is `H_s(tag, keyset id, context, every point of the
statement, every commitment)`, one tag per relation (`licash/value/is`,
`/seal`, `/public`, `/range`, `/show`, `/balance`), the context being
`id(S)` and the position where the proof belongs to a spend. Proofs are in
(e, s) form: the verifier recomputes the commitments.

## Recovery

A claim item of a settled note publishes `v, P, Q, s, U, V′` and `π_is` (or
`Ṽ, T, t, π_seal`). The statement recomputes `C`, rejects `U = 0`, checks
the proof and the hold signature, and counts `v`. Every other kind of item
opens its output's `C` in the spend or the terms that name it.

The statement no longer sees a spend's input values, so it caps what a
spend gives back: the items it counts from the outputs of a spend `S`
(fallbacks, and a lock's pay or refund outputs) are worth at most the
values of `S`'s inputs that are items of the same claim, less the
branch's fee. A lock of her own notes the hub never saw gives back no more
than she put in.

## Fees

`base + output fee × outputs`, per branch, public in `S`. There is no
fee in proportion to the amount, nor a note paid to the hub: the hub's
income is a counter.

## What it assumes

The credential is statistically anonymous: nothing the hub sees at
issuance links to the presentation. Commitments bind, and forgery and
range and balance soundness hold, under the discrete logarithm assumption
on secp256k1 (MAC unforgeability in the algebraic group model under 3-DL,
paper Theorem 5.1). The hub knows the logarithms of `Xv` and `Xm`, which
lets it open its own commitments two ways, and nothing more: the holder's
evidence is her signatures and openings.
