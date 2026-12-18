use licash::crypto::Point;
use licash::spend::lock_hash;

/// A preimage, its hash, and the point whose x coordinate is that hash: a
/// lock under the point reads, at its payee, as a lock under the hash,
/// which nobody can pay with the preimage.
pub fn point_under_a_hash() -> ([u8; 32], [u8; 32], Point) {
    (0u8..=255)
        .find_map(|n| {
            let preimage = [n; 32];
            let hash = lock_hash(&preimage);
            let mut compressed = [2; 33];
            compressed[1..].copy_from_slice(&hash);
            let point = Point(compressed);
            point.to_projective().ok().map(|_| (preimage, hash, point))
        })
        .expect("half of all hashes are the x coordinate of a point")
}
