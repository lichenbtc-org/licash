//! Whether a garbling worker started: its script loaded and its wasm module
//! ran. One that did not (its script a 404 under a deploy replaced beneath
//! an open tab, blocked by a policy or the network, or crashed) says so by an
//! event, or says nothing: waiting for it is bounded, so that an opening
//! fails with why instead of waiting on a worker that never answers.

use std::time::Duration;

use futures_util::future::{select, Either};
use licash_wallet::timer;
use tokio::sync::watch;

/// How long a worker may take to start, its module handed to it compiled.
pub const START: Duration = Duration::from_secs(30);

/// Where a worker stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Health {
    Starting,
    Ready,
    /// Its script could not be loaded or it stopped, as it says.
    Failed(String),
}

/// Whether the worker whose health `health` tells started within `bound`.
pub async fn started(mut health: watch::Receiver<Health>, bound: Duration) -> Result<(), String> {
    let waited = async {
        loop {
            let now = health.borrow_and_update().clone();
            match now {
                Health::Ready => return Ok(()),
                Health::Failed(why) => return Err(why),
                Health::Starting => {}
            }
            if health.changed().await.is_err() {
                return Err("the worker was dropped".to_owned());
            }
        }
    };
    match select(Box::pin(waited), Box::pin(timer::sleep(bound))).await {
        Either::Left((outcome, _)) => outcome,
        Either::Right(_) => Err(format!(
            "it did not start within {} s: its script may not have loaded",
            bound.as_secs().max(1)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(60);

    #[tokio::test]
    async fn a_worker_that_says_it_is_ready_started_one_that_says_it_failed_did_not() {
        let (tell, health) = watch::channel(Health::Starting);
        let waiting = tokio::spawn(started(health.clone(), Duration::from_secs(30)));
        tell.send(Health::Ready).unwrap();
        assert_eq!(waiting.await.unwrap(), Ok(()));
        // Ready already, or failed already: no waiting.
        assert_eq!(started(health, SHORT).await, Ok(()));
        let (tell, health) = watch::channel(Health::Starting);
        let waiting = tokio::spawn(started(health, Duration::from_secs(30)));
        tell.send(Health::Failed("the worker stopped".into()))
            .unwrap();
        assert_eq!(waiting.await.unwrap(), Err("the worker stopped".into()));
    }

    #[tokio::test]
    async fn a_worker_that_says_nothing_within_the_bound_did_not_start_and_one_dropped_neither() {
        let (tell, health) = watch::channel(Health::Starting);
        let silent = started(health, SHORT).await.unwrap_err();
        assert!(silent.contains("did not start"), "{silent}");
        let (tell_gone, health) = watch::channel(Health::Starting);
        drop(tell_gone);
        assert!(started(health, Duration::from_secs(30)).await.is_err());
        drop(tell);
    }

    /// The worker's script says each of them, as the pool reads it.
    #[test]
    fn the_script_of_a_worker_says_when_it_is_ready_and_when_it_could_not_start() {
        let script = include_str!("../../garble-worker.js");
        assert!(script.contains("postMessage({ ready: true })"));
        assert!(script.contains("postMessage({ error: String(e) })"));
    }
}
