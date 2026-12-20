# Primitives and encodings

This chapter defines exactly what the notation of the [README](README.md) names: the group and its point and scalar encodings, the hashes, the second generator $`H`$, signatures, the canonical byte framing, bytes and amounts in JSON and in text, and the networks. Every other chapter builds on it. Test vectors for this chapter are in [vectors/01-primitives.json](vectors/01-primitives.json), in the format of [vectors/README.md](vectors/README.md).

## The group

**Reference:** `crates/licash/src/crypto.rs` (`Point`, `ScalarBytes`, `scalar_from_hash`, `x_only_pub`), `crates/licash/src/ec.rs` (`Pt::to_point`)

All group operations are on secp256k1, the curve $`y^2 = x^3 + 7`$ over the prime field of [SEC 2](https://www.secg.org/sec2-v2.pdf), with generator $`G`$ (written compressed, as in [Points](#points)) and prime order $`n`$:

```text
n = FFFFFFFF FFFFFFFF FFFFFFFF FFFFFFFE BAAEDCE6 AF48A03B BFD25E8C D0364141
G = 0279BE66 7EF9DCBB AC55A062 95CE870B 07029BFC DB2DCE28 D959F281 5B16F817 98
```

$`kG`$ is the scalar $`k`$ times $`G`$, and $`P + Q`$ is the sum of two points, both on this curve. A sum that cancels is the identity.

### Points

A point is 33 bytes. A compressed point decodes only if its prefix and $`x`$ coordinate identify a valid point on secp256k1. Licash gives the identity a separate encoding. A writer MUST write one of the following two forms.

| Point | Bytes |
| --- | --- |
| Not the identity | `0x02` if $`y`$ is even, `0x03` if $`y`$ is odd, then $`x`$ as 32 bytes, big-endian. |
| The identity | 33 bytes of `0x00`. |

A reader MUST accept exactly these encodings and refuse every other 33 bytes. In particular it refuses:

- A first byte other than `0x00`, `0x02` or `0x03`. This includes `0x04` (uncompressed), `0x05` (the compact form of SEC1) and `0x06` and `0x07` (hybrid). The compact form is refused because it is a second encoding of a point that a byte comparison or a hash would take for another point.
- A first byte `0x00` with any nonzero byte after it: the identity is all 33 bytes zero.
- A first byte `0x02` or `0x03` whose $`x`$ is not below the field prime, or is not the x coordinate of a point of the curve.

The identity has no compressed SEC1 form: the 33 zero bytes are Licash's own encoding, and what a sum of points that cancels is written as. Decoding accepts it. A chapter that needs a point that is not the identity says so and a reader of that chapter MUST refuse the 33 zero bytes there. The points refused as the identity include a keyset's four points, a note's $`C`$, $`U`$ and $`U^*`$, the $`T`$ of a proof, the spend and hold keys of an address and an unlock key; [02-notes.md](02-notes.md), [03-note-proofs.md](03-note-proofs.md) and [05-payments.md](05-payments.md) give each where it is used.

### Scalars

A scalar is 32 bytes, big-endian, the integer in $`[0, n - 1]`$. A reader MUST refuse 32 bytes that read as an integer $`\ge n`$. Where a chapter needs a nonzero scalar, a reader MUST also refuse 32 zero bytes there. A writer writes the unique canonical value.

### X-only keys

The x-only key of a point is its $`x`$ coordinate as 32 bytes, that is the 32 bytes after the first byte of its point encoding, as in [BIP340](https://github.com/bitcoin/bips/blob/master/bip-0340.mediawiki). It stands for the point with that $`x`$ and an even $`y`$, which is the point $`\texttt{0x02} \mathbin{\Vert} x`$. The x-only key of the secret scalar $`k`$ is the x-only key of $`kG`$, whatever the parity of the $`y`$ of $`kG`$. A reader that needs the point of an x-only key MUST refuse 32 bytes that are not below the field prime or are not the x coordinate of a point of the curve.

## Hashes

**Reference:** `crates/licash/src/crypto.rs` (`tagged_hash`, `scalar_from_hash`)

$`\mathrm{SHA256}(m)`$ is SHA-256 as in FIPS 180-4.

$`\mathrm{TH}(\mathit{tag}, m_1, \ldots, m_k)`$ is $`\mathrm{SHA256}(\mathit{tag} \mathbin{\Vert} m_1 \mathbin{\Vert} \ldots \mathbin{\Vert} m_k)`$: the tag as its bytes, then each part, with no separator, no length and no padding between them. The tag is not hashed on its own and repeated, so this is not the tagged hash of BIP340. Each tag is given in the chapter that uses it and listed in [A-registry.md](A-registry.md).

$`\mathrm{TH340}(\mathit{tag}, m_1, \ldots, m_k)`$ is the tagged hash of BIP340: $`\mathrm{SHA256}(\mathrm{SHA256}(\mathit{tag}) \mathbin{\Vert} \mathrm{SHA256}(\mathit{tag}) \mathbin{\Vert} m_1 \mathbin{\Vert} \ldots \mathbin{\Vert} m_k)`$. BIP340 signatures use it ([Signatures](#signatures)), and so do the constructions on Bitcoin's own keys: taproot, key aggregation and silent payments ([13-swaps-onchain.md](13-swaps-onchain.md), [18-chain-data.md](18-chain-data.md)). A chapter that uses it writes $`\mathrm{TH340}`$, never $`\mathrm{TH}`$.

$`\mathrm{THs}(\mathit{tag}, m_1, \ldots, m_k)`$ is $`\mathrm{TH}(\mathit{tag}, m_1, \ldots, m_k)`$ read as a 256-bit big-endian integer and reduced modulo $`n`$, which is a subtraction of $`n`$ when the integer is $`\ge n`$ (a 256-bit integer is below $`2n`$, so one subtraction is the whole reduction). It does not reject or retry: the result is a scalar, and it is zero only when the hash is `0` or $`n`$, which has negligible probability. The reference does not treat a zero result specially, so a chapter that needs a nonzero scalar says so and a reader of that chapter refuses zero there.

Because the parts are joined with nothing between them, $`\mathrm{TH}`$ is injective in its parts only when their boundaries are fixed. Each use therefore has parts of fixed length or parts that carry their own length, and the chapter that defines the use states which. An implementation MUST feed the parts exactly as that chapter lays them out.

## The second generator H

**Reference:** `crates/licash/src/value.rs` (`H_BYTES`, `H_MESSAGE`, `H_DST`), `crates/licash/tests/value.rs` (the test that pins `H`)

The Pedersen commitments of value notes use a second generator $`H`$ of unknown discrete logarithm with respect to $`G`$. It is the output of `hash_to_curve` of [RFC 9380](https://www.rfc-editor.org/rfc/rfc9380) (the random oracle variant, not `encode_to_curve`) for the suite `secp256k1_XMD:SHA-256_SSWU_RO_` (section 8.7), with `expand_message_xmd` over SHA-256 and these inputs (the domain separation tag is the one below, not the suite's default):

| Input | Bytes |
| --- | --- |
| Message | `licash/value/H` (14 ASCII bytes) |
| Domain separation tag | `LICASH-VALUE-H\x01` (15 bytes: the 14 ASCII bytes of `LICASH-VALUE-H`, then `0x01`) |

An implementation uses the constant, as the reference does, and does not need to compute it. Its 33 bytes, compressed as in [Points](#points), are:

```text
025e944ed7019484a452b44dac01f666755a50388e710e58d10e650c43cd44e42c
```

An implementation that derives $`H`$ itself MUST get these bytes.

## Signatures

**Reference:** `crates/licash/src/crypto.rs` (`Signature`, `schnorr_sign`, `schnorr_verify`)

A signature is a BIP340 Schnorr signature over a 32-byte message, in the 64-byte encoding of BIP340:

| Field | Size | Value |
| --- | --- | --- |
| `r` | 32 | The x coordinate of the nonce point $`R`$, big-endian. |
| `s` | 32 | The scalar $`s`$, big-endian, below $`n`$. |

Total: 64 bytes. The key is an x-only key and the message is any 32 bytes, in practice a digest a chapter defines. No hash is applied to the message by the signature: it enters the challenge as it is.

### Verification

A verifier takes an x-only key $`P`$, a 32-byte message $`m`$ and a signature $`(r, s)`$, and accepts exactly when BIP340 does:

1. The point $`\texttt{0x02} \mathbin{\Vert} P`$ decodes as in [Points](#points) (so $`P`$ is below the field prime and is the x coordinate of a point). It is the key point, with even $`y`$.
2. $`s`$ is below $`n`$ (zero is not refused at this step).
3. $`e =`$ the 32 bytes $`\mathrm{SHA256}(\mathrm{SHA256}(\texttt{"BIP0340/challenge"}) \mathbin{\Vert} \mathrm{SHA256}(\texttt{"BIP0340/challenge"}) \mathbin{\Vert} r \mathbin{\Vert} P \mathbin{\Vert} m)`$, read as a big-endian integer and reduced modulo $`n`$.
4. $`R = sG - eP`$ is not the identity, has an even $`y`$, and has the x coordinate $`r`$, compared as bytes.

A verifier MUST refuse a signature for which any step fails. For 32-byte messages this is neither stricter nor looser than BIP340: an $`r`$ that is not below the field prime never equals the x coordinate of a point, so it is refused, and an $`R`$ that is the identity is refused.

### Signing

A signer with the secret scalar $`k`$, which MUST be nonzero, signs as BIP340 does: it negates $`k`$ if $`kG`$ has an odd $`y`$, so that the signature verifies under the x-only key of $`kG`$, and it derives the nonce from the key, the 32 bytes of auxiliary randomness and the message. The reference draws the auxiliary randomness fresh from the operating system for each signature, as BIP340 recommends. The randomness is not observable by a verifier, so a signer MAY use any 32 bytes, 32 zero bytes included. Signatures are not deterministic in the reference, and no rule of the protocol depends on a signature being the same twice. As in BIP340, signing fails (with negligible probability) when the derived nonce or $`s`$ is zero, and the signer then does not output a signature.

## Canonical byte encoding

**Reference:** `crates/licash/src/codec.rs` (`Reader`, `put_u32`, `put_blob`), `crates/licash/tests/codec.rs`

The values that cross between parties as bytes are written in one framing. Fields follow one another in the order a chapter's table lists them, with no padding and no separator, and each is one of:

| Kind | Bytes |
| --- | --- |
| Tag | Fixed bytes at the very start, given by the chapter (for example `LICASH-NT\x07` for a note: 9 ASCII bytes, then `0x07`). |
| `u8` | 1 byte. |
| `u32` | 4 bytes, big-endian. |
| `u64` | 8 bytes, big-endian. |
| Fixed array | The stated number of bytes: a digest, a point (33), a scalar (32), a signature (64). |
| $`\mathrm{blob}(b)`$ | $`\mathrm{BE32}(\mathrm{len}(b)) \mathbin{\Vert} b`$: a `u32` length, then that many bytes. |
| Counted list | A `u32` count, then that many entries. |

In the notation of the [README](README.md), `u16`, `u32` and `u64` are unsigned integers of 16, 32 and 64 bits and $`\mathrm{BE32}(x)`$ and $`\mathrm{BE64}(x)`$ write $`x`$ as 4 and 8 bytes big-endian; $`\mathrm{LE32}(x)`$ and $`\mathrm{LE64}(x)`$ write it little-endian, and a chapter marks where it uses them (they are not part of the framing above, which is big-endian throughout). The framing has no `u16`: a chapter that uses one writes it as 2 bytes, big-endian unless it says otherwise.

A writer MUST refuse a length or a count that does not fit a `u32`.

### What a reader MUST refuse

A reader checks each of these before it allocates anything for what it describes:

- **Tag.** The input does not start with the expected tag bytes, or is shorter than the tag.
- **Truncation.** A field needs more bytes than remain, including a $`\mathrm{blob}`$ whose length is larger than the bytes after it.
- **Count.** A counted list whose count is larger than the bytes that remain divided by the width of one entry (integer division, the width taken as at least 1). The width is the one the chapter states for that list. This bounds what a hostile count can make a reader allocate by the size of its input.
- **Trailing bytes.** Any byte remains after the last field.

Decoding checks the framing and the structure of a value, and a value that decodes still has to verify: each chapter says which checks follow.

## Bytes in JSON

**Reference:** `crates/licash/src/crypto.rs` (`serialize_fixed`, `deserialize_fixed`, `Point`, `ScalarBytes`, `Signature`), `crates/licash-api/src/lib.rs` (`Hex`)

Bytes are a JSON string of hexadecimal digits, two per byte, the bytes in order: `hex(N)` for $`N`$ bytes, `hex` for any length. There is no prefix such as `0x`, no separator and no whitespace.

- A writer MUST write lowercase digits (`0-9`, `a-f`).
- A reader MUST accept either case, and MUST refuse a string with any other character or with an odd number of digits.
- A reader of `hex(N)` MUST refuse a string whose length is not exactly `2N`. The reference checks the length of a point, a scalar or a signature before it decodes, so that a longer string is never decoded and nothing but the honest width is allocated.

A point is `hex(33)`, a scalar `hex(32)` and a signature `hex(64)`, each the bytes defined in this chapter. The check that the bytes are a valid point, a scalar below $`n`$ or a valid signature is made when the value is used, not when the string is read: a receiver MUST make it before it relies on the value, and the chapter that uses the value names the answer it gives when the check fails.

## Amounts

**Reference:** `crates/licash/src/amount.rs` (`Msat`, `MSAT_PER_SAT`, `Msat::from_sat`, `Msat::sat_floor`, `Msat::sat_ceil`, `Msat::is_whole_sat`, the `Display` and `FromStr` of `Msat`)

An amount of ecash is a whole number of millisatoshis (msat) in $`[0, 2^{64} - 1]`$. There are 1,000 msat in a satoshi. Bitcoin's transactions count whole satoshis; ecash and Lightning count msat.

- **In bytes:** a `u64`, 8 bytes, big-endian, where a chapter's layout has an amount.
- **In JSON:** a bare JSON integer, such as `21000`, never a string and never a fraction. A writer MUST write the integer exactly, which an implementation that reads JSON numbers as binary floating point cannot do above $`2^{53}`$: it reads and writes these integers as 64-bit integers. A reader MUST refuse a value that is not an integer in the range above. The reference reads it as a `u64` with `serde_json` (the amount type is a transparent `u64`), which refuses a string, `null`, a negative number, a number with a fraction or an exponent (`5.0` and `1e3` too, though they are whole), `-0`, and an integer above $`2^{64} - 1`$.

Amounts are exact integers: a sum above $`2^{64} - 1`$ or a difference below zero is not an amount. The chapters that bound an amount (for a note, a spend or a fee) state their own limits.

### Whole satoshis

What goes into a Bitcoin transaction is whole satoshis: a contract's cap, a claim's value, an onchain output. A Lightning invoice is not: it asks its amount in msat, and the reference makes and pays invoices to the msat ([12-swaps.md](12-swaps.md)). Two conversions from msat to satoshis are used, and chapters cite them by these names:

| Conversion | Result |
| --- | --- |
| $`\mathrm{floor\_sat}(m)`$ (down) | $`m / 1000`$ rounded down: the whole satoshis in the amount, the rest dropped. $`\mathrm{floor\_sat}(1999)`$ is 1. |
| $`\mathrm{ceil\_sat}(m)`$ (up) | $`\lceil m / 1000 \rceil`$: the fewest whole satoshis that are at least the amount. $`\mathrm{ceil\_sat}(1001)`$ is 2 and $`\mathrm{ceil\_sat}(2000)`$ is 2. |

From satoshis to msat, $`\mathit{sat} \times 1000`$ is exact when it is at most $`2^{64} - 1`$, and a value above $`\lfloor (2^{64} - 1) / 1000 \rfloor`$ satoshis (18,446,744,073,709,551) is refused. An amount is whole satoshis when it is a multiple of 1,000. The chapter that moves an amount to Bitcoin says which conversion it uses, and a party MUST use that one: a different rounding changes what the other party checks.

### Text

An amount in satoshis may be written as text, with up to three decimals, for a person or for a payment code. The text is read by this grammar and no other:

```text
amount   = whole [ "." decimals ] / "." decimals
whole    = 1*DIGIT
decimals = 1*3DIGIT
DIGIT    = "0" / "1" / ... / "9"
```

`DIGIT` is an ASCII digit only. The value is $`\mathit{whole} \times 1000 + \mathit{decimals}`$ in msat, where $`\mathit{decimals}`$ is read as three digits after padding it on the right with zeros: `1.5` is 1,500 msat, `0.001` is 1 msat, `.5` is 500 msat and `2` is 2,000 msat. The text names no unit and has no rounding: it is exact.

A reader MUST refuse:

- The empty string, and `.` alone.
- A `.` with no digit after it, as in `1.`.
- More than three digits after the `.`, even when they are zeros, as in `1.0001` and `1.0000`.
- Any character that is not an ASCII digit or the one `.`: a sign, a space, an exponent (`1e3`), a comma (`1,5`), a digit separator, or a second `.`.
- A value whose $`\mathit{whole} \times 1000`$ is above $`2^{64} - 1`$ (a $`\mathit{whole}`$ that does not fit a `u64` is refused too), or whose total in msat is above $`2^{64} - 1`$: `18446744073709552` is refused, `18446744073709551.615` is the largest amount and `18446744073709551.616` is refused.

Leading zeros in $`\mathit{whole}`$ are accepted and do not change the value. The canonical text of an amount is the one a writer SHOULD write: the whole satoshis with no leading zeros, then, when the amount is not whole satoshis, a `.` and the three decimals with trailing zeros removed, so that `1500` msat is `1.5`, `2000` msat is `2` and `21000005` msat is `21000.005`. The reference prints the canonical text followed by the unit ` sat` for people (`1.5 sat`); the unit is not part of the text above. Where a field of the protocol holds amount text, its chapter says so.

## Networks

**Reference:** `crates/licash/src/spend.rs` (`ChainProfile`)

The protocol names four networks, each under the consensus rules of Bitcoin Core 30. Each has a tag byte, which is how encodings name it, and a name, which is how text names it.

| Network | Tag | Name | Test network | Blocks between retargets | Seconds per block |
| --- | --- | --- | --- | --- | --- |
| Bitcoin mainnet | `0x00` | `bitcoin` | no | 2016 | 600 |
| Regtest, with Bitcoin Core's default parameters | `0x01` | `regtest` | yes | none (the difficulty is fixed) | 600 |
| The default signet | `0x03` | `signet` | yes | 2016 | 600 |
| Mutinynet, a signet with a block every 30 seconds | `0x04` | `mutinynet` | yes | 40320 | 30 |

- The tag `0x02` is unassigned. A reader MUST refuse a tag byte that is not in the table, in every encoding that carries one.
- A name is read exactly, in lowercase, and a reader MUST refuse any other text.
- A test network is for testing only: its coins are not meant to hold value. The signets in particular cannot be told from a block anybody mined at their low difficulty by checking headers alone, since their block signature is in the coinbase and not in the header.
- The windows, depths and margins of the protocol are counted in blocks and are the same on every network. Seconds per block matters only to turn a count of blocks into time: a day is 144 blocks on the networks at 600 seconds and 2,880 on Mutinynet (86,400 divided by the seconds per block), and a year, where an interest is by the year, is 365 such days.
