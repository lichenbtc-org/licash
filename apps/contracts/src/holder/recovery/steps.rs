//! A recovery's steps, in order, along the path it takes: what a wallet
//! shows of it as a timeline. Derived from the stage and what the
//! recovery's state kept, nothing written of its own: a state an older
//! release kept lacks some heights or her contest, and its steps then lack
//! them, none fails. Words are the apps' (nothing here is text).
//!
//! The path is the one this recovery takes, branches not taken never
//! appear. Where it forks on what is not yet known (the hub answers or its
//! window passes, say), it stops at the step it waits on and ends with the
//! one that is certain to come: her money back on Bitcoin.

use bitcoin::{Transaction, Txid};

use super::{Stage, State};

/// What happened, or is to, at a step of a recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// Her notes taken out of her balance, off chain.
    Claimed,
    /// Her request R, spending the contract's collateral.
    Request,
    /// Her publication P: her claim filed on Bitcoin.
    Publication,
    /// The hub's window to answer her request, while it runs.
    AnswerWindow,
    /// The hub's answer; `amount` is what it says her claim is owed.
    Answer,
    /// Her contest of the answer.
    Contest,
    /// The hub's assertion, its proof of what it answered, checked or
    /// not yet.
    Proof,
    /// The hub's assertion, which does not verify.
    BadProof,
    /// Her challenge of an assertion that does not verify.
    Challenge,
    /// A timeout paying her claim: the hub's window passed (her request's,
    /// her contest's) or her challenge stood.
    Payback,
    /// The payout after a proof, or after an answer she let stand.
    Payout,
    /// Her sweep of what she is paid to her wallet.
    Sweep,
    /// The cooperative close on her claim, a fold paying it.
    Fold,
    /// The contract's collateral went elsewhere.
    Lost,
}

/// Where a step stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// It happened.
    Done,
    /// What the recovery is waiting on or posting now: one while it is not
    /// over, none once it is.
    Now,
    /// To come, on the path as it stands.
    Next,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub kind: StepKind,
    pub mark: Mark,
    /// Its transaction, once known (presigned ones are known before they
    /// confirm).
    pub txid: Option<Txid>,
    /// The block its transaction is in, once it is.
    pub height: Option<u32>,
    /// For a step not done, the block it is expected by, or must be by.
    pub by: Option<u32>,
    /// In sat: Claimed, the claim; Answer, what the hub says it is owed;
    /// Sweep and Fold, what she received, once known.
    pub amount: Option<u64>,
}

impl Step {
    fn new(kind: StepKind, mark: Mark) -> Self {
        Self {
            kind,
            mark,
            txid: None,
            height: None,
            by: None,
            amount: None,
        }
    }
    fn tx(mut self, tx: &Option<Transaction>) -> Self {
        self.txid = tx.as_ref().map(Transaction::compute_txid);
        self
    }
    fn at(mut self, height: Option<u32>) -> Self {
        self.height = height;
        self
    }
    fn by(mut self, by: Option<u32>) -> Self {
        // Said of a step not done only.
        self.by = by.filter(|_| self.mark != Mark::Done);
        self
    }
    fn worth(mut self, sat: Option<u64>) -> Self {
        self.amount = sat;
        self
    }
}

/// How far a dispute went: what the steps before its terminal are.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Reach {
    Requested,
    Answered,
    Contested,
    Asserted,
    Challenged,
}

/// The reach the pinned terminal `name` shows.
fn reach_of(name: &str) -> Reach {
    match name {
        "respond_timeout" => Reach::Answered,
        "contest_timeout" => Reach::Contested,
        "success" => Reach::Asserted,
        "failure" => Reach::Challenged,
        _ if name.starts_with("wrongly_challenged_") => Reach::Challenged,
        _ => Reach::Requested,
    }
}

fn claimed(s: &State, mark: Mark) -> Step {
    Step::new(StepKind::Claimed, mark).worth(Some(u64::from(s.amount)))
}
fn request(s: &State, mark: Mark) -> Step {
    Step::new(StepKind::Request, mark).tx(&s.r).at(s.r_height)
}
fn publication(s: &State, mark: Mark) -> Step {
    Step::new(StepKind::Publication, mark)
        .tx(&s.p)
        .at(s.p_height)
}
fn answer(s: &State, mark: Mark) -> Step {
    Step::new(StepKind::Answer, mark)
        .tx(&s.response)
        .at(s.response_height)
        .worth(s.reduced.map(u64::from))
}
fn contest(s: &State, mark: Mark) -> Step {
    Step::new(StepKind::Contest, mark)
        .tx(&s.contest)
        .at(s.contest_height)
}
fn proof(s: &State, mark: Mark) -> Step {
    let kind = match s.verified {
        Some(false) => StepKind::BadProof,
        _ => StepKind::Proof,
    };
    Step::new(kind, mark)
        .tx(&s.assertion)
        .at(s.assertion_height)
}
fn challenge(s: &State, mark: Mark) -> Step {
    Step::new(StepKind::Challenge, mark)
        .tx(&s.challenge)
        .at(s.challenge_height)
}
/// Her terminal, pinned or confirmed: a payback if it is a timeout's.
fn terminal(s: &State, mark: Mark) -> Step {
    let kind = match s.payout_name.as_deref() {
        Some("request_timeout" | "contest_timeout" | "failure") => StepKind::Payback,
        _ => StepKind::Payout,
    };
    Step::new(kind, mark).tx(&s.payout).at(s.payout_height)
}
fn sweep(s: &State, mark: Mark, received: Option<u64>) -> Step {
    Step::new(StepKind::Sweep, mark)
        .tx(&s.sweep)
        .at(s.swept_height)
        .worth(received)
}

/// Her contest is part of a path that went past it only if she made one:
/// an older release's recovery did not.
fn contested(s: &State, reach: Reach) -> bool {
    reach == Reach::Contested
        || (reach > Reach::Contested && (s.contest.is_some() || s.contest_height.is_some()))
}

/// The steps of a recovery that took her request on to `reach`, all done.
/// Her publication never was, if the hub took its slot first.
fn upto(s: &State, reach: Reach) -> Vec<Step> {
    let mut out = vec![claimed(s, Mark::Done), request(s, Mark::Done)];
    if !s.reclaimed || s.p_height.is_some() {
        out.push(publication(s, Mark::Done));
    }
    if reach >= Reach::Answered {
        out.push(answer(s, Mark::Done));
    }
    if contested(s, reach) {
        out.push(contest(s, Mark::Done));
    }
    if reach >= Reach::Asserted {
        out.push(proof(s, Mark::Done));
    }
    if reach >= Reach::Challenged {
        out.push(challenge(s, Mark::Done));
    }
    out
}

/// The steps of the recovery at `stage` with `state`, `received` what its
/// close paid her, once over.
pub(super) fn of(stage: Stage, state: &State, received: Option<u64>) -> Vec<Step> {
    use Mark::{Done, Next, Now};
    use StepKind as K;
    let s = state;
    // Until the path forks on what is not known yet, or while it has not
    // begun, her money comes back on Bitcoin whichever way: the sweep ends
    // the list.
    let swept = Step::new(K::Sweep, Next);
    let mut out = match stage {
        Stage::GivingUp => return vec![claimed(s, Now)],
        Stage::Folding => {
            let fold = Step::new(K::Fold, Now).tx(&s.fold);
            return vec![claimed(s, Done), fold];
        }
        Stage::Lost => return lost(s),
        Stage::Claiming => vec![claimed(s, Now), request(s, Next), publication(s, Next)],
        Stage::Claimed => vec![
            claimed(s, Done),
            request(s, Now).by(s.next_at),
            publication(s, Next),
        ],
        Stage::Irrevocable | Stage::Signing => {
            vec![claimed(s, Done), request(s, Now), publication(s, Next)]
        }
        Stage::Published if s.r_height.is_none() => {
            vec![claimed(s, Done), request(s, Now), publication(s, Next)]
        }
        Stage::Published => vec![claimed(s, Done), request(s, Done), publication(s, Now)],
        Stage::Requested => {
            let mut out = upto(s, Reach::Requested);
            out.push(Step::new(K::AnswerWindow, Now).by(s.next_at));
            out
        }
        Stage::Answered => {
            let mut out = upto(s, Reach::Answered);
            // What she made of the answer decides what follows it; while
            // she checks it, it is what she waits on.
            match s.accepted {
                None => out.last_mut().expect("steps").mark = Now,
                Some(true) => out.push(Step::new(K::Payout, Now).tx(&s.payout).by(s.deadline)),
                Some(false) => out.push(contest(s, Now).by(s.next_at)),
            }
            out
        }
        Stage::Contesting => {
            let mut out = upto(s, Reach::Answered);
            out.push(contest(s, Now).by(s.next_at));
            out
        }
        Stage::Contested => {
            let mut out = upto(s, Reach::Contested);
            out.push(Step::new(K::Proof, Now).by(s.deadline));
            out
        }
        Stage::Asserted if s.verified == Some(false) => {
            let mut out = upto(s, Reach::Asserted);
            out.push(challenge(s, Now));
            out.push(Step::new(K::Payback, Next));
            out
        }
        Stage::Asserted | Stage::Succeeding => {
            let mut out = upto(s, Reach::Asserted);
            out.push(Step::new(K::Payout, Now).tx(&s.payout).by(s.next_at));
            out
        }
        Stage::Challenging => {
            let mut out = upto(s, Reach::Asserted);
            out.push(challenge(s, Now).by(s.next_at));
            out.push(Step::new(K::Payback, Next));
            out
        }
        Stage::Challenged => {
            let mut out = upto(s, Reach::Challenged);
            out.push(Step::new(K::Payback, Now).by(s.next_at));
            out
        }
        Stage::TimingOut | Stage::TimedOut | Stage::Paid | Stage::Sweeping | Stage::Done => {
            return closing(stage, s, received);
        }
    };
    out.push(swept);
    out
}

/// What happened before the collateral went elsewhere.
fn lost(s: &State) -> Vec<Step> {
    use Mark::Done;
    let seen = [
        (s.r_height, request(s, Done)),
        (s.p_height, publication(s, Done)),
        (s.response_height, answer(s, Done)),
        (s.contest_height, contest(s, Done)),
        (s.assertion_height, proof(s, Done)),
        (s.challenge_height, challenge(s, Done)),
    ];
    let mut out = vec![claimed(s, Done)];
    out.extend(seen.into_iter().filter_map(|(at, step)| at.map(|_| step)));
    out.push(Step::new(StepKind::Lost, Done));
    out
}

/// A recovery with its terminal pinned or confirmed, or over by a fold.
fn closing(stage: Stage, s: &State, received: Option<u64>) -> Vec<Step> {
    use Mark::{Done, Next, Now};
    let Some(name) = s.payout_name.as_deref() else {
        // Over by a fold (or, as an older release left it, by a sweep
        // alone): what it kept.
        let mut out = vec![claimed(s, Done)];
        if s.r_height.is_some() {
            out.push(request(s, Done));
        }
        if s.p_height.is_some() {
            out.push(publication(s, Done));
        }
        if s.fold_height.is_some() {
            let fold = Step::new(StepKind::Fold, Done)
                .tx(&s.fold)
                .at(s.fold_height);
            out.push(fold.worth(received));
        } else if s.sweep.is_some() {
            out.push(sweep(s, Done, received));
        }
        return out;
    };
    let mut out = upto(s, reach_of(name));
    match stage {
        Stage::TimingOut => {
            out.push(terminal(s, Now).by(s.next_at));
            out.push(Step::new(StepKind::Sweep, Next));
        }
        Stage::TimedOut | Stage::Paid => {
            out.push(terminal(s, Done));
            out.push(sweep(s, Now, None).by(s.next_at));
        }
        Stage::Sweeping => {
            out.push(terminal(s, Done));
            out.push(sweep(s, Now, None));
        }
        _ => {
            out.push(terminal(s, Done));
            // Nothing of the payout hers: no sweep was made.
            if s.sweep.is_some() {
                out.push(sweep(s, Done, received));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{view, RecoveryRow, FORMAT};
    use super::Mark::{Done, Next, Now};
    use super::StepKind::*;
    use super::*;
    use bitcoin::{Amount, TxOut};

    fn tx(n: u32) -> Transaction {
        Transaction {
            version: bitcoin::transaction::Version::TWO,
            lock_time: bitcoin::absolute::LockTime::from_consensus(n),
            input: vec![],
            output: vec![],
        }
    }
    fn id(n: u32) -> Option<Txid> {
        Some(tx(n).compute_txid())
    }
    /// A transaction paying `sat`: what a sweep or a fold gives her.
    fn paying(n: u32, sat: u64) -> Transaction {
        Transaction {
            output: vec![TxOut {
                value: Amount::from_sat(sat),
                script_pubkey: bitcoin::ScriptBuf::new(),
            }],
            ..tx(n)
        }
    }
    fn steps(stage: Stage, state: &State) -> Vec<Step> {
        let row = RecoveryRow {
            id: [1; 32],
            format: FORMAT,
            stage: stage.as_str().into(),
            irrevocable: !matches!(stage, Stage::Claiming | Stage::Claimed),
            error: None,
            state: state.encode(),
            created_at: 0,
        };
        view(&row).unwrap().steps
    }
    fn shape(steps: &[Step]) -> Vec<(StepKind, Mark)> {
        steps.iter().map(|s| (s.kind, s.mark)).collect()
    }
    /// A recovery whose request and publication are in blocks.
    fn requested() -> State {
        State {
            amount: 5_000,
            r: Some(tx(1)),
            r_height: Some(100),
            p: Some(tx(2)),
            p_height: Some(101),
            ..State::default()
        }
    }
    /// One the hub answered, to 3,000 sat.
    fn answered() -> State {
        State {
            response: Some(tx(3)),
            response_height: Some(105),
            reduced: Some(3_000),
            deadline: Some(200),
            ..requested()
        }
    }
    /// One she contested, the contest in a block.
    fn contested() -> State {
        State {
            accepted: Some(false),
            contest: Some(tx(4)),
            contest_height: Some(107),
            deadline: Some(210),
            ..answered()
        }
    }
    fn asserted(verified: bool) -> State {
        State {
            assertion: Some(tx(5)),
            assertion_height: Some(110),
            verified: Some(verified),
            ..contested()
        }
    }
    const FORCED: [(StepKind, Mark); 3] = [(Claimed, Done), (Request, Done), (Publication, Done)];

    #[test]
    fn a_claim_not_yet_requested_waits_on_its_request() {
        let claimed = State {
            amount: 5_000,
            next_at: Some(110),
            ..State::default()
        };
        let got = steps(Stage::Claimed, &claimed);
        assert_eq!(
            shape(&got),
            [
                (Claimed, Done),
                (Request, Now),
                (Publication, Next),
                (Sweep, Next)
            ]
        );
        assert_eq!(got[0].amount, Some(5_000));
        assert_eq!(
            (got[1].by, got[1].height, got[1].txid),
            (Some(110), None, None)
        );
        assert_eq!(shape(&steps(Stage::Claiming, &claimed))[0], (Claimed, Now));
        // Signed, and on its way into a block: its id is known already.
        let signed = State {
            r: Some(tx(1)),
            p: Some(tx(2)),
            ..claimed
        };
        let got = steps(Stage::Published, &signed);
        assert_eq!(got[1].txid, id(1));
        assert_eq!(
            shape(&got),
            [
                (Claimed, Done),
                (Request, Now),
                (Publication, Next),
                (Sweep, Next)
            ]
        );
        let got = steps(
            Stage::Published,
            &State {
                r_height: Some(100),
                ..signed
            },
        );
        assert_eq!(
            shape(&got),
            [
                (Claimed, Done),
                (Request, Done),
                (Publication, Now),
                (Sweep, Next)
            ]
        );
        assert_eq!((got[1].height, got[2].txid), (Some(100), id(2)));
    }

    #[test]
    fn a_request_in_a_block_waits_for_the_hub_to_answer_or_its_window_to_pass() {
        let state = State {
            next_at: Some(150),
            ..requested()
        };
        let got = steps(Stage::Requested, &state);
        assert_eq!(
            shape(&got),
            [
                (Claimed, Done),
                (Request, Done),
                (Publication, Done),
                (AnswerWindow, Now),
                (Sweep, Next)
            ]
        );
        assert_eq!((got[1].txid, got[1].height), (id(1), Some(100)));
        assert_eq!((got[2].txid, got[2].height), (id(2), Some(101)));
        assert_eq!((got[3].by, got[4].by), (Some(150), None));
        // Her claim's slot taken by the hub's reclaim: no publication.
        let reclaimed = State {
            reclaimed: true,
            p_height: None,
            ..state
        };
        assert_eq!(
            shape(&steps(Stage::Requested, &reclaimed)),
            [
                (Claimed, Done),
                (Request, Done),
                (AnswerWindow, Now),
                (Sweep, Next)
            ]
        );
    }

    #[test]
    fn a_window_that_passed_pays_back_and_is_swept() {
        let timed = State {
            payout: Some(tx(6)),
            payout_name: Some("request_timeout".into()),
            next_at: Some(160),
            ..requested()
        };
        let mut want = FORCED[..2].to_vec();
        want.extend([(Publication, Done), (Payback, Now), (Sweep, Next)]);
        let got = steps(Stage::TimingOut, &timed);
        assert_eq!(shape(&got), want);
        assert_eq!(
            (got[3].txid, got[3].height, got[3].by),
            (id(6), None, Some(160))
        );

        let paid = State {
            payout_height: Some(158),
            next_at: Some(170),
            ..timed
        };
        let got = steps(Stage::TimedOut, &paid);
        assert_eq!(shape(&got)[3..], [(Payback, Done), (Sweep, Now)]);
        assert_eq!(
            (got[3].height, got[3].by, got[4].by),
            (Some(158), None, Some(170))
        );

        let sweeping = State {
            sweep: Some(paying(7, 4_900)),
            next_at: None,
            ..paid
        };
        let got = steps(Stage::Sweeping, &sweeping);
        assert_eq!(shape(&got)[3..], [(Payback, Done), (Sweep, Now)]);
        assert_eq!(
            (got[4].txid, got[4].height),
            (Some(paying(7, 4_900).compute_txid()), None)
        );

        let done = State {
            swept_height: Some(172),
            ..sweeping
        };
        let got = steps(Stage::Done, &done);
        assert_eq!(shape(&got)[3..], [(Payback, Done), (Sweep, Done)]);
        assert_eq!((got[4].height, got[4].amount), (Some(172), Some(4_900)));
        assert!(!got.iter().any(|s| s.mark == Now));
    }

    #[test]
    fn an_answer_she_lets_stand_is_paid_by_its_timeout_and_swept() {
        let checking = answered();
        let got = steps(Stage::Answered, &checking);
        let mut want = FORCED.to_vec();
        want.extend([(Answer, Now), (Sweep, Next)]);
        assert_eq!(shape(&got), want);
        assert_eq!(
            (got[3].txid, got[3].height, got[3].amount),
            (id(3), Some(105), Some(3_000))
        );
        let accepted = State {
            accepted: Some(true),
            next_at: Some(200),
            ..checking
        };
        let got = steps(Stage::Answered, &accepted);
        let mut want = FORCED.to_vec();
        want.extend([(Answer, Done), (Payout, Now), (Sweep, Next)]);
        assert_eq!(shape(&got), want);
        assert_eq!((got[4].by, got[3].by), (Some(200), None));

        let paid = State {
            payout: Some(tx(8)),
            payout_name: Some("respond_timeout".into()),
            payout_height: Some(203),
            ..accepted
        };
        let got = steps(Stage::Paid, &paid);
        let mut want = FORCED.to_vec();
        want.extend([(Answer, Done), (Payout, Done), (Sweep, Now)]);
        assert_eq!(shape(&got), want);
        assert_eq!((got[4].txid, got[4].height), (id(8), Some(203)));
        let done = State {
            sweep: Some(paying(9, 2_900)),
            swept_height: Some(210),
            ..paid
        };
        let got = steps(Stage::Done, &done);
        assert_eq!(
            got.last().map(|s| (s.kind, s.mark, s.amount)),
            Some((Sweep, Done, Some(2_900)))
        );
    }

    #[test]
    fn a_contested_answer_is_followed_through_the_hubs_proof_to_its_payout() {
        let contesting = State {
            contest_height: None,
            next_at: Some(190),
            ..contested()
        };
        let got = steps(Stage::Contesting, &contesting);
        let mut want = FORCED.to_vec();
        want.extend([(Answer, Done), (Contest, Now), (Sweep, Next)]);
        assert_eq!(shape(&got), want);
        assert_eq!(
            (got[4].txid, got[4].height, got[4].by),
            (id(4), None, Some(190))
        );

        let got = steps(Stage::Contested, &contested());
        let mut want = FORCED.to_vec();
        want.extend([(Answer, Done), (Contest, Done), (Proof, Now), (Sweep, Next)]);
        assert_eq!(shape(&got), want);
        assert_eq!(
            (got[4].height, got[5].by, got[5].txid),
            (Some(107), Some(210), None)
        );

        let mut proved = asserted(true);
        proved.next_at = Some(250);
        let got = steps(Stage::Asserted, &proved);
        let mut want = FORCED.to_vec();
        want.extend([
            (Answer, Done),
            (Contest, Done),
            (Proof, Done),
            (Payout, Now),
            (Sweep, Next),
        ]);
        assert_eq!(shape(&got), want);
        assert_eq!(
            (got[5].txid, got[5].height, got[6].by),
            (id(5), Some(110), Some(250))
        );

        let paid = State {
            payout: Some(tx(8)),
            payout_name: Some("success".into()),
            payout_height: Some(255),
            ..proved
        };
        let got = steps(Stage::Paid, &paid);
        assert_eq!(shape(&got)[6..], [(Payout, Done), (Sweep, Now)]);
        assert_eq!(got[6].height, Some(255));
    }

    #[test]
    fn a_proof_that_fails_is_challenged_and_the_failure_pays_her_claim() {
        let bad = asserted(false);
        let mut head = FORCED.to_vec();
        head.extend([(Answer, Done), (Contest, Done), (BadProof, Done)]);
        let got = steps(Stage::Asserted, &bad);
        let mut want = head.clone();
        want.extend([(Challenge, Now), (Payback, Next), (Sweep, Next)]);
        assert_eq!(shape(&got), want);

        let challenging = State {
            challenge: Some(tx(6)),
            next_at: Some(260),
            ..bad
        };
        let got = steps(Stage::Challenging, &challenging);
        assert_eq!(shape(&got), want);
        assert_eq!((got[6].txid, got[6].by), (id(6), Some(260)));

        let challenged = State {
            challenge_height: Some(115),
            next_at: Some(300),
            ..challenging
        };
        let got = steps(Stage::Challenged, &challenged);
        let mut want = head.clone();
        want.extend([(Challenge, Done), (Payback, Now), (Sweep, Next)]);
        assert_eq!(shape(&got), want);
        assert_eq!((got[6].height, got[7].by), (Some(115), Some(300)));

        let paid = State {
            payout: Some(tx(7)),
            payout_name: Some("failure".into()),
            payout_height: Some(301),
            ..challenged
        };
        let got = steps(Stage::TimedOut, &paid);
        let mut want = head;
        want.extend([(Challenge, Done), (Payback, Done), (Sweep, Now)]);
        assert_eq!(shape(&got), want);
        assert_eq!((got[7].txid, got[7].height), (id(7), Some(301)));
    }

    #[test]
    fn a_close_on_a_fold_waits_for_it_and_is_over_when_it_confirmed() {
        let signed = State {
            amount: 5_000,
            fold: Some(tx(1)),
            ..State::default()
        };
        let got = steps(Stage::Folding, &signed);
        assert_eq!(shape(&got), [(Claimed, Done), (Fold, Now)]);
        assert_eq!((got[1].txid, got[1].height), (id(1), None));
        let done = State {
            fold: Some(paying(1, 5_400)),
            fold_height: Some(120),
            ..signed
        };
        let got = steps(Stage::Done, &done);
        assert_eq!(shape(&got), [(Claimed, Done), (Fold, Done)]);
        assert_eq!((got[1].height, got[1].amount), (Some(120), Some(5_400)));
        // Her forced close under way, the fold confirmed anyway.
        let late = State {
            r: Some(tx(2)),
            r_height: Some(110),
            ..done
        };
        let got = steps(Stage::Done, &late);
        assert_eq!(
            shape(&got),
            [(Claimed, Done), (Request, Done), (Fold, Done)]
        );
    }

    #[test]
    fn a_close_that_gave_up_on_its_fold_goes_on_as_a_forced_close() {
        let escalated = State {
            amount: 5_000,
            folds: vec!["ab".repeat(32)],
            fold: Some(tx(1)),
            next_at: Some(130),
            ..State::default()
        };
        let got = steps(Stage::Claimed, &escalated);
        assert_eq!(
            shape(&got),
            [
                (Claimed, Done),
                (Request, Now),
                (Publication, Next),
                (Sweep, Next)
            ]
        );
        assert_eq!(got[1].by, Some(130));
    }

    #[test]
    fn a_contract_lost_ends_what_happened_before_with_the_loss() {
        let got = steps(Stage::Lost, &State::default());
        assert_eq!(shape(&got), [(Claimed, Done), (Lost, Done)]);
        let got = steps(Stage::Lost, &requested());
        assert_eq!(
            shape(&got),
            [
                (Claimed, Done),
                (Request, Done),
                (Publication, Done),
                (Lost, Done)
            ]
        );
        assert_eq!(got[1].txid, id(1));
        let got = steps(Stage::Lost, &answered());
        assert_eq!(got[3].kind, Answer);
        assert_eq!(got.len(), 5);
    }

    /// A state an older release kept: no heights, no contest of hers.
    #[test]
    fn a_state_an_older_release_kept_lacks_what_it_did_not_keep() {
        let old = State {
            amount: 5_000,
            r: Some(tx(1)),
            p: Some(tx(2)),
            response: Some(tx(3)),
            reduced: Some(3_000),
            assertion: Some(tx(5)),
            verified: Some(true),
            ..State::default()
        };
        let got = steps(Stage::Asserted, &old);
        assert_eq!(
            shape(&got),
            [
                (Claimed, Done),
                (Request, Done),
                (Publication, Done),
                (Answer, Done),
                (Proof, Done),
                (Payout, Now),
                (Sweep, Next)
            ]
        );
        assert!(got.iter().all(|s| s.height.is_none() && s.by.is_none()));
        assert_eq!(got[3].amount, Some(3_000));
        // Past its terminal, the same: no contest, no heights.
        let paid = State {
            payout: Some(tx(8)),
            payout_name: Some("success".into()),
            ..old
        };
        let got = steps(Stage::Paid, &paid);
        assert_eq!(
            shape(&got),
            [
                (Claimed, Done),
                (Request, Done),
                (Publication, Done),
                (Answer, Done),
                (Proof, Done),
                (Payout, Done),
                (Sweep, Now)
            ]
        );
        // A contest that was made, its block not kept: a step without it.
        let got = steps(
            Stage::Contested,
            &State {
                contest: None,
                contest_height: None,
                ..contested()
            },
        );
        assert_eq!(shape(&got)[4], (Contest, Done));
        assert_eq!(got[4].txid, None);
        // Nothing at all kept but her claim.
        let bare = steps(Stage::Requested, &State::default());
        assert_eq!(bare.len(), 5);
    }

    #[test]
    fn a_recovery_not_over_waits_on_one_step_and_one_over_on_none() {
        let pinned = State {
            payout: Some(tx(8)),
            payout_name: Some("request_timeout".into()),
            ..requested()
        };
        for stage in Stage::ALL {
            let got = steps(stage, &pinned);
            let now = got.iter().filter(|s| s.mark == Now).count();
            assert_eq!(now, usize::from(!stage.over()), "{stage:?}: {got:?}");
            // Done steps first, then the one now, then those to come.
            let marks: Vec<_> = got.iter().map(|s| s.mark).collect();
            assert!(
                marks.windows(2).all(|w| rank(w[0]) <= rank(w[1])),
                "{stage:?}: {marks:?}"
            );
            assert!(got.iter().all(|s| s.mark != Done || s.by.is_none()));
        }
    }
    fn rank(mark: Mark) -> u8 {
        match mark {
            Done => 0,
            Now => 1,
            Next => 2,
        }
    }
}
