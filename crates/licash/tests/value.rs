//! Value-note credentials: `docs/value-notes.md`, `licash::value`.

use k256::elliptic_curve::hash2curve::{ExpandMsgXmd, GroupDigest};
use k256::{ProjectivePoint, Scalar, Secp256k1};
use licash::crypto::{random_scalar, Point, ScalarBytes};
use licash::value::*;
use sha2::Sha256;

// Under one module whose path holds "value": `cargo test -p licash value` runs them.
mod value_notes {
    use super::*;

    const CTX: [u8; 32] = [7; 32];
    const OTHER_CTX: [u8; 32] = [8; 32];

    fn key() -> IssuerKey {
        IssuerKey::from_seed(&[42; 32])
    }

    fn other_key() -> IssuerKey {
        IssuerKey::from_seed(&[43; 32])
    }

    fn opening(v: u64, tag: u8) -> Opening {
        Opening {
            v,
            owner: [tag; 32],
            hold: [tag ^ 0x80; 32],
            s: random_scalar(),
        }
    }

    fn noted(key: &IssuerKey, ctx: &[u8; 32], index: u32, op: &Opening) -> Note {
        let issued = key.issue(ctx, index, &op.commitment(key.keyset())).unwrap();
        Note {
            opening: op.clone(),
            issued,
        }
    }

    fn point(p: &ProjectivePoint) -> Point {
        Point::from_projective(p)
    }

    fn double(p: &Point) -> Point {
        point(&(p.to_projective().unwrap() * Scalar::from(2u64)))
    }

    // ---------------------------------------------------------------------------
    // Constants and keysets
    // ---------------------------------------------------------------------------

    #[test]
    fn h_is_the_pinned_hash_to_curve() {
        let p = Secp256k1::hash_from_bytes::<ExpandMsgXmd<Sha256>>(&[H_MESSAGE], &[H_DST]).unwrap();
        assert_eq!(point(&p).0, H_BYTES);
    }

    #[test]
    fn a_keyset_is_deterministic_and_distinct_per_seed() {
        let (a, b) = (key(), key());
        assert_eq!(a.keyset().id(), b.keyset().id());
        assert_ne!(a.keyset().id(), other_key().keyset().id());
        assert_eq!(a.keyset().to_bytes(), b.keyset().to_bytes());
        let ks = a.keyset();
        assert_eq!(&Keyset::from_bytes(&ks.to_bytes()).unwrap(), ks);
        // A byte of the encoding changes the id.
        let mut bytes = ks.to_bytes();
        bytes[40] ^= 1;
        if let Ok(other) = Keyset::from_bytes(&bytes) {
            assert_ne!(other.id(), ks.id());
        }
    }

    #[test]
    fn a_keyset_refuses_an_identity_point() {
        let ks = *key().keyset();
        let zero = Point([0; 33]);
        assert!(Keyset::new(&zero, &ks.xr(), &ks.xv(), &ks.xm()).is_err());
        assert!(Keyset::new(&ks.x0(), &zero, &ks.xv(), &ks.xm()).is_err());
        assert!(Keyset::new(&ks.x0(), &ks.xr(), &zero, &ks.xm()).is_err());
        assert!(Keyset::new(&ks.x0(), &ks.xr(), &ks.xv(), &zero).is_err());
        Keyset::new(&ks.x0(), &ks.xr(), &ks.xv(), &ks.xm()).unwrap();
    }

    // ---------------------------------------------------------------------------
    // Issuance
    // ---------------------------------------------------------------------------

    #[test]
    fn issue_roundtrip() {
        let key = key();
        let op = opening(123_456, 1);
        let note = noted(&key, &CTX, 3, &op);
        note.issued.verify(key.keyset(), &CTX, 3, &op).unwrap();
        // The MAC is (U, V' - s U) with V = (x0 + xr + v xv + m xm) U.
        let mac = note.mac().unwrap();
        assert_ne!(mac.u.0, [0; 33]);
        assert_eq!(&mac.u, note.issued.u());
    }

    #[test]
    fn repeated_issuance_refreshes_both_proofs_and_preserves_the_mac() {
        let key = key();
        let ks = key.keyset();
        let op = opening(42, 1);
        let c = op.commitment(ks);
        let t = random_scalar();
        let t_pt = point(&(ProjectivePoint::GENERATOR * t));
        let plain = key.issue(&CTX, 3, &c).unwrap();
        let sealed = key.seal(&CTX, 3, &c, &t).unwrap();
        let again = key.issue(&CTX, 3, &c).unwrap();
        let resealed = key.seal(&CTX, 3, &c, &t).unwrap();
        assert_ne!(plain, again);
        assert_ne!(sealed.proof, resealed.proof);
        assert_eq!(sealed.v_tilde, resealed.v_tilde);
        for packet in [sealed, resealed] {
            packet.verify(ks, &CTX, 3, &c, &t_pt).unwrap();
        }
        for answer in [plain, again, sealed.open(&t), resealed.open(&t)] {
            answer.verify(ks, &CTX, 3, &op).unwrap();
            assert_eq!(answer.u(), plain.u());
            assert_eq!(answer.v_prime().unwrap(), plain.v_prime().unwrap());
        }
    }

    #[test]
    fn issue_rejects_any_altered_statement_field() {
        let key = key();
        let ks = key.keyset();
        let op = opening(5_000, 1);
        let note = noted(&key, &CTX, 3, &op);
        let Issued::Plain { u, v_prime, proof } = note.issued else {
            panic!("plain");
        };
        let check = |ks: &Keyset, ctx: &[u8; 32], index: u32, issued: &Issued, op: &Opening| {
            issued.verify(ks, ctx, index, op)
        };
        // C: another amount, owner, hold or blinding.
        for other in [
            Opening {
                v: 5_001,
                ..op.clone()
            },
            Opening {
                owner: [9; 32],
                ..op.clone()
            },
            Opening {
                hold: [9; 32],
                ..op.clone()
            },
            Opening {
                s: random_scalar(),
                ..op.clone()
            },
        ] {
            assert!(check(ks, &CTX, 3, &note.issued, &other).is_err());
        }
        // U and V'.
        let with_u = Issued::Plain {
            u: double(&u),
            v_prime,
            proof,
        };
        assert!(check(ks, &CTX, 3, &with_u, &op).is_err());
        let with_v = Issued::Plain {
            u,
            v_prime: double(&v_prime),
            proof,
        };
        assert!(check(ks, &CTX, 3, &with_v, &op).is_err());
        // Keyset, context, index.
        assert!(check(other_key().keyset(), &CTX, 3, &note.issued, &op).is_err());
        assert!(check(ks, &OTHER_CTX, 3, &note.issued, &op).is_err());
        assert!(check(ks, &CTX, 4, &note.issued, &op).is_err());
        // A proof with a changed response.
        let mut bad = proof;
        bad.s_u = ScalarBytes::from_scalar(&(bad.s_u.to_scalar().unwrap() + Scalar::ONE));
        let with_proof = Issued::Plain {
            u,
            v_prime,
            proof: bad,
        };
        assert!(check(ks, &CTX, 3, &with_proof, &op).is_err());
    }

    #[test]
    fn a_scaled_mac_with_the_same_opening_is_rejected() {
        let key = key();
        let op = opening(77, 2);
        let note = noted(&key, &CTX, 0, &op);
        let Issued::Plain { u, v_prime, proof } = note.issued else {
            panic!("plain");
        };
        let c = Scalar::from(5u64);
        let scale = |p: &Point| point(&(p.to_projective().unwrap() * c));
        let scaled = Issued::Plain {
            u: scale(&u),
            v_prime: scale(&v_prime),
            proof,
        };
        assert!(scaled.verify(key.keyset(), &CTX, 0, &op).is_err());
    }

    #[test]
    fn an_identity_u_is_rejected() {
        let key = key();
        let op = opening(77, 2);
        let note = noted(&key, &CTX, 0, &op);
        let Issued::Plain { v_prime, proof, .. } = note.issued else {
            panic!("plain");
        };
        let zero = Point([0; 33]);
        let issued = Issued::Plain {
            u: zero,
            v_prime,
            proof,
        };
        assert!(issued.verify(key.keyset(), &CTX, 0, &op).is_err());
        // The hub issues nothing for an identity commitment, and showing a note
        // whose U is the identity fails.
        assert!(key.issue(&CTX, 0, &zero).is_err());
        let forged = Note {
            opening: op,
            issued,
        };
        assert!(show(key.keyset(), &CTX, 0, &forged).is_err());
        // A shown note with U* = 0 is refused by the hub.
        let op = opening(10, 3);
        let note = noted(&key, &CTX, 0, &op);
        let (mut shown, _) = show(key.keyset(), &CTX, 0, &note).unwrap();
        shown.u_star = zero;
        assert!(shown.verify(&key, &CTX, 0, &op.m()).is_err());
    }

    #[test]
    fn the_nonce_is_deterministic_and_bound_to_its_statement() {
        let key = key();
        let c = opening(10, 1).commitment(key.keyset());
        let first = key.issue(&CTX, 0, &c).unwrap();
        let again = key.issue(&CTX, 0, &c).unwrap();
        assert_eq!(first.u(), again.u());
        assert_eq!(first.v_prime().unwrap(), again.v_prime().unwrap());
        let other_c = opening(10, 2).commitment(key.keyset());
        assert_ne!(first.u(), key.issue(&CTX, 0, &other_c).unwrap().u());
        assert_ne!(first.u(), key.issue(&CTX, 1, &c).unwrap().u());
        assert_ne!(first.u(), key.issue(&OTHER_CTX, 0, &c).unwrap().u());
        assert_ne!(first.u(), other_key().issue(&CTX, 0, &c).unwrap().u());
    }

    // ---------------------------------------------------------------------------
    // Seals
    // ---------------------------------------------------------------------------

    #[test]
    fn seal_roundtrip() {
        let key = key();
        let ks = key.keyset();
        let op = opening(31_337, 4);
        let c = op.commitment(ks);
        let t = random_scalar();
        let t_pt = point(&(ProjectivePoint::GENERATOR * t));
        let sealed = key.seal(&CTX, 2, &c, &t).unwrap();
        sealed.verify(ks, &CTX, 2, &c, &t_pt).unwrap();
        // Released, it opens to the issuance of C, and anyone checks it.
        let opened = sealed.open(&t);
        opened.verify(ks, &CTX, 2, &op).unwrap();
        let plain = key.issue(&CTX, 2, &c).unwrap();
        assert_eq!(opened.u(), plain.u());
        assert_eq!(opened.v_prime().unwrap(), plain.v_prime().unwrap());
        // It is a note like any other.
        let note = Note {
            opening: op.clone(),
            issued: opened,
        };
        let (shown, _) = show(ks, &CTX, 0, &note).unwrap();
        shown.verify(&key, &CTX, 0, &op.m()).unwrap();
    }

    #[test]
    fn seal_rejects_any_altered_statement_field() {
        let key = key();
        let ks = key.keyset();
        let op = opening(31_337, 4);
        let c = op.commitment(ks);
        let t = random_scalar();
        let t_pt = point(&(ProjectivePoint::GENERATOR * t));
        let sealed = key.seal(&CTX, 2, &c, &t).unwrap();
        let other_c = opening(31_338, 4).commitment(ks);
        let other_t = point(&(ProjectivePoint::GENERATOR * random_scalar()));
        assert!(sealed.verify(ks, &CTX, 2, &other_c, &t_pt).is_err());
        assert!(sealed.verify(ks, &CTX, 2, &c, &other_t).is_err());
        assert!(sealed
            .verify(other_key().keyset(), &CTX, 2, &c, &t_pt)
            .is_err());
        assert!(sealed.verify(ks, &OTHER_CTX, 2, &c, &t_pt).is_err());
        assert!(sealed.verify(ks, &CTX, 3, &c, &t_pt).is_err());
        let altered = Sealed {
            u: double(&sealed.u),
            ..sealed
        };
        assert!(altered.verify(ks, &CTX, 2, &c, &t_pt).is_err());
        let altered = Sealed {
            v_tilde: double(&sealed.v_tilde),
            ..sealed
        };
        assert!(altered.verify(ks, &CTX, 2, &c, &t_pt).is_err());
        assert!(sealed.verify(ks, &CTX, 2, &c, &Point([0; 33])).is_err());
        // A wrong t opens to a MAC that does not verify.
        assert!(sealed
            .open(&random_scalar())
            .verify(ks, &CTX, 2, &op)
            .is_err());
    }

    #[test]
    fn a_sealed_mac_is_not_an_issued_one_before_t_is_known() {
        let key = key();
        let ks = key.keyset();
        let op = opening(900, 5);
        let c = op.commitment(ks);
        let t = random_scalar();
        let t_pt = point(&(ProjectivePoint::GENERATOR * t));
        let sealed = key.seal(&CTX, 0, &c, &t).unwrap();
        // It verifies as sealed only.
        sealed.verify(ks, &CTX, 0, &c, &t_pt).unwrap();
        // Ṽ in V' place, under the seal's responses as an issuance proof.
        let p = sealed.proof;
        let as_issued = Issued::Plain {
            u: sealed.u,
            v_prime: sealed.v_tilde,
            proof: IssueProof {
                e: p.e,
                s_x: p.s_x,
                s_u: p.s_u,
            },
        };
        assert!(as_issued.verify(ks, &CTX, 0, &op).is_err());
        // And a note holding it does not show: the hub's Z is wrong.
        let note = Note {
            opening: op.clone(),
            issued: as_issued,
        };
        let (shown, _) = show(ks, &CTX, 0, &note).unwrap();
        assert!(shown.verify(&key, &CTX, 0, &op.m()).is_err());
    }

    // ---------------------------------------------------------------------------
    // Public amounts
    // ---------------------------------------------------------------------------

    #[test]
    fn public_amount_roundtrip_and_rejections() {
        let key = key();
        let ks = key.keyset();
        let op = opening(21_000, 6);
        let c = op.commitment(ks);
        let proof = public_prove(ks, &CTX, 1, &op);
        public_verify(ks, &CTX, 1, 21_000, &c, &proof).unwrap();
        assert!(public_verify(ks, &CTX, 1, 21_001, &c, &proof).is_err());
        assert!(public_verify(
            ks,
            &CTX,
            1,
            21_000,
            &opening(21_000, 7).commitment(ks),
            &proof
        )
        .is_err());
        assert!(public_verify(other_key().keyset(), &CTX, 1, 21_000, &c, &proof).is_err());
        assert!(public_verify(ks, &OTHER_CTX, 1, 21_000, &c, &proof).is_err());
        assert!(public_verify(ks, &CTX, 2, 21_000, &c, &proof).is_err());
        // A prover who claims another amount for the same C has no proof.
        let lie = Opening {
            v: 20_999,
            ..op.clone()
        };
        let lying = public_prove(ks, &CTX, 1, &lie);
        assert!(public_verify(ks, &CTX, 1, 20_999, &c, &lying).is_err());
        // The public amount issues like any: its note shows.
        let issued = key.issue(&CTX, 1, &c).unwrap();
        issued.verify(ks, &CTX, 1, &op).unwrap();
    }

    // ---------------------------------------------------------------------------
    // Range
    // ---------------------------------------------------------------------------

    #[test]
    fn range_roundtrip() {
        let key = key();
        let ks = key.keyset();
        for v in [0u64, 1, 2, 1_000_000, (1 << 47) + 12345, (1 << 48) - 1] {
            let op = opening(v, 1);
            let c = op.commitment(ks);
            let proof = range_prove(ks, &CTX, 2, &op).unwrap();
            range_verify(ks, &CTX, 2, &c, &proof).unwrap();
        }
    }

    #[test]
    fn range_refuses_an_amount_of_48_bits_or_more() {
        let key = key();
        let ks = key.keyset();
        assert!(range_prove(ks, &CTX, 0, &opening(1 << 48, 1)).is_err());
        assert!(range_prove(ks, &CTX, 0, &opening(u64::MAX, 1)).is_err());
        // The proof of the amount's low 48 bits is for another commitment.
        let op = opening((1 << 48) + 5, 1);
        let low = Opening { v: 5, ..op.clone() };
        let proof = range_prove(ks, &CTX, 0, &low).unwrap();
        assert!(range_verify(ks, &CTX, 0, &op.commitment(ks), &proof).is_err());
    }

    #[test]
    fn range_rejects_any_altered_statement_field() {
        let key = key();
        let ks = key.keyset();
        let op = opening(424_242, 1);
        let c = op.commitment(ks);
        let proof = range_prove(ks, &CTX, 2, &op).unwrap();
        assert!(range_verify(ks, &CTX, 2, &opening(424_242, 2).commitment(ks), &proof).is_err());
        assert!(range_verify(other_key().keyset(), &CTX, 2, &c, &proof).is_err());
        assert!(range_verify(ks, &OTHER_CTX, 2, &c, &proof).is_err());
        assert!(range_verify(ks, &CTX, 3, &c, &proof).is_err());
        // A flipped bit anywhere in the proof's bytes.
        let bytes = proof.to_bytes();
        for at in [1, 40, 70, 100, 500, 3000, bytes.len() - 1] {
            let mut altered = bytes.clone();
            altered[at] ^= 1;
            let parsed = RangeProof::from_bytes(&altered);
            assert!(parsed.map_or(true, |p| range_verify(ks, &CTX, 2, &c, &p).is_err()));
        }
    }

    #[test]
    fn a_range_proof_has_one_length_and_one_version() {
        let key = key();
        let ks = key.keyset();
        let op = opening(5, 1);
        let bytes = range_prove(ks, &CTX, 0, &op).unwrap().to_bytes();
        assert_eq!(bytes.len(), RANGE_PROOF_BYTES);
        assert_eq!(bytes[0], 1);
        assert!(RangeProof::from_bytes(&bytes[..bytes.len() - 1]).is_err());
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(RangeProof::from_bytes(&longer).is_err());
        assert!(RangeProof::from_bytes(&[]).is_err());
        let mut other_version = bytes;
        other_version[0] = 2;
        assert!(RangeProof::from_bytes(&other_version).is_err());
    }

    // ---------------------------------------------------------------------------
    // Show
    // ---------------------------------------------------------------------------

    #[test]
    fn show_roundtrip() {
        let key = key();
        let ks = key.keyset();
        let op = opening(4_000, 1);
        let note = noted(&key, &CTX, 0, &op);
        let (shown, rho) = show(ks, &CTX, 5, &note).unwrap();
        // The wrong index is a different statement; the right one is not.
        assert!(shown.verify(&key, &CTX, 6, &op.m()).is_err());
        let d = shown.verify(&key, &CTX, 5, &op.m()).unwrap();
        let want = ks.xv().to_projective().unwrap() * Scalar::from(4_000u64)
            + ProjectivePoint::GENERATOR * rho;
        assert_eq!(d, point(&want));
        // The same note shown twice is two unlinkable presentations.
        let (again, _) = show(ks, &CTX, 5, &note).unwrap();
        again.verify(&key, &CTX, 5, &op.m()).unwrap();
        assert_ne!(shown.u_star, again.u_star);
        assert_ne!(shown.u_star, *note.issued.u());
    }

    #[test]
    fn the_same_mac_with_other_keys_is_rejected() {
        let key = key();
        let ks = key.keyset();
        let op = opening(4_000, 1);
        let note = noted(&key, &CTX, 0, &op);
        // Shown with the owner and hold keys of another note: another m.
        let other = Opening {
            owner: [0x55; 32],
            hold: [0x66; 32],
            ..op.clone()
        };
        let (shown, _) = show(
            ks,
            &CTX,
            0,
            &Note {
                opening: other.clone(),
                issued: note.issued,
            },
        )
        .unwrap();
        assert!(shown.verify(&key, &CTX, 0, &other.m()).is_err());
        // The honest presentation checked against the other note's m.
        let (shown, _) = show(ks, &CTX, 0, &note).unwrap();
        assert!(shown.verify(&key, &CTX, 0, &other.m()).is_err());
        shown.verify(&key, &CTX, 0, &op.m()).unwrap();
    }

    #[test]
    fn a_note_of_another_amount_does_not_show() {
        let key = key();
        let ks = key.keyset();
        let op = opening(4_000, 1);
        let note = noted(&key, &CTX, 0, &op);
        let richer = Opening {
            v: 4_001,
            ..op.clone()
        };
        let (shown, _) = show(
            ks,
            &CTX,
            0,
            &Note {
                opening: richer,
                issued: note.issued,
            },
        )
        .unwrap();
        assert!(shown.verify(&key, &CTX, 0, &op.m()).is_err());
    }

    #[test]
    fn show_rejects_any_altered_statement_field() {
        let key = key();
        let ks = key.keyset();
        let op = opening(4_000, 1);
        let note = noted(&key, &CTX, 0, &op);
        let (shown, _) = show(ks, &CTX, 5, &note).unwrap();
        let m = op.m();
        assert!(shown.verify(&key, &OTHER_CTX, 5, &m).is_err());
        assert!(shown.verify(&key, &CTX, 6, &m).is_err());
        assert!(shown.verify(&other_key(), &CTX, 5, &m).is_err());
        assert!(shown.verify(&key, &CTX, 5, &(m + Scalar::ONE)).is_err());
        for altered in [
            Shown {
                u_star: double(&shown.u_star),
                ..shown
            },
            Shown {
                c_v_big: double(&shown.c_v_big),
                ..shown
            },
            Shown {
                c_v: double(&shown.c_v),
                ..shown
            },
            Shown {
                d: double(&shown.d),
                ..shown
            },
        ] {
            assert!(altered.verify(&key, &CTX, 5, &m).is_err());
        }
    }

    // ---------------------------------------------------------------------------
    // Balance
    // ---------------------------------------------------------------------------

    struct Branch {
        ds: Vec<Point>,
        rhos: Vec<Scalar>,
        outs: Vec<Opening>,
    }

    fn branch(key: &IssuerKey, inputs: &[u64], outputs: &[u64]) -> Branch {
        let ks = key.keyset();
        let (mut ds, mut rhos) = (vec![], vec![]);
        for (i, v) in inputs.iter().enumerate() {
            let op = opening(*v, 10 + i as u8);
            let note = noted(key, &CTX, i as u32, &op);
            let (shown, rho) = show(ks, &CTX, i as u32, &note).unwrap();
            ds.push(shown.verify(key, &CTX, i as u32, &op.m()).unwrap());
            rhos.push(rho);
        }
        let outs = outputs
            .iter()
            .enumerate()
            .map(|(j, v)| opening(*v, 100 + j as u8))
            .collect();
        Branch { ds, rhos, outs }
    }

    fn cs(key: &IssuerKey, outs: &[Opening]) -> Vec<Point> {
        outs.iter().map(|o| o.commitment(key.keyset())).collect()
    }

    #[test]
    fn balance_roundtrip_with_two_inputs_two_outputs_and_a_fee() {
        let key = key();
        let ks = key.keyset();
        let b = branch(&key, &[700, 500], &[900, 190]);
        let proof = balance_prove(ks, &CTX, 0, &b.ds, &b.rhos, &b.outs, 110).unwrap();
        balance_verify(ks, &CTX, 0, &b.ds, &cs(&key, &b.outs), 110, &proof).unwrap();
        // The empty branch with no fee.
        let empty = balance_prove(ks, &CTX, 0, &[], &[], &[], 0).unwrap();
        balance_verify(ks, &CTX, 0, &[], &[], 0, &empty).unwrap();
    }

    #[test]
    fn outputs_exceeding_inputs_do_not_balance() {
        let key = key();
        let ks = key.keyset();
        for (outputs, fee) in [
            ([900u64, 191], 110u64),
            ([1_000, 1_000], 0),
            ([900, 190], 109),
        ] {
            let b = branch(&key, &[700, 500], &outputs);
            let proof = balance_prove(ks, &CTX, 0, &b.ds, &b.rhos, &b.outs, fee).unwrap();
            assert!(balance_verify(ks, &CTX, 0, &b.ds, &cs(&key, &b.outs), fee, &proof).is_err());
        }
        // Giving back less than the inputs is no balance either: nothing is burned.
        let b = branch(&key, &[700, 500], &[900, 189]);
        let proof = balance_prove(ks, &CTX, 0, &b.ds, &b.rhos, &b.outs, 110).unwrap();
        assert!(balance_verify(ks, &CTX, 0, &b.ds, &cs(&key, &b.outs), 110, &proof).is_err());
    }

    #[test]
    fn balance_rejects_any_altered_statement_field() {
        let key = key();
        let ks = key.keyset();
        let b = branch(&key, &[700, 500], &[900, 190]);
        let proof = balance_prove(ks, &CTX, 3, &b.ds, &b.rhos, &b.outs, 110).unwrap();
        let c = cs(&key, &b.outs);
        balance_verify(ks, &CTX, 3, &b.ds, &c, 110, &proof).unwrap();
        assert!(balance_verify(ks, &CTX, 3, &b.ds, &c, 111, &proof).is_err());
        assert!(balance_verify(ks, &CTX, 4, &b.ds, &c, 110, &proof).is_err());
        assert!(balance_verify(ks, &OTHER_CTX, 3, &b.ds, &c, 110, &proof).is_err());
        assert!(balance_verify(other_key().keyset(), &CTX, 3, &b.ds, &c, 110, &proof).is_err());
        let swapped = vec![b.ds[1], b.ds[0]];
        assert!(balance_verify(ks, &CTX, 3, &swapped, &c, 110, &proof).is_err());
        assert!(balance_verify(ks, &CTX, 3, &b.ds[..1], &c, 110, &proof).is_err());
        assert!(balance_verify(ks, &CTX, 3, &b.ds, &c[..1], 110, &proof).is_err());
        let mut other_ds = b.ds.clone();
        other_ds[0] = double(&other_ds[0]);
        assert!(balance_verify(ks, &CTX, 3, &other_ds, &c, 110, &proof).is_err());
    }

    #[test]
    fn balance_enforces_the_branch_limits() {
        let key = key();
        let ks = key.keyset();
        let outs: Vec<Opening> = (0..=MAX_OUTPUTS).map(|i| opening(0, i as u8)).collect();
        assert!(balance_prove(ks, &CTX, 0, &[], &[], &outs, 0).is_err());
        let ds = vec![ks.xv(); MAX_INPUTS + 1];
        let rhos = vec![Scalar::ONE; MAX_INPUTS + 1];
        assert!(balance_prove(ks, &CTX, 0, &ds, &rhos, &[], 0).is_err());
        // A blinding for each input.
        assert!(balance_prove(ks, &CTX, 0, &ds[..1], &[], &[], 0).is_err());
    }

    // ---------------------------------------------------------------------------
    // Encodings and sizes
    // ---------------------------------------------------------------------------

    #[test]
    fn encodings_roundtrip() {
        let key = key();
        let ks = key.keyset();
        let op = opening(31_337, 4);
        let c = op.commitment(ks);
        let t = random_scalar();
        let sealed = key.seal(&CTX, 0, &c, &t).unwrap();
        let plain = key.issue(&CTX, 0, &c).unwrap();
        let opened = sealed.open(&t);
        let note = Note {
            opening: op.clone(),
            issued: plain,
        };
        let (shown, rho) = show(ks, &CTX, 0, &note).unwrap();
        let range = range_prove(ks, &CTX, 0, &op).unwrap();
        let public = public_prove(ks, &CTX, 0, &op);
        let balance = balance_prove(ks, &CTX, 0, &[shown.d], &[rho], &[opening(0, 1)], 0).unwrap();

        assert_eq!(Issued::from_bytes(&plain.to_bytes()).unwrap(), plain);
        assert_eq!(Issued::from_bytes(&opened.to_bytes()).unwrap(), opened);
        assert_eq!(Sealed::from_bytes(&sealed.to_bytes()).unwrap(), sealed);
        assert_eq!(Shown::from_bytes(&shown.to_bytes()).unwrap(), shown);
        assert_eq!(RangeProof::from_bytes(&range.to_bytes()).unwrap(), range);
        assert_eq!(PublicProof::from_bytes(&public.to_bytes()).unwrap(), public);
        assert_eq!(
            BalanceProof::from_bytes(&balance.to_bytes()).unwrap(),
            balance
        );
        assert_eq!(Keyset::from_bytes(&ks.to_bytes()).unwrap(), *ks);

        // Serde: JSON (hex) and bincode.
        macro_rules! serde_roundtrip {
            ($value:expr, $t:ty) => {{
                let json = serde_json::to_string(&$value).unwrap();
                assert_eq!(serde_json::from_str::<$t>(&json).unwrap(), $value);
                let bin = bincode::serialize(&$value).unwrap();
                assert_eq!(bincode::deserialize::<$t>(&bin).unwrap(), $value);
            }};
        }
        serde_roundtrip!(plain, Issued);
        serde_roundtrip!(opened, Issued);
        serde_roundtrip!(sealed, Sealed);
        serde_roundtrip!(shown, Shown);
        serde_roundtrip!(range, RangeProof);
        serde_roundtrip!(public, PublicProof);
        serde_roundtrip!(balance, BalanceProof);
        serde_roundtrip!(*ks, Keyset);

        // A decoded proof still verifies.
        let decoded = RangeProof::from_bytes(&range.to_bytes()).unwrap();
        range_verify(ks, &CTX, 0, &c, &decoded).unwrap();

        // Wrong lengths and kinds are errors.
        assert!(Issued::from_bytes(&plain.to_bytes()[..10]).is_err());
        assert!(Issued::from_bytes(&[]).is_err());
        let mut kind = plain.to_bytes();
        kind[0] = 2;
        assert!(Issued::from_bytes(&kind).is_err());
        assert!(Sealed::from_bytes(&[0; 3]).is_err());
        assert!(Shown::from_bytes(&[0; SHOWN_BYTES + 1]).is_err());
    }

    #[test]
    fn sizes() {
        let key = key();
        let ks = key.keyset();
        let op = opening(31_337, 4);
        let c = op.commitment(ks);
        let t = random_scalar();
        let sealed = key.seal(&CTX, 0, &c, &t).unwrap();
        let plain = key.issue(&CTX, 0, &c).unwrap();
        let (shown, rho) = show(
            ks,
            &CTX,
            0,
            &Note {
                opening: op.clone(),
                issued: plain,
            },
        )
        .unwrap();
        let balance = balance_prove(ks, &CTX, 0, &[shown.d], &[rho], &[], 0).unwrap();
        assert_eq!(
            range_prove(ks, &CTX, 0, &op).unwrap().to_bytes().len(),
            RANGE_PROOF_BYTES
        );
        assert_eq!(plain.to_bytes().len(), ISSUED_PLAIN_BYTES);
        assert_eq!(sealed.open(&t).to_bytes().len(), ISSUED_SEALED_BYTES);
        assert_eq!(sealed.to_bytes().len(), SEALED_BYTES);
        assert_eq!(shown.to_bytes().len(), SHOWN_BYTES);
        assert_eq!(public_prove(ks, &CTX, 0, &op).to_bytes().len(), 96);
        assert_eq!(balance.to_bytes().len(), 96);
        assert_eq!(ks.to_bytes().len(), KEYSET_BYTES);
        // The documented figures: about 6.2 kB a range proof.
        assert_eq!(RANGE_PROOF_BYTES, 6289);
        assert_eq!(SHOWN_BYTES, 292);
        assert_eq!(ISSUED_PLAIN_BYTES, 163);
        assert_eq!(ISSUED_SEALED_BYTES, 227);
        assert_eq!(SEALED_BYTES, 194);
        println!(
            "range {RANGE_PROOF_BYTES} shown {SHOWN_BYTES} issued {ISSUED_PLAIN_BYTES} \
         opened seal {ISSUED_SEALED_BYTES} sealed {SEALED_BYTES}"
        );
    }
}

#[test]
fn public_contexts_differ_by_purpose_and_request() {
    use licash::value::public_context;
    let a = public_context("deposit", b"one");
    assert_eq!(a, public_context("deposit", b"one"));
    assert_ne!(a, public_context("deposit", b"two"));
    assert_ne!(a, public_context("receive", b"one"));
    // The separator keeps a purpose from running into its id.
    assert_ne!(public_context("ab", b"c"), public_context("a", b"bc"));
}
