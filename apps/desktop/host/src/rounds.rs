//! The rounds the host makes, as the Android app's engine does: blocks
//! looked in for payments, what is under way finished, the mailbox
//! looked in, notes kept in shape. Every [`ROUND`], sooner when woken.

use std::{
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};

use licash_mobile::{ChainSource, LicashError};

use crate::{lock, Host, Open};

/// Between rounds, unless woken.
pub const ROUND: Duration = Duration::from_secs(20);

/// How often the hubs are asked again what they serve.
const RELEARN: Duration = Duration::from_secs(10 * 60);

/// How long a wait for the mailbox's relays to push lasts at most.
const PUSH_WAIT_S: u32 = 20;

impl Host {
    /// Make rounds, and take the mail as the relays push it, on threads
    /// of their own, until [`Host::stop`].
    pub fn run(self: &Arc<Self>) {
        let host = self.clone();
        std::thread::Builder::new()
            .name("rounds".into())
            .spawn(move || {
                while !host.stopped.load(Ordering::SeqCst) {
                    host.round();
                    host.rest();
                }
            })
            .expect("a thread for the rounds");
        let host = self.clone();
        std::thread::Builder::new()
            .name("mail".into())
            .spawn(move || {
                while !host.stopped.load(Ordering::SeqCst) {
                    host.await_mail();
                }
            })
            .expect("a thread for the mail");
    }

    /// Make no more rounds.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.wake();
    }

    /// Wait until the next round is due, or woken.
    fn rest(&self) {
        let (woken, wakes) = (&self.wake.0, &self.wake.1);
        let mut woken = lock(woken);
        let started = Instant::now();
        while !*woken && started.elapsed() < ROUND {
            let left = ROUND.saturating_sub(started.elapsed());
            woken = wakes
                .wait_timeout(woken, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        *woken = false;
    }

    /// Take the mail the relays push, waiting for it without holding the
    /// wallet.
    fn await_mail(&self) {
        let Some(open) = self.current() else {
            std::thread::sleep(Duration::from_secs(1));
            return;
        };
        if !open.wallet.wait_for_mail(PUSH_WAIT_S) || self.stopped.load(Ordering::SeqCst) {
            return;
        }
        let received = {
            let _held = self.hold();
            open.wallet.clone().collect_now()
        };
        match received {
            Ok(received) if !received.is_empty() => self.changed(),
            Ok(_) => {}
            Err(e) => tracing::warn!("the mailbox, as pushed: {e}"),
        }
    }

    /// The chain source of `open`, once found to serve its network.
    fn checked_chain(
        &self,
        open: &Open,
        problems: &mut Vec<String>,
    ) -> Option<Arc<dyn ChainSource>> {
        let chain = open.chain.clone()?;
        let mut checked = lock(&open.checked);
        if !*checked {
            match chain.serves(open.wallet.network()) {
                Ok(()) => *checked = true,
                Err(e) => {
                    problems.push(format!("reading Bitcoin: {e}"));
                    return None;
                }
            }
        }
        Some(chain)
    }

    /// One round: each step on its own, its failure said, the rest made.
    pub fn round(&self) {
        let Some(open) = self.current() else { return };
        let w = &open.wallet;
        let mut problems = Vec::new();
        let hubs = match w.hubs() {
            Ok(hubs) => hubs,
            Err(e) => {
                said(&mut problems, "the hubs trusted", e);
                return self.finish(problems);
            }
        };
        if hubs.is_empty() {
            return self.finish(problems);
        }
        let due = lock(&self.learned).is_none_or(|at| at.elapsed() > RELEARN);
        if due {
            for hub in &hubs {
                let _held = self.hold();
                if let Err(e) = w.relearn_hub(hub.url.clone()) {
                    tracing::warn!("learning what {} serves: {e}", hub.url);
                }
            }
            *lock(&self.learned) = Some(Instant::now());
        }
        let mut chain_problems = Vec::new();
        let chain = self.checked_chain(&open, &mut chain_problems);
        let mut caught_up = false;
        if let Some(chain) = &chain {
            let mut before = None;
            loop {
                // The hubs waited on without holding the wallet.
                let scanned = w.tweaks(chain.clone()).and_then(|ahead| {
                    let _held = self.hold();
                    w.scan_with(chain.clone(), ahead)
                });
                let scan = match scanned {
                    Ok(scan) => scan,
                    Err(e) => {
                        said(&mut problems, "looking for payments on Bitcoin", e);
                        // A hub may serve other blocks now.
                        *lock(&self.learned) = None;
                        break;
                    }
                };
                let found = scan.found > 0;
                let next = scan.next;
                let done = scan.next > scan.height;
                self.update(|state| state.scan = Some(scan));
                if found {
                    self.changed();
                }
                if done {
                    caught_up = true;
                    break;
                }
                // The hubs' tweaks lag the chain: next round.
                if before == Some(next) {
                    break;
                }
                before = Some(next);
            }
            if caught_up {
                match w.incoming(chain.clone()) {
                    Ok(incoming) => self.update(|state| state.incoming = incoming),
                    Err(e) => said(&mut problems, "payments on their way", e),
                }
            }
        }
        {
            let _held = self.hold();
            if let Err(e) = w.resume() {
                said(&mut problems, "finishing what is under way", e);
            }
        }
        if let Some(chain) = &chain {
            let _held = self.hold();
            if let Err(e) = w.follow_payouts(chain.clone()) {
                said(&mut problems, "paying out on Bitcoin", e);
            }
            if let Err(e) = w.resume_contracts(chain.clone()) {
                said(&mut problems, "the vaults", e);
            }
            if let Err(e) = w.run_cold(chain.clone()) {
                tracing::info!("cold storage deferred: {e}");
            }
        }
        if hubs.iter().any(|hub| hub.mailbox) {
            let received = {
                let _held = self.hold();
                w.clone().collect_now()
            };
            match received {
                Ok(received) if !received.is_empty() => self.changed(),
                Ok(_) => {}
                Err(e) => said(&mut problems, "the mailbox", e),
            }
        }
        {
            let _held = self.hold();
            if let Err(e) = w.maintain_notes() {
                tracing::info!("note maintenance deferred: {e}");
            }
            match w.top_up_bridges() {
                Ok(top_ups) => {
                    for error in top_ups.iter().filter_map(|t| t.error.as_ref()) {
                        tracing::info!("a top-up of a bridge deferred: {error}");
                    }
                }
                Err(e) => tracing::info!("bridge top-ups deferred: {e}"),
            }
        }
        problems.extend(chain_problems);
        self.finish(problems);
    }

    /// The round over: its first problem said, or none, and the view told
    /// to ask again.
    fn finish(&self, problems: Vec<String>) {
        self.update(|state| {
            state.problem = problems.into_iter().next();
            state.revision += 1;
        });
    }
}

/// A step of a round failed, as `problems` say.
fn said(problems: &mut Vec<String>, step: &str, e: LicashError) {
    tracing::warn!("{step}: {e}");
    problems.push(format!("{step}: {e}"));
}
