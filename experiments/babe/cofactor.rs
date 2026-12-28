use ark_bls12_381::{Config, Fq, Fr, G1Affine, G1Projective};
use ark_ec::bls12::Bls12Config;
use ark_ff::{BigInteger, PrimeField, UniformRand};
use ark_std::rand::Rng;

const H_EFF: u64 = {
    assert!(Config::X_IS_NEGATIVE && Config::X.len() == 1);
    1 + Config::X[0]
};
pub(crate) const SCALARS: usize = Fr::MODULUS_BIT_SIZE as usize + H_EFF.ilog2() as usize + 1;

/// Keep the witness encryption scalar r in Fr. Only the DRE uses the integer
/// lift h_eff * s, with s = r / h_eff in Fr and h_eff = 1 - z as in G1 clear_cofactor.
pub(crate) fn scalar_bits(r: Fr) -> Vec<bool> {
    let s = r / Fr::from(H_EFF);
    let (low, high) = s.into_bigint().mul(&H_EFF.into());
    let mut bits = low.to_bits_le();
    bits.extend(high.to_bits_le());
    assert!(!bits[SCALARS..].contains(&true));
    bits.truncate(SCALARS);
    bits
}

/// Sample finite curve points without the cofactor clearing in G1Affine::rand.
pub(crate) fn sample_point(rng: &mut impl Rng) -> G1Projective {
    loop {
        if let Some(p) = G1Affine::get_point_from_x_unchecked(Fq::rand(rng), rng.gen()) {
            return p.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{field, gadget, garble, setup, we};
    use ark_ec::{AffineRepr, CurveGroup};
    use ark_ff::{AdditiveGroup, BigInt, Zero};
    use rand_chacha::ChaCha20Rng;
    use rand_core::SeedableRng;

    #[test]
    fn integer_lift_is_exact_and_preserves_the_we_scalar() {
        let rng = &mut ChaCha20Rng::seed_from_u64(18);
        let h = Fr::from(H_EFF);
        assert_eq!(SCALARS, 319);
        assert!(scalar_bits(-h)[318]);
        let one = Fr::from(1);
        for s in [Fr::from(0), one, -one, one / h, -one / h]
            .into_iter()
            .chain((0..32).map(|_| Fr::rand(rng)))
        {
            let r = h * s;
            let bits = scalar_bits(r);
            assert_eq!(bits.len(), SCALARS);
            let wide = BigInt::<5>::from_bits_le(&bits);
            let expected = BigInt::<5>::from_bits_le(&s.into_bigint().to_bits_le());
            assert_eq!(wide, expected.mul_low(&H_EFF.into()));
            assert_eq!(Fr::from_le_bytes_mod_order(&wide.to_bytes_le()), r);
        }
    }

    #[test]
    fn masks_cover_the_curve_and_cancel() {
        let rng = &mut ChaCha20Rng::seed_from_u64(19);
        let masks = garble::masks(rng);
        assert_eq!(masks.len(), SCALARS);
        assert!(masks.iter().all(|p| p.is_on_curve() && !p.is_zero()));
        assert!(masks
            .iter()
            .any(|p| !p.is_in_correct_subgroup_assuming_on_curve()));
        let sum = masks
            .iter()
            .rev()
            .fold(G1Projective::zero(), |acc, p| acc.double() + p);
        assert!(sum.is_zero());
    }

    #[test]
    fn garbling_preserves_the_proof_point_and_removes_torsion() {
        use ark_serialize::CanonicalSerialize;

        let (vk, public, proof) = crate::checked_fixture();
        let rng = &mut ChaCha20Rng::seed_from_u64(20);
        let r = -Fr::from(H_EFF);
        let (gc, ek) = garble::garble(r, rng);
        let eval = |bits: &[bool]| garble::evaluate(&gc, bits, &ek.encode(bits));
        let valid = eval(&gadget::input(&proof.a));
        assert_eq!(valid, proof.a * r);
        let msg = rng.gen();
        let ct = we::encrypt(&vk, &public, &msg, r);
        assert_eq!(we::decrypt(&ct, &valid, &proof), msg);

        let torsion = G1Affine::new_unchecked(0.into(), 2.into());
        let mixed = (proof.a + torsion).into_affine();
        assert_eq!(eval(&gadget::input(&mixed)), valid);
        assert!(eval(&gadget::input(&torsion)).is_zero());
        let mut seal = *include_bytes!("groth16_proof.bin");
        mixed.serialize_uncompressed(&mut seal[..96]).unwrap();
        assert!(crate::decode(&seal).is_none());

        let mut noncanonical = gadget::input(&torsion);
        noncanonical[..field::BITS].copy_from_slice(&Fq::MODULUS.to_bits_le()[..field::BITS]);
        assert_eq!(eval(&noncanonical), G1Affine::generator() * r);
    }

    #[test]
    fn random_curve_input_matches_native_projection() {
        let rng = &mut ChaCha20Rng::seed_from_u64(22);
        let s = Fr::rand(rng);
        let (gc, ek) = garble::garble(Fr::from(H_EFF) * s, rng);
        let p = sample_point(rng).into_affine();
        assert!(!p.is_in_correct_subgroup_assuming_on_curve());
        let bits = gadget::input(&p);
        let result = garble::evaluate(&gc, &bits, &ek.encode(&bits));
        assert_eq!(result, p.clear_cofactor() * s);
    }

    #[test]
    fn kept_instance_fits_and_rejects_the_previous_shape() {
        let (vk, public, _) = crate::checked_fixture();
        let shares = vec![[[0; 32]; setup::VALUES]; setup::DIGITS];
        let seed = [21; 32];
        let (mut instance, _) = setup::instance(&seed, &shares, &vk, &public);
        let commitment = instance.commitment();
        assert!(setup::check_opened(
            &commitment,
            &seed,
            &shares,
            &vk,
            &public
        ));
        let bytes = instance.to_bytes();
        assert!(bytes.len() <= 64 * 1024 * 1024);
        assert_eq!(
            setup::Instance::from_bytes(&bytes).unwrap().commitment(),
            commitment
        );
        drop(bytes);
        let old_rows = Fr::MODULUS_BIT_SIZE as usize;
        instance.gc.constant.truncate(old_rows);
        instance.gc.dre.truncate(old_rows * 8 * field::BITS);
        assert!(!instance.has_shape());
        assert!(setup::Instance::from_bytes(&instance.to_bytes()).is_none());
    }
}
