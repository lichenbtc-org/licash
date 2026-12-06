//! The accounting of an answer read in pieces (fetch.rs): the bytes it
//! has given, refused as soon as they pass the bound, so that a hostile
//! server cannot make the worker hold more than the bound and one chunk.

/// An answer larger than its bound.
#[derive(Debug, PartialEq, Eq)]
pub struct TooLarge(pub usize);

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "an answer larger than {} bytes", self.0)
    }
}

/// The body of an answer of at most `most` bytes, as far as it is read.
pub struct Limited {
    most: usize,
    body: Vec<u8>,
}

impl Limited {
    pub fn new(most: usize) -> Self {
        Self {
            most,
            body: Vec::new(),
        }
    }

    /// Refuse an answer whose `Content-Length` (as its header says it, if
    /// it does) is over the bound, before any of it is read. A header that
    /// is not a number says nothing: the bytes read are counted all the same.
    pub fn declared(&self, length: Option<&str>) -> Result<(), TooLarge> {
        match length.and_then(|n| n.trim().parse::<usize>().ok()) {
            Some(n) if n > self.most => Err(TooLarge(self.most)),
            _ => Ok(()),
        }
    }

    /// Take the next `chunk`, refused (and nothing kept of it) if the body
    /// would pass the bound with it.
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), TooLarge> {
        if chunk.len() > self.most - self.body.len() {
            return Err(TooLarge(self.most));
        }
        self.body.extend_from_slice(chunk);
        Ok(())
    }

    pub fn into_body(self) -> Vec<u8> {
        self.body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_up_to_the_bound_is_kept_whole() {
        let mut limited = Limited::new(6);
        limited.push(b"abc").unwrap();
        limited.push(b"def").unwrap();
        assert_eq!(limited.into_body(), b"abcdef");
    }

    #[test]
    fn a_chunk_passing_the_bound_is_refused_and_not_kept() {
        let mut limited = Limited::new(5);
        limited.push(b"abc").unwrap();
        assert_eq!(limited.push(b"def"), Err(TooLarge(5)));
        assert_eq!(limited.into_body(), b"abc");
    }

    #[test]
    fn one_chunk_over_the_bound_is_refused_whatever_came_before() {
        assert_eq!(Limited::new(0).push(b"a"), Err(TooLarge(0)));
        assert_eq!(Limited::new(usize::MAX).push(b"a"), Ok(()));
        let mut limited = Limited::new(usize::MAX);
        limited.push(b"a").unwrap();
        limited.push(b"b").unwrap();
    }

    #[test]
    fn a_declared_length_over_the_bound_is_refused_unread() {
        let limited = Limited::new(100);
        assert_eq!(limited.declared(Some("101")), Err(TooLarge(100)));
        assert_eq!(limited.declared(Some(" 101 ")), Err(TooLarge(100)));
        assert_eq!(limited.declared(Some("100")), Ok(()));
        assert_eq!(limited.declared(None), Ok(()));
    }

    #[test]
    fn an_unreadable_length_is_counted_by_the_bytes_instead() {
        let mut limited = Limited::new(2);
        assert_eq!(limited.declared(Some("lots")), Ok(()));
        assert_eq!(limited.declared(Some("-1")), Ok(()));
        assert_eq!(limited.push(b"abc"), Err(TooLarge(2)));
    }

    #[test]
    fn the_refusal_names_the_bound() {
        assert_eq!(TooLarge(4).to_string(), "an answer larger than 4 bytes");
    }
}
