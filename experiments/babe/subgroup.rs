use crate::circuit::{Bit, Builder, Circuit};
use crate::field::{self, bits, constant, eq, mul_mod, square_mod, Num, BITS};
use crate::gadget::{self, OUTPUTS};
use ark_bls12_381::{g1::BETA, Config, Fq, G1Affine};
use ark_ec::{bls12::Bls12Config, AffineRepr};
use ark_ff::{BigInteger, PrimeField};
use std::sync::OnceLock;

fn sum(b: &mut Builder, terms: &[&[Bit]]) -> Num {
    let cols = (0..BITS)
        .map(|i| terms.iter().map(|n| n[i]).collect())
        .collect();
    let wide = field::compress(b, cols);
    field::reduce(b, wide)
}

fn sub(b: &mut Builder, x: &[Bit], y: &[Bit]) -> Num {
    // x + complement(y) + (2p + 1 - 2^381) = x - y + 2p.
    let mut offset = Fq::MODULUS;
    assert!(!offset.mul2());
    assert!(!offset.add_with_carry(&1u64.into()));
    let k = constant(&offset.to_bits_le()[..BITS]);
    let ny: Num = y.iter().map(|v| b.not(*v)).collect();
    sum(b, &[x, &ny, &k])
}

fn twelve(b: &mut Builder, x: &[Bit]) -> Num {
    let triple = sum(b, &[x, x, x]);
    sum(b, &[&triple, &triple, &triple, &triple])
}

// Renes, Costello, Batina 2015, algorithms 1 and 3, homogeneous coordinates, a=0.
fn step(affine: bool, double: bool) -> Circuit {
    let base_width = if affine { 2 } else { 3 };
    let width = if double { base_width } else { 3 + base_width };
    let (mut b, input) = Builder::new(width * BITS);
    let coords: Vec<_> = input.chunks(BITS).collect();
    let one = constant(&bits(Fq::from(1)));
    let (x, y) = (coords[0], coords[1]);
    let z = if affine && double {
        &one[..]
    } else {
        coords[2]
    };
    let (xx, yy, zz, xy, xz, yz) = if double {
        let mut twice = |u: &[Bit], v: &[Bit]| {
            let uv = mul_mod(&mut b, u, v);
            sum(&mut b, &[&uv, &uv])
        };
        let xy = twice(x, y);
        let xz = twice(x, z);
        let yz = twice(y, z);
        (
            square_mod(&mut b, x),
            square_mod(&mut b, y),
            square_mod(&mut b, z),
            xy,
            xz,
            yz,
        )
    } else {
        let (u, v) = (coords[3], coords[4]);
        let w = if affine { &one[..] } else { coords[5] };
        let xx = mul_mod(&mut b, x, u);
        let yy = mul_mod(&mut b, y, v);
        let zz = mul_mod(&mut b, z, w);
        let mut pair = |a, c, d, e, ac: &[Bit], de: &[Bit]| {
            let left = sum(&mut b, &[a, d]);
            let right = sum(&mut b, &[c, e]);
            let p = mul_mod(&mut b, &left, &right);
            let diag = sum(&mut b, &[ac, de]);
            sub(&mut b, &p, &diag)
        };
        let xy = pair(x, u, y, v, &xx, &yy);
        let xz = pair(x, u, z, w, &xx, &zz);
        let yz = pair(y, v, z, w, &yy, &zz);
        (xx, yy, zz, xy, xz, yz)
    };
    let zz12 = twelve(&mut b, &zz);
    let minus = sub(&mut b, &yy, &zz12);
    let plus = sum(&mut b, &[&yy, &zz12]);
    let xx3 = sum(&mut b, &[&xx, &xx, &xx]);
    let xz12 = twelve(&mut b, &xz);
    let left = mul_mod(&mut b, &minus, &xy);
    let right = mul_mod(&mut b, &yz, &xz12);
    let x = sub(&mut b, &left, &right);
    let left = mul_mod(&mut b, &plus, &minus);
    let right = mul_mod(&mut b, &xx3, &xz12);
    let y = sum(&mut b, &[&left, &right]);
    let z = if double {
        let t = mul_mod(&mut b, &yz, &yy);
        sum(&mut b, &[&t, &t, &t, &t])
    } else {
        let left = mul_mod(&mut b, &plus, &yz);
        let right = mul_mod(&mut b, &xy, &xx3);
        sum(&mut b, &[&left, &right])
    };
    b.finish(&[x, y, z].concat())
}

fn matches(b: &mut Builder, p: &[Bit], x: &[Bit], y: &[Bit]) -> Bit {
    let (px, rest) = p.split_at(BITS);
    let (py, z) = rest.split_at(BITS);
    let zero = eq(b, z, &constant(&bits(Fq::from(0))));
    let finite = b.not(zero);
    let xz = mul_mod(b, x, z);
    let yz = mul_mod(b, y, z);
    let same_x = eq(b, px, &xz);
    let same_y = eq(b, py, &yz);
    let same = b.and(same_x, same_y);
    b.and(finite, same)
}

fn select() -> Circuit {
    let (mut b, input) = Builder::new(OUTPUTS + 6 * BITS);
    let (features, points) = input.split_at(OUTPUTS);
    let (xp, xxp) = points.split_at(3 * BITS);
    let (x, y) = features[..2 * BITS].split_at(BITS);
    let early = matches(&mut b, xp, x, y);
    let not_early = b.not(early);
    let beta_x = mul_mod(&mut b, x, &constant(&bits(BETA)));
    let neg_y = sub(&mut b, &constant(&bits(Fq::from(0))), y);
    let endo = matches(&mut b, xxp, &beta_x, &neg_y);
    let ok = b.and(not_early, endo);
    let fallback: Vec<_> = gadget::features(&G1Affine::generator())
        .into_iter()
        .flat_map(bits)
        .collect();
    let out: Num = features
        .iter()
        .zip(constant(&fallback))
        .map(|(f, g)| b.mux(ok, *f, g))
        .collect();
    b.finish(&out)
}

fn stages<T: Clone>(input: &[T], mut run: impl FnMut(&Circuit, &[T]) -> Vec<T>) -> Vec<T> {
    static DOUBLE: OnceLock<Circuit> = OnceLock::new();
    static FIRST: OnceLock<Circuit> = OnceLock::new();
    static MIXED: OnceLock<Circuit> = OnceLock::new();
    static ADD: OnceLock<Circuit> = OnceLock::new();
    static SELECT: OnceLock<Circuit> = OnceLock::new();
    let features = run(gadget::circuit(), input);
    let mut times_x = |base: &[T], affine: bool| {
        let mut p = base.to_vec();
        let [x] = *Config::X else { unreachable!() };
        assert_eq!(x >> 63, 1);
        for i in (0..63).rev() {
            let double = if affine && i == 62 {
                FIRST.get_or_init(|| step(true, true))
            } else {
                DOUBLE.get_or_init(|| step(false, true))
            };
            p = run(double, &p);
            if (x >> i) & 1 != 0 {
                let add = if affine {
                    MIXED.get_or_init(|| step(true, false))
                } else {
                    ADD.get_or_init(|| step(false, false))
                };
                p.extend_from_slice(base);
                p = run(add, &p);
            }
        }
        p
    };
    let xp = times_x(&features[..2 * BITS], true);
    let xxp = times_x(&xp, false);
    run(SELECT.get_or_init(select), &[features, xp, xxp].concat())
}

#[test]
fn projective_steps_match_native() {
    use ark_ff::AdditiveGroup;
    let p = crate::checked_fixture().2.a;
    let homogeneous = |p: G1Affine, z: Fq| [bits(p.x * z), bits(p.y * z), bits(z)].concat();
    let check = |out: Vec<bool>, expected: G1Affine| {
        let value = |v: &[bool]| {
            v.iter()
                .rev()
                .fold(Fq::from(0), |n, &bit| n.double() + Fq::from(bit))
        };
        let z = value(&out[2 * BITS..]);
        if expected.infinity {
            assert_eq!(z, Fq::from(0));
            assert_eq!(value(&out[..BITS]), Fq::from(0));
            assert_ne!(value(&out[BITS..2 * BITS]), Fq::from(0));
        } else {
            assert_ne!(z, Fq::from(0));
            assert_eq!(out, homogeneous(expected, z));
        }
    };
    let base = homogeneous(p, 7.into());
    check(step(true, true).eval(&gadget::input(&p)), (p + p).into());
    check(step(false, true).eval(&base), (p + p).into());
    let q = G1Affine::from(p + p);
    check(
        step(true, false).eval(&[base.clone(), gadget::input(&q)].concat()),
        (p + q).into(),
    );
    let add = step(false, false);
    for other in [q, p, -p] {
        check(
            add.eval(&[base.clone(), homogeneous(other, 11.into())].concat()),
            (p + other).into(),
        );
    }
}

#[test]
#[ignore = "evaluates billions of Boolean gates"]
fn membership() {
    use ark_ff::UniformRand;
    let mut rng = ark_std::test_rng();
    let valid = crate::checked_fixture().2.a;
    let torsion = G1Affine::new_unchecked(0.into(), 2.into());
    let mixed = G1Affine::from(valid + torsion);
    let mut counts = None;
    for p in [
        valid,
        -valid,
        G1Affine::rand(&mut rng),
        torsion,
        mixed,
        G1Affine::identity(),
        G1Affine::new_unchecked(0.into(), 1.into()),
    ] {
        let expected =
            if !p.infinity && p.is_on_curve() && p.is_in_correct_subgroup_assuming_on_curve() {
                p
            } else {
                G1Affine::generator()
            };
        let mut gates = 0;
        let mut ands = 0;
        let result = stages(&gadget::input(&p), |c, v| {
            gates += c.gates.len();
            ands += c.ands();
            c.eval(v)
        });
        assert_eq!(
            result,
            gadget::features(&expected)
                .into_iter()
                .flat_map(bits)
                .collect::<Vec<_>>()
        );
        assert_eq!(*counts.get_or_insert((gates, ands)), (gates, ands));
        println!(
            "strict gates={gates} ands={ands} ciphertext_bytes={}",
            16 * ands
        );
    }
}

#[cfg(feature = "strict")]
#[test]
#[ignore = "needs bitcoind and about 8 GB for temporary AND ciphertexts"]
fn garbled_membership() {
    use crate::{garble, reveal_test, setup, vsss, we, Fr, M, N};
    use ark_std::rand::{Rng, SeedableRng};
    use rand_chacha::ChaCha20Rng;
    use std::{
        io::{Read, Seek, Write},
        time::Instant,
    };

    let (vk, public, proof) = crate::checked_fixture();
    let rng = &mut ChaCha20Rng::from_seed([27; 32]);
    let (dealer, dealing) = vsss::deal(BITS, N - M, rng);
    let kept = setup::choose(N, M, rng);
    let opened: Vec<_> = (0..N)
        .filter(|i| !kept.contains(i))
        .map(|i| (i as u64 + 1, dealer.shares(i as u64 + 1)))
        .collect();
    assert!(dealing.verify(&opened, rng));
    let index = kept[0] as u64 + 1;
    let shares = dealer.shares(index);
    let mut file =
        tempfile::tempfile_in(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tmp")).unwrap();
    let mut offset = 0;
    let t = Instant::now();
    let mut scalar = Fr::from(0);
    let (instance, msg) = setup::instance_with(&rng.gen(), &shares, &vk, &public, |r, rng| {
        scalar = r;
        let delta: u128 = rng.gen();
        let zero: Vec<u128> = (0..2 * BITS).map(|_| rng.gen()).collect();
        let ek = garble::Encoding(zero.iter().map(|z| [*z, *z ^ delta]).collect());
        let outputs = stages(&zero, |c, input| {
            let (out, ands) = garble::encode_block(c, offset, delta, input);
            offset += c.gates.len();
            let mut bytes = Vec::with_capacity(16 * ands.len());
            for label in ands {
                bytes.extend_from_slice(&label.to_le_bytes());
            }
            file.write_all(&bytes).unwrap();
            out
        });
        (garble::encode_dre(r, rng, delta, &outputs, vec![]), ek)
    });
    let size = file.metadata().unwrap().len();
    println!(
        "AND bytes={size} detached instance bytes={} generation={:?}",
        instance.to_bytes().len(),
        t.elapsed()
    );
    let (got, revealed) =
        reveal_test::mine(&dealer, &dealing, &setup::digits(&gadget::input(&proof.a)));
    let secrets =
        vsss::interpolate(index, &reveal_test::selected(&got, &opened), &revealed).unwrap();
    for (point, expected) in [
        (proof.a, proof.a),
        (
            G1Affine::new_unchecked(0.into(), 2.into()),
            G1Affine::generator(),
        ),
    ] {
        let t = Instant::now();
        let input = gadget::input(&point);
        let selected: Vec<_> = setup::digits(&input)
            .iter()
            .zip(&shares)
            .map(|(d, s)| s[*d as usize])
            .collect();
        let labels = if point == proof.a {
            assert_eq!(secrets, selected);
            instance.labels(&input, &secrets)
        } else {
            instance.labels(&input, &selected)
        };
        let wires: Vec<_> = input.iter().copied().zip(labels).collect();
        file.rewind().unwrap();
        let mut gate = 0;
        let decoded = stages(&wires, |c, block| {
            let mut bytes = vec![0; 16 * c.ands()];
            file.read_exact(&mut bytes).unwrap();
            let ands: Vec<_> = bytes
                .as_chunks::<16>()
                .0
                .iter()
                .copied()
                .map(u128::from_le_bytes)
                .collect();
            let (values, labels): (Vec<_>, Vec<_>) = block.iter().copied().unzip();
            let out = garble::eval_block(c, gate, &ands, &values, &labels);
            gate += c.gates.len();
            out
        });
        assert_eq!(offset, gate);
        assert_eq!(file.stream_position().unwrap(), size);
        let result = garble::eval_dre(&instance.gc, &decoded);
        assert_eq!(result, expected * scalar);
        let recovered = we::decrypt(&instance.ct, &result, &proof);
        assert_eq!(recovered == msg, point == proof.a);
        assert_eq!(instance.is_msg(&recovered), point == proof.a);
        println!("evaluation={:?} accepted={}", t.elapsed(), point == proof.a);
    }
}
