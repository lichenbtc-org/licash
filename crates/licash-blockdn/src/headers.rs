//! Block headers of a block-dn server's `/headers/<start>` files (80 bytes
//! each, 100,000 to a file, a range of them asked for at a time), and what
//! makes their hashes the chain's: each links to the one before. That the
//! last is the Esplora's own hash for its height, which the caller checks,
//! then makes every one of them the Esplora's. Nothing here asks anyone.

use bitcoin::{block::Header, consensus::deserialize, BlockHash};

/// The bytes of a serialized header.
pub const HEADER: usize = 80;

/// How many headers a file of block-dn's holds, and the start of each is a
/// multiple of.
pub const PER_FILE: u32 = 100_000;

/// How many headers are asked for at once: 160 kilobytes, a few slices of a
/// scan.
pub const RUN: u32 = 2_000;

/// The headers `bytes` serialize, back to back.
pub fn parse(bytes: &[u8]) -> Result<Vec<Header>, String> {
    let (chunks, rest) = bytes.as_chunks::<HEADER>();
    if !rest.is_empty() {
        return Err(format!("{} bytes are no whole headers", bytes.len()));
    }
    chunks
        .iter()
        .enumerate()
        .map(|(i, raw)| deserialize(raw).map_err(|e| format!("header {i}: {e}")))
        .collect()
}

/// The hashes of `headers`, if each names the one before as its previous
/// block, and the first names `before`, the hash of the block just before it,
/// if the caller holds it.
pub fn link(headers: &[Header], before: Option<BlockHash>) -> Result<Vec<BlockHash>, String> {
    let mut hashes: Vec<BlockHash> = Vec::with_capacity(headers.len());
    let mut previous = before;
    for (i, header) in headers.iter().enumerate() {
        if previous.is_some_and(|hash| header.prev_blockhash != hash) {
            return Err(match i {
                0 => "it does not follow the block read last".to_owned(),
                _ => format!("header {i} does not follow header {}", i - 1),
            });
        }
        let hash = header.block_hash();
        hashes.push(hash);
        previous = Some(hash);
    }
    Ok(hashes)
}

#[cfg(test)]
mod tests {
    use bitcoin::{
        blockdata::constants::genesis_block, consensus::serialize, hashes::Hash, Network,
    };

    use super::*;

    /// `n` headers, each after the one before.
    fn chain(n: usize) -> Vec<Header> {
        let mut headers = vec![genesis_block(Network::Regtest).header];
        while headers.len() < n {
            let mut next = *headers.last().unwrap();
            next.prev_blockhash = next.block_hash();
            next.nonce += 1;
            headers.push(next);
        }
        headers
    }

    #[test]
    fn headers_are_eighty_bytes_each_and_their_hashes_are_those_of_a_chain() {
        let headers = chain(5);
        let bytes: Vec<u8> = headers.iter().flat_map(serialize).collect();
        assert_eq!(bytes.len(), 5 * HEADER);
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed, headers);
        let hashes = link(&parsed, None).unwrap();
        assert_eq!(
            hashes,
            headers.iter().map(Header::block_hash).collect::<Vec<_>>()
        );
        assert!(parse(&bytes[..bytes.len() - 1]).is_err());
        assert!(link(&[], None).unwrap().is_empty());
    }

    #[test]
    fn a_header_that_does_not_follow_the_one_before_breaks_the_run() {
        let mut headers = chain(6);
        headers[3].prev_blockhash = BlockHash::from_byte_array([9; 32]);
        let broken = link(&headers, None).unwrap_err();
        assert!(
            broken.contains("header 3 does not follow header 2"),
            "{broken}"
        );
    }

    #[test]
    fn a_run_that_follows_a_block_held_starts_from_it_and_no_other() {
        let headers = chain(4);
        let held = headers[0].block_hash();
        // The run after the block held: its first names it.
        assert_eq!(link(&headers[1..], Some(held)).unwrap().len(), 3);
        // After another block: refused whole.
        let other = BlockHash::from_byte_array([7; 32]);
        let refused = link(&headers[1..], Some(other)).unwrap_err();
        assert!(
            refused.contains("does not follow the block read last"),
            "{refused}"
        );
    }
}
