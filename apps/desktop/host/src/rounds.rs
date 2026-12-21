//! The rounds the host makes, as the Android app's engine does: blocks
//! looked in for payments, what is under way finished, the mailbox
//! looked in, notes kept in shape. Every [`ROUND`], sooner when woken.

use std::{
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use licash_mobile::{bearers, ChainSource, ContractState, LicashError, Wallet};

use crate::{
    connections::{connections, Bitcoin, Look, Relays},
    lock, Host, Open,
};

/// Between rounds, unless woken.
pub const ROUND: Duration = Duration::from_secs(20);

/// How often the hubs are asked again what they serve.
const RELEARN: Duration = Duration::from_secs(10 * 60);

/// How often the swap providers announced are looked for again, and
/// after a failure to.
const PROVIDERS: Duration = Duration::from_secs(15 * 60);
const PROVIDERS_RETRY: Duration = Duration::from_secs(2 * 60);

/// How often those found are asked ahead, for a quote to find their
/// connections open.
const WARM: Duration = Duration::from_secs(4 * 60);

/// What the rounds start on a thread of their own, as the Android engine
/// does in coroutines: not to hold up the rounds, one of each at a time,
/// for the wallet open.
#[derive(Default)]
pub struct Background {
    providers_due: Option<Instant>,
    warm_due: Option<Instant>,
    finding_providers: bool,
    /// A thread is carrying on with the vaults, or opening one
    /// ([`Host::open_early`]): no other starts meanwhile.
    pub(crate) contracting: bool,
    /// When the hub backups may next be written and read back.
    pub(crate) hub_backups_next: Option<Instant>,
}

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
    pub fn round(self: &Arc<Self>) {
        let Some(open) = self.current() else { return };
        let w = &open.wallet;
        self.auto_backup(&open);
        let mut problems = Vec::new();
        // Refreshes asked before this round began are answered by it.
        let asked = self.refreshes.load(Ordering::SeqCst);
        let hubs = match w.hubs() {
            Ok(hubs) => hubs,
            Err(e) => {
                said(&mut problems, "the hubs trusted", e);
                return self.finish(&open, asked, &[], problems);
            }
        };
        let urls: Vec<String> = hubs.iter().map(|hub| hub.url.clone()).collect();
        let hubless = hubs.is_empty();
        let due = lock(&self.learned).is_none_or(|at| at.elapsed() > RELEARN);
        if due {
            // Not holding the wallet: what a hub tells is kept in one write,
            // and a payment holds to the fees it agreed as it pays.
            for hub in &hubs {
                let look = match w.relearn_hub(hub.url.clone()) {
                    Ok(_) => Look::Up(w.hub_answers_ms(hub.url.clone())),
                    Err(e) => {
                        tracing::warn!("learning what {} serves: {e}", hub.url);
                        Look::Down
                    }
                };
                lock(&self.health).hubs.insert(hub.url.clone(), look);
            }
            *lock(&self.learned) = Some(Instant::now());
        }
        let mut chain_problems = Vec::new();
        let chain = self.checked_chain(&open, &mut chain_problems);
        lock(&self.health).chain = chain_problems.into_iter().next();
        let mut caught_up = false;
        if let Some(chain) = &chain {
            let mut before = None;
            loop {
                // Before each batch, not once the scan has caught up: a wallet
                // that was closed for a day is hours of batches behind, and the
                // vaults opening wait on none of them (they read the chain, not
                // the wallet's scan).
                self.carry_on_contracts(&open, chain.clone());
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
                // Behind: what has deadlines or shows progress goes on between
                // the batches, as the vaults do, not after hours of them.
                // Caught up, it follows the loop as before.
                self.deadlines(w, Some(chain), &mut problems);
            }
            if caught_up {
                match w.incoming(chain.clone()) {
                    Ok(incoming) => self.update(|state| state.incoming = incoming),
                    Err(e) => said(&mut problems, "payments on their way", e),
                }
            }
        }
        self.deadlines(w, chain.as_ref(), &mut problems);
        if let Some(chain) = &chain {
            // Not between batches: it looks through the chain on its own, and
            // withdraws what the scan found, nothing that waits on a deadline.
            let _held = self.hold();
            if let Err(e) = w.run_cold(chain.clone()) {
                tracing::info!("cold storage deferred: {e}");
            }
        }
        if let Some(chain) = &chain {
            self.carry_on_contracts(&open, chain.clone());
        }
        let relays = if hubs.iter().any(|hub| hub.mailbox) {
            let asked = Instant::now();
            let received = {
                let _held = self.hold();
                w.clone().collect_now()
            };
            let took = u64::try_from(asked.elapsed().as_millis()).ok();
            // Not answering is said by the relays' connection, not a problem.
            Some(match received {
                Ok(received) => {
                    if !received.is_empty() {
                        self.changed();
                    }
                    // A look finding payments also redeems them at the hub:
                    // seconds that are not the relays'.
                    let ms = if received.is_empty() {
                        took
                    } else {
                        lock(&self.health).relays.as_ref().and_then(|r| r.ms)
                    };
                    Relays {
                        answered: true,
                        full: !w.mailbox_full().is_empty(),
                        ms,
                    }
                }
                Err(e) => {
                    tracing::warn!("the mailbox: {e}");
                    Relays {
                        answered: false,
                        full: false,
                        ms: None,
                    }
                }
            })
        } else {
            None
        };
        lock(&self.health).relays = relays;
        if hubless {
            // Only Bitcoin is read without a hub: what asks one waits for it.
            return self.finish(&open, asked, &urls, problems);
        }
        {
            let _held = self.hold();
            match w.top_up_bridges() {
                Ok(top_ups) => {
                    for error in top_ups.iter().filter_map(|t| t.error.as_ref()) {
                        tracing::info!("a top-up of a bridge deferred: {error}");
                    }
                }
                Err(e) => tracing::info!("bridge top-ups deferred: {e}"),
            }
        }
        // Written down as it changes, for the stats: a failure costs only that history.
        if let Err(e) = w.balance().and_then(|balance| w.record_balance(balance)) {
            tracing::info!("writing the balance down: {e}");
        }
        self.look_into_bearers(w);
        self.find_providers(&open);
        self.finish(&open, asked, &urls, problems);
        // After the round is told over: a write at a hub waits on the network.
        self.hub_backups(&open, caught_up || chain.is_none());
    }

    /// If a bearer note waits and no round asked the hubs about one for
    /// [`bearers::look_wait`], ask whether it was taken: sooner again after a
    /// look no hub answered. Never takes one back.
    fn look_into_bearers(&self, w: &Arc<Wallet>) {
        let wait = bearers::look_wait(*lock(&self.bearers_unanswered));
        if lock(&self.bearers_looked).is_some_and(|at| at.elapsed() < wait) {
            return;
        }
        let waiting = w.bearers().is_ok_and(|all| {
            all.iter()
                .any(|b| b.state == licash_mobile::BearerStatus::Waiting)
        });
        if !waiting {
            return;
        }
        *lock(&self.bearers_looked) = Some(Instant::now());
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs().try_into().unwrap_or(i64::MAX));
        let _bearing = self.hold_bearers();
        let unheard = match w.check_bearers() {
            Ok(items) => bearers::unheard(&items, since),
            Err(e) => {
                tracing::info!("bearer notes not looked into: {e}");
                true
            }
        };
        let mut unanswered = lock(&self.bearers_unanswered);
        *unanswered = if unheard {
            unanswered.saturating_add(1)
        } else {
            0
        };
    }

    /// What a round owes its deadlines and the progress the user watches,
    /// without the scan: payments, moves and swaps finished (their locks
    /// expire), and the payouts under way followed (a provider's coin is
    /// claimed before its timeout). None of it reads what the scan found.
    fn deadlines(
        &self,
        w: &Arc<Wallet>,
        chain: Option<&Arc<dyn ChainSource>>,
        problems: &mut Vec<String>,
    ) {
        {
            let _held = self.hold();
            if let Err(e) = w.resume() {
                said(problems, "finishing what is under way", e);
            }
        }
        if let Some(chain) = chain {
            let _held = self.hold();
            if let Err(e) = w.follow_payouts(chain.clone()) {
                said(problems, "paying out on Bitcoin", e);
            }
        }
    }

    /// Carry on with the vaults being opened, watch the funding of those
    /// signed and carry on those forced closed, on a thread of its own: an
    /// opening carried on downloads for minutes. Nothing to do once each
    /// is confirmed or given up. Those protecting are driven out as the
    /// user consented, else only told (`state.exits`).
    fn carry_on_contracts(self: &Arc<Self>, open: &Arc<Open>, chain: Arc<dyn ChainSource>) {
        let w = &open.wallet;
        w.see_chain(chain.clone());
        let contracts = w.contracts().unwrap_or_default();
        let waiting = contracts.iter().any(|c| match c.state {
            ContractState::Opening | ContractState::Confirming => true,
            ContractState::Protecting => c.funded > 0 && !c.funded_received,
            _ => false,
        }) || w.recoveries().unwrap_or_default().iter().any(|r| {
            !matches!(
                serde_json::to_value(r)
                    .ok()
                    .and_then(|r| r["stage"].as_str().map(str::to_owned))
                    .as_deref(),
                Some("done" | "lost")
            )
        }) || !w.paid_contracts().unwrap_or_default().is_empty();
        let protecting = contracts
            .iter()
            .any(|c| c.state == ContractState::Protecting);
        if !(waiting || protecting) {
            return;
        }
        {
            let mut background = lock(&self.background);
            if background.contracting {
                return;
            }
            background.contracting = true;
        }
        let (host, open) = (self.clone(), open.clone());
        std::thread::spawn(move || {
            let w = &open.wallet;
            if waiting {
                if let Err(e) = w.resume_contracts(chain.clone()) {
                    tracing::warn!("carrying on with contracts: {e}");
                }
            }
            if protecting {
                let exits = host
                    .exit_margin(w)
                    .and_then(|margin| w.drive_exits(chain, margin));
                match exits {
                    Ok(exits) => {
                        for e in exits.iter().filter(|e| e.error.is_some()) {
                            tracing::warn!("exit of contract {}: {:?}", e.id, e.error);
                        }
                        let exits = exits.iter().filter_map(|e| serde_json::to_value(e).ok());
                        host.update(|state| state.exits = exits.collect());
                    }
                    Err(e) => tracing::warn!("exiting contracts ending: {e}"),
                }
            }
            lock(&host.background).contracting = false;
            host.changed();
        });
    }

    /// Look for the swap providers announced, every [`PROVIDERS`] once
    /// looked for ([`PROVIDERS_RETRY`] after failing to; at once for a
    /// wallet opened since), and ask those found ahead every [`WARM`], on
    /// a thread of its own: a quote then finds them without waiting on
    /// relays.
    fn find_providers(self: &Arc<Self>, open: &Arc<Open>) {
        let now = Instant::now();
        let (look, warm) = {
            let mut background = lock(&self.background);
            let look = background.providers_due.is_none_or(|due| now >= due);
            let warm = background.warm_due.is_none_or(|due| now >= due);
            if background.finding_providers || !(look || warm) {
                return;
            }
            background.finding_providers = true;
            (look, warm)
        };
        let (host, open) = (self.clone(), open.clone());
        std::thread::spawn(move || {
            let w = &open.wallet;
            let mut due = None;
            if look {
                due = Some(match w.refresh_providers() {
                    Ok(_) => PROVIDERS,
                    Err(e) => {
                        tracing::warn!("looking for swap providers: {e}");
                        PROVIDERS_RETRY
                    }
                });
            }
            let warmed = warm.then(|| w.warm_providers());
            if let Some(Err(e)) = &warmed {
                tracing::info!("asking swap providers ahead: {e}");
            }
            let mut background = lock(&host.background);
            let now = Instant::now();
            if let Some(due) = due {
                background.providers_due = Some(now + due);
            }
            if warmed.is_some() {
                background.warm_due = Some(now + WARM);
            }
            background.finding_providers = false;
        });
    }

    /// The round over: its first problem said, or none, how the connections
    /// stand, and the view told to ask again. `asked` is the refreshes asked
    /// when the round began: one asked since keeps the checking.
    fn finish(&self, open: &Open, asked: u64, hubs: &[String], problems: Vec<String>) {
        let tor = lock(&self.state)
            .tor
            .then(|| lock(&self.tor).as_ref().map(|tor| tor.status()))
            .flatten();
        let scan = lock(&self.state).scan.as_ref().map(|s| (s.next, s.height));
        let mut health = lock(&self.health);
        // Hubs no longer trusted are forgotten.
        health.hubs.retain(|url, _| hubs.contains(url));
        let rows = connections(
            &health,
            hubs,
            open.chain.as_ref().map(|_| Bitcoin { scan }),
            tor.as_ref(),
        );
        drop(health);
        self.update(|state| {
            state.problem = problems.into_iter().next();
            state.connections = rows;
            state.checking = self.refreshes.load(Ordering::SeqCst) != asked;
            state.revision += 1;
        });
    }
}

/// A step of a round failed, as `problems` say.
fn said(problems: &mut Vec<String>, step: &str, e: LicashError) {
    tracing::warn!("{step}: {e}");
    // Once, however many batches of a scan it failed between.
    let said = format!("{step}: {e}");
    if !problems.contains(&said) {
        problems.push(said);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A step failing between each batch of a scan is one problem, not one
    /// per batch.
    #[test]
    fn a_problem_said_between_batches_is_said_once() {
        let mut problems = Vec::new();
        let e = || LicashError::Unavailable {
            reason: "no hub".into(),
        };
        said(&mut problems, "paying out on Bitcoin", e());
        said(&mut problems, "paying out on Bitcoin", e());
        said(&mut problems, "finishing what is under way", e());
        assert_eq!(problems.len(), 2);
    }
}
