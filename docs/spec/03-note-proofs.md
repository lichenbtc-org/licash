# Note proofs

This chapter specifies every proof of the value-note scheme: the transcript they share and, for each proof, its statement, its prover, its bytes and its verification equations, so that an independent implementation produces proofs the reference verifies and verifies the reference's proofs. Read [01-primitives.md](01-primitives.md) first for the group, `H`, points, scalars and `THs`, and [02-notes.md](02-notes.md) for keysets, the commitment `C` and the note's bytes. Where each proof travels inside a spend or a grant is [05-payments.md](05-payments.md)'s. Test vectors for this chapter are in [vectors/03-note-proofs.json](vectors/03-note-proofs.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash/src/value.rs` (`IssuerKey`, `Keyset`, `Issued`, `Sealed`, `Shown`, `RangeProof`, `PublicProof`, `BalanceProof`), `docs/value-notes.md`

The scheme is µCMZ (Figure 9 of [ePrint 2024/1552](https://eprint.iacr.org/2024/1552)), an algebraic MAC on the attributes `(v, m)`, with Fiat-Shamir proofs in `(e, s)` form: a proof carries its challenge `e` and its responses, and a verifier recomputes the commitments of the proof from them and checks that they hash to `e`. This chapter keeps the symbols of [02-notes.md](02-notes.md): `v`, `m`, `s`, `C`, `P`, `Q`, `X0`, `Xr`, `Xv`, `Xm`, and the hub's secrets `x0`, `xr`, `xv`, `xm`.

The hub issues a credential on a commitment `C` without opening it. With a nonce `u` it answers `U = u·G` and `V′ = x0·U + u·(C + Xr)`. The note's MAC is `(U, V)` with `V = V′ - s·U = (x0 + xr + v·xv + m·xm)·U`. To spend, the owner shows a re-randomized MAC the hub checks with its secrets, proves the amounts of the outputs in range and proves each branch balanced. Below, `C″` stands for `C + Xr`.

| Proof | Bytes | Shows | Made by | Verified by | Travels |
| --- | --- | --- | --- | --- | --- |
| Issuance `π_is` | 96 | `V′` is the hub's MAC on `C` under `U`. | Hub | The owner, and anyone who checks the note ([02-notes.md](02-notes.md)) | In the issuance of a note ([Issuance](#issuance)): a lock's settlement and refund answers ([06-locks.md](06-locks.md)), and the note's bytes. |
| Seal `π_seal` | 128 | The same, sealed under `T = t·G`: releasing `t` opens it. | Hub | The payer, before she signs | In a grant, one per output ([05-payments.md](05-payments.md)); after the unlock is released, in the note's bytes. |
| Public amount `π_pub` | 96 | `C` commits to a stated amount `v`. | The party who derived `C` | Hub | The request of a note whose amount the hub knows, such as the funded notes of a hub's own lock ([06-locks.md](06-locks.md)). |
| Range `π_range` | 6289 | `C` commits to `v` with `0 <= v < 2^48`. | Payer | Hub | The witness of a spend, one per output ([05-payments.md](05-payments.md)). |
| Show `π_show` | 160 | A credential on the note named by `P ‖ Q`, with the amount hidden, and the amount committed in `D`. | Payer | Hub, with its secrets | The witness of a spend, one per input. |
| Balance `π_bal` | 96 | In a branch, the amounts of the inputs equal the amounts of the outputs plus the public fee. | Payer | Hub | The witness of a spend, one per branch. |

## The transcript

**Reference:** `crates/licash/src/value.rs` (`Transcript`, `public_context`, `own_lock_context`), `crates/licash/src/spend.rs` (`SpendWitness`), `crates/licash/src/authorization.rs` (`PreparedGrant::derive`, `Grant::verify`), `crates/licash/src/address.rs` (`index`)

Every proof hashes its challenge from one buffer:

```text
buf = value keyset id ‖ ctx ‖ LE32(index) ‖ body
e   = THs(tag, buf)
```

`THs` is that of [01-primitives.md](01-primitives.md): `SHA256(tag ‖ buf)` reduced modulo `n`. The challenge of a proof is its `e`, and it is zero only with negligible probability, which no check refuses on its own.

| Part | Size | Value |
| --- | --- | --- |
| `value keyset id` | 32 | The id of the value keyset, `TH("licash/value/keyset", 0x01 ‖ 0x30, X0, Xr, Xv, Xm)` ([02-notes.md](02-notes.md)). Never the note keyset id. |
| `ctx` | 32 | The context the caller names, below. |
| `index` | 4 | `LE32`, little-endian. In a balance proof it holds the branch number. |
| `body` | varies | The proof's own values, in the order given for each proof, below. |

Inside `body`, a point is its 33 bytes (the identity as 33 zero bytes, as in [01-primitives.md](01-primitives.md)), a scalar is its 32 bytes big-endian, and the one kind of integer, a `u64`, is 8 bytes little-endian (`LE64`): the amount of a public proof and the counts and the fee of a balance proof. Points that are not in the statement, the commitments `A` of the proof, are the points the verifier recomputes, written the same way.

| Proof | Tag |
| --- | --- |
| Issuance | `licash/value/is` |
| Seal | `licash/value/seal` |
| Public amount | `licash/value/public` |
| Range | `licash/value/range` |
| Show | `licash/value/show` |
| Balance | `licash/value/balance` |

The string `licash/value/public` is also the tag of the hash that makes the context of a public amount ([The public context](#the-public-context)): there it is `TH`, with other inputs, and not the challenge of a proof.

### Contexts and indexes

`id(S)` is the 32-byte id of the proposal of a spend, defined in [05-payments.md](05-payments.md). An output's issuance index `j` is the index of [02-notes.md](02-notes.md): its position `k` in the branch, plus `2^31` in the refund branch of a timed lock; a position of `2^31` or more is refused. The branch number is 0 for the payment and 1 for the refund.

| Use | `ctx` | `index` |
| --- | --- | --- |
| Seal of an output of a granted spend, and its opened issuance | `id(S)` | `j` (the payment branch: the output's position). |
| Issuance of an output of a lock, at settlement or refund; this includes the funded notes of a contract, which a hub issues through its own lock ([08-opening.md](08-opening.md)) | The `id` of the lock's proposal. | `j` of the branch the output is in (for a funded note, its position in the lock's payment list). |
| Public amount proof of an output of a hub's own lock | A public context ([below](#the-public-context)). | The output's position in the lock's payment list. |
| Range proof of an output of a spend | `id(S)` | `j`. |
| Show of an input of a spend | `id(S)` | The input's position in the body of the spend, from 0. |
| Balance proof of a branch | `id(S)` | The branch number. |

A proof is bound to its ctx, its index and its keyset: it verifies for no other. A witness is therefore of one spend and a grant of one proposal.

### The public context

For a request whose outputs have public amounts, `ctx = TH("licash/value/public", purpose ‖ 0x00 ‖ id)`, where `purpose` is the ASCII bytes of a name and `id` the bytes of the request the proofs answer, and the `0x00` is one byte. The reference function takes any `purpose` and any `id`. The one use in the reference is the public amount proof of the outputs of a hub's own lock: `purpose` is `lock` (4 bytes) and `id` is the 32-byte hash of the lock (the SHA256 of its preimage), and the index of each output is its position in the lock's payment list. The wallet that asks and the hub that verifies compute the same context from the lock's hash alone. The public context is for the public amount proof only: the issuance of those outputs, when the lock settles, is under the lock's proposal `id` ([Contexts and indexes](#contexts-and-indexes)).

## Issuance

**Reference:** `crates/licash/src/value.rs` (`IssuerKey::issue`, `IssuerKey::nonce`, `IssueProof`, `issue_challenge`, `issue_check`, `Issued`, `Note::mac`)

**Statement.** `π_is = PK{(x0, u): U = u·G ∧ X0 = x0·H ∧ V′ = x0·U + u·C″}`: the same `x0` is that of the keyset's `X0`, and `V′` is built on the `u` of `U` and the commitment `C`.

**Hub's computation.** On a commitment `C`, a context `ctx` and an index, the hub:

1. Refuses a `C` that is not a point or is the identity.
2. Derives the nonce `u`, a nonzero scalar, deterministically, never at random: one `(ctx, index, C)` MUST be issued under one `u` only. The reference derives `u = THs("licash/value/u", u_key, value keyset id, ctx, LE32(index), C)` ([02-notes.md](02-notes.md)), with `C` as 33 bytes, and refuses `u = 0`. Nothing outside the hub observes this derivation, because `u` is never sent. What another party observes is that the hub answers the same `U` and `V′` for the same `(ctx, index, C)` each time it is asked, and a different `U` for any change of the three. The proof differs from one answer to the next.
3. Computes `U = u·G`, `C″ = C + Xr` and `V′ = x0·U + u·C″`.

**Prover.** The hub draws `a` and `b`, nonzero and uniformly random, and computes:

| Commitment | Value |
| --- | --- |
| `A1` | `b·G` |
| `A2` | `a·H` |
| `A3` | `a·U + b·C″` |

Then `e = THs("licash/value/is", buf)`, with the body `C ‖ U ‖ V′ ‖ A1 ‖ A2 ‖ A3` (the three commitments in this order), and `s_x = a + e·x0`, `s_u = b + e·u`, both modulo `n`.

**Bytes.** 96 bytes, scalars big-endian:

| Field | Size | Value |
| --- | --- | --- |
| `e` | 32 | scalar |
| `s_x` | 32 | scalar |
| `s_u` | 32 | scalar |

**Verification.** Given `C`, `U`, `V′` and `(e, s_x, s_u)`, a verifier computes `C″ = C + Xr` and

```text
A1 = s_u·G - e·U
A2 = s_x·H - e·X0
A3 = s_x·U + s_u·C″ - e·V′
```

and accepts exactly when `THs("licash/value/is", buf)` over the body `C ‖ U ‖ V′ ‖ A1 ‖ A2 ‖ A3` equals `e`. A verifier MUST refuse: a scalar of the proof that is `>= n`; a `U` that is the identity; a point that does not decode ([01-primitives.md](01-primitives.md)); any difference of the challenge. The reference does not refuse a zero scalar or an identity `V′` on its own account: the equations fail for them.

### The credential the owner keeps

The owner holds the issuance as `Issued` of [02-notes.md](02-notes.md), kind `0x00`:

| Field | Size | Value |
| --- | --- | --- |
| `kind` | 1 | `0x00` |
| `U` | 33 | point |
| `V′` | 33 | point |
| `π_is` | 96 | The proof above. |

Total: 163 bytes. A reader MUST refuse a first byte that is neither `0x00` nor `0x01`, and a length other than that of the kind: 163 for `0x00`, and for `0x01` the 227 of [the opened seal](#the-opened-seal).

The owner MUST NOT rely on an issuance until it verifies for the commitment she computes herself from her own opening, `C = v·Xv + m·Xm + s·G`, under the value keyset she expects, the `ctx` and the index of the output: never for a `C` the hub states. A hub that issued another commitment, or the right one at another index or in another context, fails this check. Her note's MAC is `(U, V′ - s·U)`.

## Sealed issuance

**Reference:** `crates/licash/src/value.rs` (`IssuerKey::seal`, `SealProof`, `seal_challenge`, `seal_check`, `Sealed`, `SEALED_BYTES`, `Issued`)

A granted spend seals each output under one unlock key `T = t·G`, so that the payer verifies every output before she signs and the issuance opens only when `t` is released ([05-payments.md](05-payments.md)).

**Statement.** `π_seal = PK{(x0, u, t): U = u·G ∧ X0 = x0·H ∧ T = t·G ∧ Ṽ = x0·U + u·C″ + t·U}`: the answer is the issuance of `C` with `V′` offset by `t·U`.

**Hub's computation.** On `C`, `ctx`, the index and the unlock `t`, which MUST be nonzero, the hub derives `u`, `U` and `V′` exactly as for a plain issuance (the same `u` for the same `(ctx, index, C)`), then `Ṽ = V′ + t·U`.

**Prover.** The hub draws `a`, `b` and `k`, nonzero and uniformly random:

| Commitment | Value |
| --- | --- |
| `A1` | `b·G` |
| `A2` | `a·H` |
| `A3` | `k·G` |
| `A4` | `(a + k)·U + b·C″` |

Then `e = THs("licash/value/seal", buf)` with the body `C ‖ U ‖ Ṽ ‖ T ‖ A1 ‖ A2 ‖ A3 ‖ A4`, and `s_x = a + e·x0`, `s_u = b + e·u`, `s_t = k + e·t`.

**Verification.** Given `C`, `U`, `Ṽ`, `T` and `(e, s_x, s_u, s_t)`:

```text
A1 = s_u·G - e·U
A2 = s_x·H - e·X0
A3 = s_t·G - e·T
A4 = (s_x + s_t)·U + s_u·C″ - e·Ṽ
```

The verifier accepts exactly when the challenge over the body above equals `e`. It MUST refuse a scalar `>= n`, a `T` that is the identity, a `U` that is the identity and a point that does not decode.

### The sealed answer

The hub's answer for one output, which a grant carries as a packet, is 194 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `U` | 33 | point |
| `Ṽ` | 33 | point |
| `e` | 32 | scalar |
| `s_x` | 32 | scalar |
| `s_u` | 32 | scalar |
| `s_t` | 32 | scalar |

A reader MUST refuse bytes whose length is not 194. `T` is not in it: the verifier takes `T` from the grant ([05-payments.md](05-payments.md)).

### Before `t` is known

A payer verifies each packet with the commitment `C` of the output she put in her proposal, `ctx = id(S)` of that proposal, `index = j` and the grant's `T`, which MUST NOT be the identity. This proves that whoever releases `t` with `t·G = T` releases the issuance of that `C`. The packet verifies as sealed only: with `Ṽ` in the place of `V′`, it does not verify as an issuance, and a note holding it does not show.

### The opened seal

Once `t` is released, a holder keeps the packet with `t` as `Issued` of kind `0x01`, 227 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `kind` | 1 | `0x01` |
| `U` | 33 | point |
| `Ṽ` | 33 | point |
| `t` | 32 | scalar |
| `π_seal` | 128 | `e ‖ s_x ‖ s_u ‖ s_t`, as above. |

Total: 227 bytes. Anyone verifies it from the note alone: with `C` computed from the opening, `T = t·G`, and the seal verification above. A `t` that is `>= n` or zero (so that `T` is the identity) is refused. The note's `V′` is `Ṽ - t·U`, so its MAC is `(U, V′ - s·U)` as for a plain issuance. A `t` that is not the grant's does not verify.

## The public amount proof

**Reference:** `crates/licash/src/value.rs` (`public_prove`, `public_verify`, `PublicProof`, `public_challenge`)

**Statement.** `π_pub = PK{(m, s): C - v·Xv = m·Xm + s·G}` for a public `v`: the prover knows the attribute `m` and the blinding `s` of `C`, whose amount is `v`.

**Witness.** `m` and `s` of the opening of `C`.

**Prover.** Draw `a` and `b`, nonzero and uniformly random. `A = a·Xm + b·G`. `e = THs("licash/value/public", buf)`, with the body `LE64(v) ‖ C ‖ A`. `s_m = a + e·m`, `s_s = b + e·s`. The prover does not check that `v < 2^48`.

**Bytes.** 96 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `e` | 32 | scalar |
| `s_m` | 32 | scalar |
| `s_s` | 32 | scalar |

**Verification.** Given `v`, `C` and `(e, s_m, s_s)`: `Y = C - v·Xv`, `A = s_m·Xm + s_s·G - e·Y`, accept exactly when the challenge over `LE64(v) ‖ C ‖ A` equals `e`. A verifier MUST refuse a scalar `>= n` and a `C` that does not decode. The proof does not bound `v`: a verifier that accepts public amounts MUST bound them itself, as a hub does for the outputs of its own lock (an amount of 1 msat to `2^48 - 1` msat, [06-locks.md](06-locks.md)).

## The range proof

**Reference:** `crates/licash/src/value.rs` (`range_prove`, `range_prove_bits`, `range_verify`, `RangeProof`, `RANGE_PROOF_BYTES`, `range_challenge`, `RANGE_BITS`, `VERSION`)

**Statement.** `C` commits to an amount `v` with `0 <= v < 2^48`. With `v = Σ 2^i·b_i` for `i` in `0..47` and bit commitments `B_i = b_i·Xv + ρ_i·G`, the proof is that each `B_i` opens to 0 or 1, and `PK{(m, s′): C - Σ 2^i·B_i = m·Xm + s′·G}` (the link). All 49 proofs are the AND of their sigma protocols under one challenge `e`.

**Witness.** The opening of `C`: `v`, `m` and `s`. A prover MUST refuse `v >= 2^48`.

**Prover.**

1. Draw 48 scalars `ρ_i`, nonzero and uniformly random, and compute `B_i = b_i·Xv + ρ_i·G`.
2. For each bit `i`, one branch of the OR-proof is real and the other simulated. Branch 0 proves `B_i = ρ_i·G` (the bit is 0), branch 1 proves `B_i - Xv = ρ_i·G` (the bit is 1). Draw the nonce `k_i` and, for the simulated branch, the challenge `e_fake` and the response `s_fake`. The real branch has the commitment `k_i·G`; the simulated branch has `s_fake·G - e_fake·T`, where `T` is `B_i` for branch 0 and `B_i - Xv` for branch 1. The commitments are `A_{i,0}` for branch 0 and `A_{i,1}` for branch 1.
3. Draw `α` and `β`, and the link commitment `A_link = α·Xm + β·G`.
4. `e = THs("licash/value/range", buf)` with the body `C ‖ B_0 ‖ ... ‖ B_47 ‖ A_{0,0} ‖ A_{0,1} ‖ A_{1,0} ‖ A_{1,1} ‖ ... ‖ A_{47,0} ‖ A_{47,1} ‖ A_link`: the 48 bit commitments, then the 96 branch commitments by bit then by branch, then the link commitment, each as 33 bytes.
5. For bit `i`: `e_real = e - e_fake`, `s_real = k_i + e_real·ρ_i`. If `b_i = 0`, then `e0 = e_real`, `s0 = s_real` and `s1 = s_fake`; if `b_i = 1`, then `e0 = e_fake`, `s0 = s_fake` and `s1 = s_real`. The bit's `e1` is not sent: it is `e - e0`.
6. The link: `s_m = α + e·m` and `s_s = β + e·(s - Σ 2^i·ρ_i)`, modulo `n`.

**Bytes.** The proof is 6289 bytes, `1 + 96 + 48 × 129`:

| Field | Size | Value |
| --- | --- | --- |
| `version` | 1 | `0x01` |
| `e` | 32 | scalar, the challenge |
| `s_m` | 32 | scalar |
| `s_s` | 32 | scalar |
| `bits` | 48 × 129 | For `i = 0` to `47`, the least significant bit first: `B_i ‖ e0 ‖ s0 ‖ s1` (33 + 32 + 32 + 32). |

A reader MUST refuse bytes whose length is not 6289 and a first byte other than `0x01`. The version byte allows another range proof to replace this one under a new keyset. In JSON, a range proof is `hex(6289)`.

**Verification.** Given `C` and a proof, a verifier decodes `e`, `s_m`, `s_s` and, for each bit, `B_i`, `e0`, `s0` and `s1`, refusing a scalar `>= n` and a point that does not decode. Then:

```text
e1_i      = e - e0_i
A_{i,0}   = s0_i·G - e0_i·B_i
A_{i,1}   = s1_i·G - e1_i·(B_i - Xv)
Y         = C - Σ 2^i·B_i
A_link    = s_s·G + s_m·Xm - e·Y
```

It accepts exactly when the challenge over the body of the prover's step 4, recomputed from these points, equals `e`. The bit commitments in the body are the bytes of the proof as received.

## Showing a credential

**Reference:** `crates/licash/src/value.rs` (`show`, `Shown`, `ShowProof`, `show_challenge`, `SHOWN_BYTES`, `note_m`)

The MAC of a note, shown as it is, would let the hub match it to the issuance it answered. The payer shows a re-randomized MAC with the amount hidden and `m` public: the hub recomputes `m` from the identity `P ‖ Q` the spend names, so the MAC it checks is the one on the identity it records.

**Witness.** The note: `v`, `s`, `m`, and the issuance `(U, V′)` (for the opened seal, `V′ = Ṽ - t·U`). `U` MUST NOT be the identity.

**Randomization.** The payer draws four nonzero random scalars `r`, `r′`, `r_v` and `ρ`, and `V = V′ - s·U`:

| Value | Formula | Sent |
| --- | --- | --- |
| `U*` | `r·U` | yes |
| `C_V` | `r·V + r′·H` | yes |
| `C_v` | `v·U* + r_v·G` | yes |
| `D` | `v·Xv + ρ·G` | yes |
| `Z` | `r_v·Xv - r′·H` | no |

`(U*, r·V)` is a MAC on the same `(v, m)` and nothing links it to `(U, V)`. `C_V` and `C_v` hide `r·V` and `v`. `D` commits to the same `v` on `Xv`, the base the commitments of outputs use, for the balance proof. `ρ` goes to the balance proof of the branches ([below](#the-balance-proof)).

**Statement.** `π_show = PK{(v, r_v, r′, ρ): Z = r_v·Xv - r′·H ∧ C_v = v·U* + r_v·G ∧ D = v·Xv + ρ·G}`, with the same `v` in the second and third relations. `Z` is hashed into the challenge and not sent: the hub computes it with its own secrets, and for a valid MAC it equals the payer's `Z`.

**Prover.** Draw `a_v`, `a_rv`, `a_rp` and `a_rho`, nonzero and uniformly random:

| Commitment | Value |
| --- | --- |
| `A1` | `a_rv·Xv - a_rp·H` |
| `A2` | `a_v·U* + a_rv·G` |
| `A3` | `a_v·Xv + a_rho·G` |

`e = THs("licash/value/show", buf)` with the body `m ‖ Z ‖ U* ‖ C_V ‖ C_v ‖ D ‖ A1 ‖ A2 ‖ A3`, where `m = THs("licash/value/m", P, Q)` ([02-notes.md](02-notes.md)) is 32 bytes big-endian and `Z` 33 bytes. The responses are `s_v = a_v + e·v`, `s_rv = a_rv + e·r_v`, `s_rp = a_rp + e·r′` and `s_rho = a_rho + e·ρ`. The amount `v` is the `u64` read as a scalar.

**Bytes.** A shown credential is 292 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `U*` | 33 | point |
| `C_V` | 33 | point |
| `C_v` | 33 | point |
| `D` | 33 | point |
| `e` | 32 | scalar |
| `s_v` | 32 | scalar |
| `s_rv` | 32 | scalar |
| `s_rp` | 32 | scalar |
| `s_rho` | 32 | scalar |

A reader MUST refuse bytes whose length is not 292.

**Verification.** The hub holds `x0`, `xr`, `xv` and `xm`. It recomputes `m` from the `P ‖ Q` the spend names for that input, never from the payer. Then:

```text
Z  = (x0 + xr + m·xm)·U* + xv·C_v - C_V
A1 = s_rv·Xv - s_rp·H - e·Z
A2 = s_v·U* + s_rv·G - e·C_v
A3 = s_v·Xv + s_rho·G - e·D
```

and it accepts exactly when the challenge over the body above, with its own `m` and `Z`, equals `e`. It returns `D` for the balance proof. A hub MUST refuse a `U*` that is the identity, a point that does not decode, a scalar `>= n` and a difference of the challenge. For a valid MAC, `Z = r_v·Xv - r′·H`, because `r·V = (x0 + xr + v·xv + m·xm)·U*`; a note of another amount, another `P ‖ Q` or another keyset gives another `Z` and the proof fails.

The amount of a shown note is not checked against any bound here: that its `v < 2^48` is what the range proof of the output that issued it and the issuance's check keep.

### What identifies a note as spent

Nothing in a shown credential does. `U*` is fresh for each show and the hub does not record it, and the proof reveals no part of the issuance. The hub records a note as spent by its identity `P ‖ Q`, which the spend names and the show is checked against ([02-notes.md](02-notes.md), [05-payments.md](05-payments.md)). A second spend of the same `P ‖ Q` is the same note.

## The balance proof

**Reference:** `crates/licash/src/value.rs` (`balance_prove`, `balance_verify`, `BalanceProof`, `balance_challenge`, `check_counts`, `MAX_INPUTS`, `MAX_OUTPUTS`)

**Statement.** In one branch, with the shown inputs' commitments `D_k` for `k` in `0..K-1`, the outputs' commitments `C_j` for `j` in `0..J-1` and the public fee `f` in msat: `π_bal = PK{(a, b): Σ D_k - Σ C_j - f·Xv = a·G + b·Xm}`. The left side is `(Σ v_k - Σ v_j - f)·Xv + (Σ ρ_k - Σ s_j)·G - (Σ m_j)·Xm`, and the prover knows no discrete-log relation among `G`, `Xv` and `Xm`, so she has the proof only when `Σ v_k = Σ v_j + f`. The fee has no blinding: it enters as `f·Xv`. Each output's range proof keeps `v_j < 2^48`, so no sum of at most 64 amounts wraps modulo `n`.

A spend has one branch (the payment) or two (a timed lock's payment and refund), each balanced against the same inputs: the list of `D_k` is the same for every branch, one per input, in the order of the body of the spend, the `D` that the verification of its show returned. The outputs `C_j` are those of the branch in the order of the body, and `f` is the branch's fee.

**Witness.** `a = Σ ρ_k - Σ s_j` (the `ρ_k` are those of the shows of the inputs, `s_j` the blindings of the outputs) and `b = -Σ m_j`, modulo `n`. The proof exists only if the amounts balance.

**Prover.** Draw `α` and `β`, nonzero and uniformly random. `A = α·G + β·Xm`. `e = THs("licash/value/balance", buf)`, where the `index` of `buf` is the branch number and the body is:

| Part | Size | Value |
| --- | --- | --- |
| `K` | 8 | `LE64`, the number of inputs. |
| `D_k` | 33 each | The `K` points, in order. |
| `J` | 8 | `LE64`, the number of outputs. |
| `C_j` | 33 each | The `J` points, in order. |
| `f` | 8 | `LE64`, the fee in msat. |
| `A` | 33 | The commitment. |

`s_a = α + e·a` and `s_b = β + e·b`.

**Bytes.** 96 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `e` | 32 | scalar |
| `s_a` | 32 | scalar |
| `s_b` | 32 | scalar |

**Verification.** A verifier MUST refuse `K > 64` or `J > 64` before anything else. Then `Y = Σ D_k - Σ C_j - f·Xv`, `A = s_a·G + s_b·Xm - e·Y`, and it accepts exactly when the challenge over the body above equals `e`. It MUST refuse a scalar `>= n` and a point that does not decode. The counts are part of the hash: a list that is shorter, longer or in another order is another statement. The empty branch (no input, no output, no fee) has a valid proof.

### What the witness of a spend runs

**Reference:** `crates/licash/src/spend.rs` (`SpendWitness::prove`, `SpendWitness::verify`)

The hub checks a spend's witness in this order, and the reference answers the first failure: the number of shows, of range proofs and of balance proofs lines up with the spend's inputs, outputs and branches; each input's show in order, with `m` recomputed from that input's `P ‖ Q`; then, for each branch in order (payment, then refund), the range proof of each of its outputs against that output's `C`, then the branch's balance proof against the list of `D` and the outputs' `C`. The bytes of the witness are in [05-payments.md](05-payments.md).

## Sizes and limits

**Reference:** `crates/licash/src/value.rs` (`RANGE_BITS`, `MAX_INPUTS`, `MAX_OUTPUTS`, `LEGACY_MAX_OUTPUTS`, `RANGE_PROOF_BYTES`, `SHOWN_BYTES`, `ISSUED_PLAIN_BYTES`, `ISSUED_SEALED_BYTES`, `SEALED_BYTES`, `wire_serde`), `crates/licash-api/src/lib.rs` (`Issued`, `Offered`), `crates/licash/tests/value.rs` (`sizes`)

| Item | Bytes | Layout |
| --- | --- | --- |
| Scalar | 32 | Big-endian, below `n`. |
| Point | 33 | Compressed, or 33 zero bytes for the identity. |
| Issuance proof `π_is` | 96 | `e ‖ s_x ‖ s_u` |
| Seal proof `π_seal` | 128 | `e ‖ s_x ‖ s_u ‖ s_t` |
| Public amount proof | 96 | `e ‖ s_m ‖ s_s` |
| Show proof `π_show` | 160 | `e ‖ s_v ‖ s_rv ‖ s_rp ‖ s_rho` |
| Balance proof | 96 | `e ‖ s_a ‖ s_b` |
| Range proof | 6289 | `0x01 ‖ e ‖ s_m ‖ s_s ‖ 48 × (B ‖ e0 ‖ s0 ‖ s1)`; `1 + 96 + 48 × 129`. |
| Plain issuance (`Issued`, kind `0x00`) | 163 | `0x00 ‖ U ‖ V′ ‖ π_is`; `1 + 33 + 33 + 96`. |
| Opened seal (`Issued`, kind `0x01`) | 227 | `0x01 ‖ U ‖ Ṽ ‖ t ‖ π_seal`; `1 + 33 + 33 + 32 + 128`. |
| Sealed answer, a packet of a grant | 194 | `U ‖ Ṽ ‖ π_seal`; `33 + 33 + 128`. |
| Shown credential | 292 | `U* ‖ C_V ‖ C_v ‖ D ‖ π_show`; `4 × 33 + 160`. |

| Limit | Value |
| --- | --- |
| Bits of an amount | 48: `0 <= v < 2^48` msat. |
| Version byte of a range proof | `0x01` |
| Inputs of a balance proof (and of a branch) | At most 64. |
| Outputs of a balance proof (and of a branch) | At most 64. |
| Output position | Below `2^31`. |
| Fee in a balance proof | A `u64` in msat. |
| Kind byte of an issuance | `0x00` or `0x01` only. |

A reader of any structure of this chapter MUST refuse bytes shorter or longer than its length: there is no length field, and no byte continues past the last. That a point decodes, that a scalar is below `n` and that a proof verifies are checked where the proof is used, as the sections above say. The reference also defines a lower limit of 16 outputs a branch (`LEGACY_MAX_OUTPUTS`) for the contracts of earlier graphs: the balance proof itself accepts 64.

### JSON forms

The byte layouts above are the wire. In JSON, the range proof (`hex(6289)`) and the value keyset (`hex(132)`, `X0 ‖ Xr ‖ Xv ‖ Xm`) are one lowercase hex string of their bytes. No endpoint of the hub API carries any other structure of this chapter as a JSON object: an issuance answer (`issuances`) is a list of hex strings, each the bytes of an `Issued` with its kind byte (163 or 227 bytes), and the witnesses and grants (`witness`, `grant`) are hex strings of bytes in which the shown credentials, range proofs, balance proofs and 194-byte sealed answers lie as laid out above ([05-payments.md](05-payments.md)). The reference derives serde for `Issued`, `Sealed`, `Shown` and the small proofs as structs (and `Issued` as an enum tagged `Plain` or `Sealed`) of hex points and scalars, but nothing in this specification is carried that way, so an implementation reads and writes the bytes.
