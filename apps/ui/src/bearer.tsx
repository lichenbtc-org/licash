// Bearer notes: money kept in a text or a QR code, which whoever has it can
// take. A secondary way to send and receive, under Send's More: made here
// (an amount, its fee, the risk said, then the code, animated when it is too
// long for one frame), listed with where each stands, taken back while it
// waits, and taken when scanned or pasted. Nothing is taken back by itself,
// and a note never expires.

import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { failureOf } from "./core";
import { keyOf } from "./everyday";
import { FeeLine } from "./fee-sheet";
import { msat, msatOf, shortHost, ago } from "./format";
import { Icon } from "./icons";
import { Actions, AmountField, Button, Copy, Entry, Figures, Group, Host, Line, Outcome, Problem, Qr, Sheet, TopBar } from "./parts";
import { BEARER_CLAIMED, BEARER_WARNING, attemptTake, makePlan, frameIndex, isWaiting, newestFirst, stateWords, takePlan, takenFee } from "./bearer-logic";
import { useRouter } from "./router";
import { explain } from "./send-logic";
import type { Activity, BearerItem, BearerQuote, BearerScanned, Failure } from "./types";

/** The most characters a lone frame may have and still be drawn as a code. */
const MOST_STATIC = 1500;

/** The frame of an animated code to draw now: each of `bearer_frames` in turn, `bearer_frame_ms` apart. */
function useFrame(text: string): { frame: string | null; animated: boolean } {
  const core = useCore();
  const [frames, setFrames] = useState<string[] | null>(null);
  const [ms, setMs] = useState(200);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    let current = true;
    setFrames(null);
    setTick(0);
    core.call<string[]>("bearer_frames", { text }).then(
      (found) => current && setFrames(found),
      // No frames from the wallet: the text alone, if one code holds it.
      () => current && setFrames(text.length <= MOST_STATIC ? [text] : []),
    );
    core.call<number>("bearer_frame_ms").then(
      (found) => current && found > 0 && setMs(found),
      () => {},
    );
    return () => {
      current = false;
    };
  }, [core, text]);
  const count = frames?.length ?? 0;
  useEffect(() => {
    if (count < 2) return;
    const timer = setInterval(() => setTick((n) => n + 1), ms);
    return () => clearInterval(timer);
  }, [count, ms]);
  return { frame: frames?.[frameIndex(tick, count)] ?? null, animated: count > 1 };
}

/** A note waiting: its code to be scanned, its text to copy or share. */
function BearerNote(props: { text: string }) {
  const { frame, animated } = useFrame(props.text);
  return (
    <div class="address" data-testid="bearer-note">
      {frame ? <Qr text={frame} /> : <p class="loading">Making the code…</p>}
      {animated ? (
        <p class="quiet center wrap" data-testid="bearer-animated">
          Animated code: keep it in view until the other wallet has read all of it.
        </p>
      ) : null}
      <Copy text={props.text} testid="bearer-text" />
    </div>
  );
}

/** What Send offers beside paying: a bearer note made, and those made or taken. */
export function SendMore(props: { close: () => void }) {
  const router = useRouter();
  const go = (sub?: string) => {
    props.close();
    router.push({ page: "bearer", sub });
  };
  return (
    <Sheet title="More" close={props.close}>
      <Group>
        <Entry title="Send as a bearer note" sub="A code anyone who has it can take" onClick={() => go("make")} testid="more-bearer-make" />
        <Entry title="Bearer notes" sub="Those waiting, and what became of them" onClick={() => go()} testid="more-bearers" />
      </Group>
    </Sheet>
  );
}

/** The bearer notes pages: the list, and making one. */
export function Bearers() {
  const router = useRouter();
  return router.route.sub === "make" ? <MakeBearer /> : <BearerList />;
}

// ---- Making ----

type Making = { at: "amount" } | { at: "review"; amountMsat: number } | { at: "made"; item: BearerItem };

function MakeBearer() {
  const router = useRouter();
  const [step, setStep] = useState<Making>({ at: "amount" });
  const [amount, setAmount] = useState("");
  const typed = msatOf(amount);
  const amountMsat = typed !== null && typed > 0 ? typed : null;
  const header = <TopBar title="Bearer note" back={() => router.pop()} />;
  switch (step.at) {
    case "amount":
      return (
        <main class="page" data-testid="bearer-amount">
          {header}
          <AmountField label="Amount" value={amount} set={setAmount} testid="amount" />
          <Actions follow>
            <Button label="Review" onClick={() => setStep({ at: "review", amountMsat: amountMsat! })} disabled={!amountMsat} testid="review" />
          </Actions>
        </main>
      );
    case "review":
      return <ReviewBearer amountMsat={step.amountMsat} header={header} back={() => setStep({ at: "amount" })} made={(item) => setStep({ at: "made", item })} />;
    case "made":
      return (
        <main class="page" data-testid="bearer-made">
          {header}
          <MadeNote item={step.item} done={() => router.pop()} list={() => router.replace({ page: "bearer" })} />
        </main>
      );
  }
}

/** What making a note of `amountMsat` costs, as `quote_bearer` says, asked again when the wallet's notes change: a failure (too little, say) or the quote, none yet. */
function useBearerQuote(amountMsat: number): { quote: BearerQuote | null; failure: Failure | null } {
  const core = useCore();
  const revision = useHostState()?.revision ?? -1;
  const [found, setFound] = useState<{ quote: BearerQuote | null; failure: Failure | null }>({ quote: null, failure: null });
  useEffect(() => {
    let current = true;
    core.call<BearerQuote>("quote_bearer", { hub: null, amount_msat: amountMsat }).then(
      (quote) => current && setFound({ quote, failure: null }),
      (e) => current && setFound({ quote: null, failure: failureOf(e) }),
    );
    return () => {
      current = false;
    };
  }, [core, amountMsat, revision]);
  return found;
}

/** The step before making: the exact fee at the hub it is made at, what taking it will cost, the risk said. */
function ReviewBearer(props: { amountMsat: number; header: ComponentChildren; back: () => void; made: (item: BearerItem) => void }) {
  const core = useCore();
  const amountMsat = props.amountMsat;
  const { quote, failure: unquoted } = useBearerQuote(amountMsat);
  const [failure, setFailure] = useState<Failure | null>(null);
  const plan = quote ? makePlan(quote, amountMsat) : null;
  const make = async () => {
    if (!quote) return;
    setFailure(null);
    try {
      // At the hub quoted, so that the fee made is the fee shown.
      props.made(await core.call<BearerItem>("make_bearer", { hub: quote.hub, amount_msat: amountMsat }));
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  const shown = unquoted ?? failure;
  return (
    <main class="page" data-testid="bearer-review">
      {props.header}
      <Figures msat={amountMsat} testid="review-amount" />
      <Group>
        {quote ? <FeeLine label="Fee" fee={quote.fee_msat} amount={amountMsat} testid="fee" /> : null}
        {quote ? <Line label="Hub" value={<Host url={quote.hub} />} testid="hub" /> : null}
        {plan ? <Line label="Fee to take it" value={plan.takeFee} testid="take-fee" /> : null}
      </Group>
      {plan?.warning ? (
        <p class="hint error center" data-testid="not-takeable">
          {plan.warning}
        </p>
      ) : null}
      <p class="line-text center wrap" data-testid="bearer-warning">
        {BEARER_WARNING}
      </p>
      {shown ? <Problem title="Couldn't make it" failure={{ ...shown, message: explain(shown) }} /> : null}
      <Actions follow>
        <Button label="Make bearer note" onClick={make} disabled={!quote} testid="make" />
        <Button label="Back" kind="quiet" onClick={props.back} testid="back" />
      </Actions>
    </main>
  );
}

/** What making a note came to: its code if it waits, else where it stands. */
function MadeNote(props: { item: BearerItem; done: () => void; list: () => void }) {
  const item = props.item;
  if (isWaiting(item)) {
    return (
      <Outcome
        mark="done"
        title="Bearer note ready"
        line={msat(item.amount_msat)}
        cheer
        detail={
          <>
            <BearerNote text={item.text!} />
            <p class="line-text center wrap" data-testid="bearer-warning">
              {BEARER_WARNING}
            </p>
          </>
        }
      >
        <Button label="Done" onClick={props.done} testid="done" />
      </Outcome>
    );
  }
  if (item.state === "failed") {
    return (
      <Outcome mark="failed" title="Couldn't make it" line={item.reason ?? "Nothing was kept."}>
        <Button label="Done" onClick={props.done} testid="done" />
      </Outcome>
    );
  }
  return (
    <Outcome mark="waiting" title={stateWords(item)} line="Its code shows under Bearer notes once it is made.">
      <Button label="Bearer notes" onClick={props.list} testid="bearers-open" />
      <Button label="Done" kind="quiet" onClick={props.done} testid="done" />
    </Outcome>
  );
}

// ---- The list ----

function BearerList() {
  const core = useCore();
  const router = useRouter();
  const [again, setAgain] = useState(0);
  const items = useAnswer<BearerItem[]>("bearers", undefined, again);
  const [checking, setChecking] = useState(false);
  const [soft, setSoft] = useState<Failure | null>(null);
  // The note opened, as it was: the list changing under its result (taken back) leaves the sheet as it is.
  const [open, setOpen] = useState<BearerItem | null>(null);
  // Asked of the hubs, never acted on: a note is only taken back when its owner says so.
  const check = async () => {
    setChecking(true);
    setSoft(null);
    try {
      await core.call("check_bearers");
    } catch (e) {
      setSoft(failureOf(e));
    } finally {
      setChecking(false);
      setAgain((n) => n + 1);
    }
  };
  useEffect(() => {
    void check();
  }, [core]);
  const list = newestFirst(items ?? []);
  const now = Date.now() / 1000;
  return (
    <main class="page" data-testid="bearers-page">
      <TopBar title="Bearer notes" back={() => router.pop()}>
        <button class="icon-button" aria-label="Check again" disabled={checking} aria-busy={checking} onClick={() => void check()} data-testid="bearers-refresh">
          <Icon name="refresh" />
        </button>
      </TopBar>
      {soft ? (
        <p class="hint center wrap" data-testid="bearers-soft">
          Couldn't check just now: {explain(soft)}
        </p>
      ) : null}
      {items && !list.length ? <p class="empty start" data-testid="bearers-none">No bearer notes yet</p> : null}
      {list.length ? (
        <Group>
          {list.map((i) => (
            <Entry
              key={i.id}
              title={msat(i.amount_msat)}
              sub={`${stateWords(i)} · ${ago(i.created_at, now)}`}
              wrap
              icon={i.state === "failed" ? "warning" : i.made ? "up" : "down"}
              tone={i.state === "failed" ? "error" : "secondary"}
              onClick={isWaiting(i) ? () => setOpen(i) : undefined}
              testid="bearer-row"
            />
          ))}
        </Group>
      ) : null}
      <Actions follow>
        <Button label="Send as a bearer note" onClick={() => router.push({ page: "bearer", sub: "make" })} testid="bearer-new" />
      </Actions>
      {open ? <WaitingSheet item={open} close={() => setOpen(null)} changed={() => setAgain((n) => n + 1)} /> : null}
    </main>
  );
}

/** A note waiting: its code again, and taking it back, asked first. */
function WaitingSheet(props: { item: BearerItem; close: () => void; changed: () => void }) {
  const core = useCore();
  const item = props.item;
  const [at, setAt] = useState<"show" | "confirm">("show");
  const [working, setWorking] = useState(false);
  const [back, setBack] = useState<{ taken: Activity } | "claimed" | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const takeBack = async () => {
    setFailure(null);
    setWorking(true);
    const took = await attemptTake(() => core.call<Activity>("recover_bearer", { id: item.id }));
    if (took.type === "taken") setBack({ taken: took.activity });
    else if (took.type === "claimed") setBack("claimed");
    else setFailure(took.failure);
    setWorking(false);
    props.changed();
  };
  if (back === "claimed") {
    return (
      <Sheet title="Bearer note" close={props.close}>
        <Outcome mark="failed" title="Already taken" line={BEARER_CLAIMED}>
          <Button label="Done" onClick={props.close} testid="done" />
        </Outcome>
      </Sheet>
    );
  }
  if (back) {
    return (
      <Sheet title="Bearer note" close={props.close}>
        <Outcome mark="done" title="Taken back" line={msat(back.taken.amount_msat)} detail={takenFee(back.taken) ? <p class="quiet center" data-testid="taken-fee">{takenFee(back.taken)}</p> : null} cheer>
          <Button label="Done" onClick={props.close} testid="done" />
        </Outcome>
      </Sheet>
    );
  }
  return (
    <Sheet title="Bearer note" close={props.close} busy={working}>
      {at === "show" ? (
        <>
          <Figures msat={item.amount_msat} testid="bearer-amount-shown" />
          <BearerNote text={item.text!} />
          <p class="line-text center wrap">{BEARER_WARNING}</p>
          <Button label="Done" onClick={props.close} testid="done" />
          <Button label="Take back" kind="quiet" onClick={() => setAt("confirm")} testid="take-back" />
        </>
      ) : (
        <>
          <p class="line-text center wrap" data-testid="take-back-ask">
            Take {msat(item.amount_msat)} back? Whoever has a copy of this note can then no longer take it.
          </p>
          {failure ? <Problem title="Couldn't take it back" failure={{ ...failure, message: explain(failure) }} /> : null}
          <Button label="Take back" kind="danger" onClick={takeBack} testid="take-back-confirm" />
          <Button label="Cancel" kind="quiet" onClick={() => setAt("show")} disabled={working} testid="cancel" />
        </>
      )}
    </Sheet>
  );
}

// ---- Taking ----

/** A bearer note read by Send: what taking it gives, then taken (or, if it is this wallet's own, taken back). */
export function BearerTake(props: { header: preact.JSX.Element; scanned: BearerScanned; back: () => void }) {
  const core = useCore();
  const router = useRouter();
  const s = props.scanned;
  const [result, setResult] = useState<{ title: string; taken: Activity } | "claimed" | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const plan = takePlan(s, s.made_here);
  const run = (title: string, call: () => Promise<Activity>) => async () => {
    setFailure(null);
    const took = await attemptTake(call);
    if (took.type === "taken") setResult({ title, taken: took.activity });
    else if (took.type === "claimed") setResult("claimed");
    else setFailure({ ...took.failure, message: explain(took.failure) });
  };
  const take = (trust: boolean) => run("Received", () => core.call<Activity>("take_bearer", { text: s.text, trust }));
  const takeBack = run("Taken back", () => core.call<Activity>("recover_bearer", { id: s.id }));
  if (result === "claimed") {
    return (
      <main class="page" data-testid="send-bearer-claimed">
        {props.header}
        <Outcome mark="failed" title="Already taken" line={BEARER_CLAIMED}>
          <Button label="Done" onClick={props.back} testid="done" />
        </Outcome>
      </main>
    );
  }
  if (result) {
    const { title, taken } = result;
    const cost = takenFee(taken);
    return (
      <main class="page" data-testid="send-done">
        {props.header}
        <Outcome mark="done" title={title} line={msat(taken.amount_msat)} detail={cost ? <p class="quiet center" data-testid="taken-fee">{cost}</p> : null} cheer>
          <Button label="Done" onClick={props.back} testid="done" />
          <Button label="See progress" kind="quiet" onClick={() => router.replace({ page: "details", sub: keyOf(taken) })} testid="see-progress" />
        </Outcome>
      </main>
    );
  }
  if (s.made_here) {
    const waiting = s.state === "waiting";
    return (
      <main class="page" data-testid="send-bearer">
        {props.header}
        <Outcome
          mark="ask"
          title="This is your own bearer note"
          detail={waiting && (plan.fee !== null || plan.hint) ? <p class="quiet center wrap" data-testid="take-hint">{plan.hint ?? `Fee to take it back: ${plan.fee}`}</p> : null}
          line={waiting ? `${msat(s.amount_msat)}, still waiting. You can take it back.` : `${msat(s.amount_msat)}: ${s.state ? stateWords({ state: s.state, reason: null }).toLowerCase() : "not waiting"}.`}
        >
          {waiting ? <Button label={plan.button} onClick={takeBack} disabled={!plan.canTake} testid="take-back" /> : null}
          <Button label={waiting ? "Cancel" : "Done"} kind={waiting ? "quiet" : "primary"} onClick={props.back} testid="cancel" />
        </Outcome>
        {failure ? <Problem title="Couldn't take it back" failure={failure} /> : null}
      </main>
    );
  }
  return (
    <main class="page" data-testid="send-bearer">
      {props.header}
      <Figures msat={s.amount_msat} testid="review-amount" />
      {!s.trusted ? (
        <p class="quiet center wrap" data-testid="not-added">
          At {shortHost(s.hub)}, a hub you have not added
        </p>
      ) : null}
      <Group>
        <Line label="Hub" value={<Host url={s.hub} />} testid="hub" />
        {plan.fee !== null ? <Line label="Fee to take it" value={plan.fee} testid="fee" /> : null}
      </Group>
      {plan.hint ? <p class="quiet center wrap" data-testid="take-hint">{plan.hint}</p> : null}
      <p class="line-text center wrap" data-testid="bearer-take-warning">
        Once taken, this note is yours alone: anyone else holding a copy can no longer take it.
      </p>
      {failure ? <Problem title="Couldn't take it" failure={failure} /> : null}
      <Actions follow>
        <Button label={plan.button} onClick={take(!s.trusted)} disabled={!plan.canTake} testid="take" />
        <Button label="Cancel" kind="quiet" onClick={props.back} testid="cancel" />
      </Actions>
    </main>
  );
}
