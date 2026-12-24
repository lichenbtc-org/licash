include!(concat!(env!("OUT_DIR"), "/modules.rs"));

#[cfg(all(feature = "bls", not(feature = "strict")))]
mod cofactor;

#[cfg(all(test, feature = "reveal"))]
mod reveal_test;

#[cfg(all(test, feature = "bls"))]
mod subgroup;

#[cfg(feature = "bls")]
use ark_bls12_381::{Bls12_381 as Curve, Fr};
#[cfg(not(feature = "bls"))]
use ark_bn254::{Bn254 as Curve, Fr};
use ark_groth16::{Groth16, Proof, VerifyingKey};
use ark_serialize::Valid;
use rand_chacha::ChaCha20Rng;
use rand_core::{RngCore, SeedableRng};
use std::{
    fs,
    io::{self, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    time::{Duration, Instant},
};

type Fixture = (VerifyingKey<Curve>, Vec<Fr>, Proof<Curve>);

#[cfg(not(feature = "bls"))]
fn fixture() -> Fixture {
    use ark_relations::{lc, r1cs::*};
    struct Square;
    impl ConstraintSynthesizer<Fr> for Square {
        fn generate_constraints(self, cs: ConstraintSystemRef<Fr>) -> Result<()> {
            let x = cs.new_witness_variable(|| Ok(Fr::from(3)))?;
            let y = cs.new_input_variable(|| Ok(Fr::from(9)))?;
            cs.enforce_constraint(lc!() + x, lc!() + x, lc!() + y)
        }
    }
    let rng = &mut ChaCha20Rng::from_seed([42; 32]);
    let pk = Groth16::<Curve>::generate_random_parameters_with_reduction(Square, rng).unwrap();
    let proof = Groth16::<Curve>::create_random_proof_with_reduction(Square, &pk, rng).unwrap();
    (pk.vk, vec![Fr::from(9)], proof)
}

#[cfg(feature = "bls")]
fn fixture() -> Fixture {
    use ark_bls12_381::{G1Affine, G2Affine};
    use ark_ff::PrimeField;
    use ark_serialize::CanonicalDeserialize;
    use sha2::{Digest, Sha256};
    let key: &[u8; 732] = include_bytes!("groth16_vk.bin");
    assert_eq!(key[432..436], 6u32.to_be_bytes());
    assert_eq!(key[724..], [0; 8]);
    let g1 = |bytes: &[u8]| G1Affine::deserialize_compressed(bytes).unwrap();
    let g2 = |bytes: &[u8]| G2Affine::deserialize_compressed(bytes).unwrap();
    let vk = VerifyingKey {
        alpha_g1: g1(&key[..48]),
        beta_g2: g2(&key[96..192]),
        gamma_g2: g2(&key[192..288]),
        delta_g2: g2(&key[336..432]),
        gamma_abc_g1: key[436..724]
            .as_chunks::<48>()
            .0
            .iter()
            .map(|p| g1(p))
            .collect(),
    };
    let mut digest = Sha256::digest([55, 0, 0, 0, 89, 0, 0, 0]);
    digest[0] &= 31;
    let scalar = |s| Fr::from_be_bytes_mod_order(&hex::decode(s).unwrap());
    let public = vec![
        scalar("007060dbfebf63b4021307cec5fc2935d3c6c93d4c3328b7ee9b2cd2562b68eb"),
        Fr::from_be_bytes_mod_order(&digest),
        Fr::from(0),
        scalar("002f850ee998974d6cc00e50cd0814b098c05bfade466d28573240d057f25352"),
        Fr::from(0),
    ];
    let seal: &[u8; 384] = include_bytes!("groth16_proof.bin");
    (vk, public, decode(seal).unwrap())
}

#[cfg(feature = "bls")]
fn decode(seal: &[u8; 384]) -> Option<Proof<Curve>> {
    use ark_serialize::{CanonicalDeserialize, CanonicalSerialize};
    let proof = Proof::<Curve>::deserialize_uncompressed(&seal[..]).ok()?;
    proof.check().ok()?;
    let mut canonical = Vec::new();
    proof.serialize_uncompressed(&mut canonical).ok()?;
    (canonical == seal[..] && !proof.a.infinity).then_some(proof)
}

fn checked_fixture() -> Fixture {
    let (vk, public, proof) = fixture();
    vk.check().unwrap();
    proof.check().unwrap();
    let pvk = ark_groth16::prepare_verifying_key(&vk);
    let verify = |inputs: &[Fr]| Groth16::<Curve>::verify_proof(&pvk, &proof, inputs).unwrap();
    assert!(verify(&public));
    let mut wrong = public.clone();
    wrong[0] += Fr::from(1);
    assert!(!verify(&wrong));
    (vk, public, proof)
}

#[test]
fn verifies_fixture() {
    checked_fixture();
}

#[cfg(feature = "bls")]
#[test]
fn rejects_invalid_proof_inputs() {
    let mut seal = *include_bytes!("groth16_proof.bin");
    seal[..96].fill(0);
    seal[95] = 2;
    let p = ark_bls12_381::G1Affine::new_unchecked(0.into(), 2.into());
    assert!(p.is_on_curve() && !p.is_in_correct_subgroup_assuming_on_curve());
    assert!(decode(&seal).is_none());
    let raw = gadget::circuit().eval(&gadget::input(&p));
    assert_eq!(
        &raw[..2 * field::BITS],
        gadget::input(&p),
        "the Boolean gadget alone does not enforce subgroup membership"
    );
    seal[95] = 1;
    assert!(decode(&seal).is_none());
    seal[..96].fill(0);
    seal[0] = 0x40;
    assert!(decode(&seal).is_none());
    seal[..96].fill(0xff);
    assert!(decode(&seal).is_none());
}

fn transfer(bytes: &[u8], path: &Path) -> io::Result<u64> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut socket = TcpStream::connect(listener.local_addr()?)?;
    let mut receiver = listener.accept()?.0;
    let mut file = fs::File::create_new(path)?;
    std::thread::scope(|s| {
        let sender = s.spawn(move || socket.write_all(bytes));
        let n = io::copy(&mut receiver, &mut file);
        drop(receiver);
        sender.join().unwrap()?;
        let n = n?;
        assert_eq!(n, bytes.len() as u64);
        Ok(n)
    })
}

const N: usize = 78;
const M: usize = 10;

fn main() -> io::Result<()> {
    let start = Instant::now();
    let (vk, public, proof) = checked_fixture();
    let bits = gadget::input(&we::pi1(&proof));
    let digits = setup::digits(&bits);
    let c = gadget::circuit();
    println!(
        "digits={} gates={} ands={}",
        digits.len(),
        c.gates.len(),
        c.ands()
    );
    let rng = &mut ChaCha20Rng::from_seed([7; 32]);
    let (dealer, _) = vsss::deal(setup::DIGITS, N - M, rng);
    let mut seeds = [[0; 32]; N];
    let mut commitments = Vec::new();
    let mut generation = Duration::ZERO;
    for (i, seed) in seeds.iter_mut().enumerate() {
        rng.fill_bytes(seed);
        let shares = dealer.shares(i as u64 + 1);
        let t = Instant::now();
        let (instance, _) = setup::instance(seed, &shares, &vk, &public);
        generation += t.elapsed();
        commitments.push(instance.commitment());
    }
    println!("generation={generation:?} n={N}");
    let kept = setup::choose(N, M, rng);
    let mut opened = Vec::new();
    for i in (0..N).filter(|i| !kept.contains(i)) {
        let x = i as u64 + 1;
        let shares = dealer.shares(x);
        assert!(setup::check_opened(
            &commitments[i],
            &seeds[i],
            &shares,
            &vk,
            &public
        ));
        let selected = shares
            .iter()
            .zip(&digits)
            .map(|(s, d)| s[*d as usize])
            .collect();
        opened.push((x, selected));
    }
    assert_eq!(opened.len(), N - M);
    let revealed: Vec<_> = digits
        .iter()
        .enumerate()
        .map(|(j, d)| dealer.reveal(j, *d))
        .collect();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../tmp/kept-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let mut transferred = 0;
    let mut stored = 0;
    let mut evaluation = Duration::ZERO;
    for &i in &kept {
        let x = i as u64 + 1;
        let (instance, msg) = setup::instance(&seeds[i], &dealer.shares(x), &vk, &public);
        assert_eq!(instance.commitment(), commitments[i]);
        let bytes = instance.to_bytes();
        println!(
            "index={x} bytes={} fits={}",
            bytes.len(),
            bytes.len() <= 64 * 1024 * 1024
        );
        drop(instance);
        let path = dir.join(i.to_string());
        transferred += transfer(&bytes, &path)?;
        drop(bytes);
        stored += path.metadata()?.len();
        let instance = setup::Instance::from_bytes(&fs::read(path)?).unwrap();
        assert_eq!(instance.commitment(), commitments[i]);
        let t = Instant::now();
        let result = setup::kept_msg(&instance, x, &opened, &revealed, &bits, &proof).unwrap();
        evaluation += t.elapsed();
        assert_eq!(result, msg);
    }
    assert_eq!(stored, transferred);
    println!(
        "evaluation={evaluation:?} m={M} transferred={transferred} stored={stored} elapsed={:?}",
        start.elapsed()
    );
    for i in kept {
        fs::remove_file(dir.join(i.to_string()))?;
    }
    fs::remove_dir(dir)?;
    let status = fs::read_to_string("/proc/self/status")?;
    println!(
        "{}",
        status.lines().find(|l| l.starts_with("VmHWM:")).unwrap()
    );
    Ok(())
}
