//! Shared inbox reads. The head covers recent arrivals. Older entries
//! are grouped by sequence number, including across gaps at hub restarts.

use super::{Entry, Hex, Problem, MAX_ENTRIES};

pub const FEATURE: &str = "inbox-batches";
pub const HEAD: &str = "/v1/inbox/head";
pub const RECENT: usize = 8;
pub const WIDTH: u64 = MAX_ENTRIES as u64;
pub const LAST: u64 = i64::MAX as u64 / WIDTH;

pub fn path(number: u64) -> String {
    format!("/v1/inbox/batches/{number}")
}

/// `previous` is the sequence immediately before the entries, or zero
/// when these are all the entries kept.
#[derive(Debug, Default)]
pub struct Head {
    pub previous: u64,
    pub entries: Vec<Entry>,
}

/// `next` is the number of the next nonempty batch, or zero at the end.
#[derive(Debug, Default)]
pub struct Batch {
    pub next: u64,
    pub entries: Vec<Entry>,
}

fn invalid() -> Problem {
    Problem::invalid("invalid inbox batch")
}

fn header(value: u64, count: usize) -> Vec<u8> {
    let mut bytes = value.to_be_bytes().to_vec();
    bytes.extend_from_slice(&(count as u16).to_be_bytes());
    bytes
}

fn read_header(bytes: &[u8], size: usize, limit: usize) -> Result<(u64, &[u8]), Problem> {
    let (header, body) = bytes.split_at_checked(10).ok_or_else(invalid)?;
    let count = u16::from_be_bytes([header[8], header[9]]) as usize;
    if count > limit || body.len() != count * size {
        return Err(invalid());
    }
    Ok((u64::from_be_bytes(header[..8].try_into().unwrap()), body))
}

fn entry(seq: u64, last: &mut u64, data: &[u8]) -> Result<Entry, Problem> {
    if seq <= *last || seq > i64::MAX as u64 {
        return Err(invalid());
    }
    *last = seq;
    Ok(Entry {
        seq,
        ephemeral: Hex(data[..33].to_vec()),
        tag: Hex(data[33..].to_vec()),
    })
}

impl Head {
    pub fn encode(&self) -> Result<Vec<u8>, Problem> {
        if self.entries.len() > RECENT {
            return Err(invalid());
        }
        let mut bytes = header(self.previous, self.entries.len());
        for item in &self.entries {
            let (point, tag) = item.decode()?;
            bytes.extend_from_slice(&item.seq.to_be_bytes());
            bytes.extend_from_slice(&point);
            bytes.extend_from_slice(&tag);
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Problem> {
        let (previous, body) = read_header(bytes, 45, RECENT)?;
        if previous != 0 && body.len() != RECENT * 45 {
            return Err(invalid());
        }
        let mut last = previous;
        let mut entries = Vec::new();
        for row in body.as_chunks::<45>().0 {
            let seq = u64::from_be_bytes(row[..8].try_into().unwrap());
            entries.push(entry(seq, &mut last, &row[8..])?);
        }
        Ok(Self { previous, entries })
    }
}

impl Batch {
    pub fn encode(&self, number: u64) -> Result<Vec<u8>, Problem> {
        if self.entries.len() > MAX_ENTRIES || number > LAST {
            return Err(invalid());
        }
        let mut bytes = number.to_be_bytes().to_vec();
        bytes.extend_from_slice(&header(self.next, self.entries.len()));
        for item in &self.entries {
            if item.seq / WIDTH != number {
                return Err(invalid());
            }
            let (point, tag) = item.decode()?;
            bytes.extend_from_slice(&((item.seq % WIDTH) as u16).to_be_bytes());
            bytes.extend_from_slice(&point);
            bytes.extend_from_slice(&tag);
        }
        Ok(bytes)
    }

    pub fn decode(number: u64, bytes: &[u8]) -> Result<Self, Problem> {
        let (prefix, rest) = bytes.split_at_checked(8).ok_or_else(invalid)?;
        let (next, body) = read_header(rest, 39, MAX_ENTRIES)?;
        if number > LAST
            || prefix != number.to_be_bytes()
            || (next != 0 && (next <= number || next > LAST))
        {
            return Err(invalid());
        }
        let mut last = 0;
        let mut entries = Vec::with_capacity(body.len() / 39);
        for row in body.as_chunks::<39>().0 {
            let offset = u64::from(u16::from_be_bytes([row[0], row[1]]));
            if offset >= WIDTH {
                return Err(invalid());
            }
            entries.push(entry(number * WIDTH + offset, &mut last, &row[2..])?);
        }
        Ok(Self { next, entries })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(seq: u64) -> Entry {
        Entry {
            seq,
            ephemeral: Hex(vec![2; 33]),
            tag: Hex(vec![3; 4]),
        }
    }

    #[test]
    fn head_is_bounded_and_ordered_after_its_predecessor() {
        let head = Head {
            previous: 7,
            entries: (8..16).map(sample).collect(),
        };
        let mut bytes = head.encode().unwrap();
        assert_eq!(Head::decode(&bytes).unwrap().entries, head.entries);
        bytes[7] = 8;
        assert!(Head::decode(&bytes).is_err());
        assert!(Head::decode(&[0; 9]).is_err());
        assert!(Head::decode(&[0; 10]).unwrap().entries.is_empty());
        assert!(Head::decode(
            &Head {
                previous: 1,
                entries: vec![]
            }
            .encode()
            .unwrap()
        )
        .is_err());
    }

    #[test]
    fn batch_checks_number_offsets_order_successor_and_exact_length() {
        let batch = Batch {
            next: 9,
            entries: vec![sample(2000), sample(2999)],
        };
        let bytes = batch.encode(2).unwrap();
        assert_eq!(bytes.len(), 18 + 2 * 39);
        assert_eq!(Batch::decode(2, &bytes).unwrap().entries, batch.entries);
        assert!(Batch::decode(3, &bytes).is_err());
        for end in 0..bytes.len() {
            assert!(Batch::decode(2, &bytes[..end]).is_err());
        }
        for (at, value) in [(15, 2), (17, 1), (18, 4), (57, 0), (58, 232)] {
            let mut bad = bytes.clone();
            bad[at] = value;
            if at == 57 {
                bad[58] = 0;
            }
            assert!(Batch::decode(2, &bad).is_err());
        }
    }
}
