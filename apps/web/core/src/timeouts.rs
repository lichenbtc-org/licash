//! How long a request may take: a minute, as an onion service's first
//! request in Tor Browser may take half a minute to build its circuit; but a
//! large body is given the time to be sent, whatever the request.

use std::time::Duration;

/// A body larger than this is given time to be sent ([`sending_ms`]).
const LARGE_BODY: usize = 1 << 20;

/// How long an answer takes, but for sending a large body, as the apps'
/// transport allows.
const ANSWER: Duration = Duration::from_secs(120);

/// The slowest a large body is sent, in bytes a second: Tor's slowest
/// circuits, from a phone.
const SLOWEST_SEND: usize = 32 << 10;

/// How long, in milliseconds, POSTing `bytes` and its answer may take, if
/// that is longer than a request's own minute: the apps' transport gives a
/// contract's instance, 25 MB, about 15 minutes, and the browser's fetch is
/// to be given the same.
pub fn sending_ms(bytes: usize) -> Option<u32> {
    let secs = ANSWER.as_secs() + (bytes / SLOWEST_SEND) as u64;
    (bytes > LARGE_BODY).then(|| u32::try_from(secs * 1000).unwrap_or(u32::MAX))
}

/// How long a request of `bytes` waits for its answer (the timer's
/// milliseconds): `ordinary`, else the time its body is given to be sent.
pub fn request_ms(bytes: usize, ordinary: i32) -> i32 {
    sending_ms(bytes).map_or(ordinary, |ms| i32::try_from(ms).unwrap_or(i32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A large body has the time to be sent, as the apps' transport gives
    /// it: an instance of 25 MB, some 15 minutes.
    #[test]
    fn a_large_body_has_the_time_to_be_sent() {
        assert_eq!(sending_ms(LARGE_BODY), None);
        assert_eq!(sending_ms(0), None);
        let instance = sending_ms(25_024_328).unwrap();
        assert_eq!(instance, (120 + 763) * 1000);
        assert!(sending_ms(LARGE_BODY + 1).unwrap() > 120_000);
        assert_eq!(sending_ms(usize::MAX / 2), Some(u32::MAX));
    }

    #[test]
    fn an_ordinary_request_keeps_its_minute_and_a_large_one_is_capped_to_the_timers_range() {
        assert_eq!(request_ms(0, 60_000), 60_000);
        assert_eq!(request_ms(LARGE_BODY, 60_000), 60_000);
        assert_eq!(request_ms(25_024_328, 60_000), 883_000);
        assert_eq!(request_ms(usize::MAX / 2, 60_000), i32::MAX);
    }
}
