// What Send shows when the balance is too little (after Android's Send.kt):
// the amount typed with what paying it will cost, bitcoin held to add first,
// nothing held at all, more than any provider can send onchain.

import { useEffect, useState } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { FeeLine } from "./fee-sheet";
import { breakdown } from "./fees";
import { msat, msatOf, sat, shortHost } from "./format";
import { Actions, AmountField, Button, Group, Line, More, Outcome } from "./parts";
import { SEE_COINS } from "./coin-send-logic";
import { RECEIVE_FIRST, addFirst, notEnough, payingUpTo, payoutRangeSaid } from "./send-logic";
import { OfferSheet } from "./choose";
import { MoveCoinSheet } from "./move-in";
import type { Activity, ContractQuote, Hub, PayoutRange, SendableCoin } from "./types";

/**
 * A code to pay in notes with no amount: one typed straight in. What paying
 * it costs is told as it is typed: exact once the wallet knows, else the
 * most a hub would charge. At a hub not added (`visit`), what it costs is
 * told next, once known.
 */
export function TypedAmount(props: {
  header: preact.JSX.Element;
  problem: preact.JSX.Element | null;
  code: string;
  to: string;
  hubs: Hub[] | null;
  visit: boolean;
  amount: string;
  set: (amount: string) => void;
  /** Go on with `msat` typed. */
  next: (msat: number) => void;
  /** Go on with all the notes at the one hub the code names holding the most. */
  all: () => void;
}) {
  const core = useCore();
  const revision = useHostState()?.revision ?? -1;
  const typed = msatOf(props.amount);
  const amount = typed !== null && typed > 0 ? typed : null;
  // What the wallet pays as things stand, at a hub trusted holding enough: none known, a swap or a visit in the way, told next.
  const [exact, setExact] = useState<number | null>(null);
  useEffect(() => {
    setExact(null);
    if (amount === null || props.visit) return;
    let current = true;
    const timer = setTimeout(() => {
      core.call<number | null>("pay_fee", { code: props.code, amount_msat: amount }).then(
        (fee) => current && setExact(fee ?? null),
        () => {},
      );
    }, 250);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [amount, props.code, props.visit, revision]);
  // Else the most a hub would charge: the code may name several.
  const estimated =
    amount === null || props.visit
      ? null
      : (props.hubs ?? []).reduce<{ hub: Hub; fee: number } | null>((best, hub) => {
          const fee = payingUpTo(hub, amount);
          return !best || fee > best.fee ? { hub, fee } : best;
        }, null);
  const fee = exact ?? estimated?.fee ?? null;
  const parts =
    fee !== null && amount !== null && estimated
      ? breakdown(amount, fee, {
          components: [[exact !== null ? "Hub" : "Hub (estimate)", fee]],
          rate: { base_msat: estimated.hub.fee_base_msat, ppm: estimated.hub.fee_ppm },
          noteMsat: estimated.hub.fee_output_msat,
          explanation:
            exact !== null
              ? "What paying costs now, the notes it spends and makes counted."
              : `Upper estimate using current terms at ${shortHost(estimated.hub.url)}, with its fee for each note made. The hub used to pay may charge less.`,
        })
      : undefined;
  const feeValue = fee === null ? "" : fee === 0 ? "None" : exact !== null ? msat(fee) : `Up to ${msat(fee)}`;
  return (
    <main class="page" data-testid="send-amount">
      {props.header}
      <AmountField label="Amount" value={props.amount} set={props.set} testid="amount" />
      {props.visit ? null : (
        <Group>
          <Line label="To" value={props.to} testid="to" />
          <FeeLine label="Fee" fee={fee ?? 0} amount={amount ?? 0} value={feeValue} parts={parts} testid="fee" />
          <Line label="Arrives" value="Instantly" testid="arrives" />
        </Group>
      )}
      {props.problem}
      <Actions follow>
        <Button label={props.visit ? "Continue" : "Pay"} onClick={() => {
            if (amount) props.next(amount);
          }} disabled={!amount} testid="review" />
        {props.visit ? null : <Button label="Send all" kind="quiet" onClick={props.all} testid="all" />}
      </Actions>
    </main>
  );
}

/**
 * Too little to pay with, but bitcoin held or on its way, not in the
 * balance yet: added now if `canAdd`, or protected first if a vault is `offered`.
 */
export function AddFirst(props: {
  header: preact.JSX.Element;
  problem: preact.JSX.Element | null;
  why: string;
  notes: number;
  canAdd: boolean;
  /** The vault a coin held pays for, if one is offered (the sheet of Android's `OfferSheet`). */
  offered: ContractQuote | null;
  /** To the coins that can be sent whole, if an address is being paid and there are some. */
  seeCoins?: () => void;
  /** A coin was moved, the one she chose (the largest at first). */
  moved: (activity: Activity) => void;
  cancel: () => void;
}) {
  const [protecting, setProtecting] = useState(false);
  const [moving, setMoving] = useState(false);
  // The coins she can move, one of which she chooses.
  const coins = useAnswer<SendableCoin[]>("sendable_coins");
  const protectable = props.offered !== null;
  const add = (
    <Button
      label="Move to Licash"
      kind={protectable ? "quiet" : "primary"}
      onClick={() => setMoving(true)}
      disabled={!coins?.length}
      testid="add-to-balance"
    />
  );
  return (
    <main class="page" data-testid="send-short">
      {props.header}
      <Outcome mark="ask" title={notEnough(props.notes)} detail={
          <p class="line-text pre" data-testid="ask">
          {`${props.why}\n\n${addFirst(props.canAdd, protectable)}`}
        </p>
        }>
        {protectable ? <Button label="Open a contract with it" onClick={() => setProtecting(true)} testid="protect-it" /> : null}
        {props.canAdd && protectable ? <More>{add}</More> : null}
        {props.canAdd && !protectable ? add : null}
        {props.seeCoins ? <Button label={SEE_COINS} kind="quiet" onClick={props.seeCoins} testid="see-coins" /> : null}
        <Button label="Cancel" kind="quiet" onClick={props.cancel} testid="cancel" />
      </Outcome>
      {props.problem}
      {protecting && props.offered ? <OfferSheet q={props.offered} close={() => setProtecting(false)} /> : null}
      {moving && coins?.length ? <MoveCoinSheet coins={coins} close={() => setMoving(false)} moved={props.moved} /> : null}
    </main>
  );
}

/** Too little to pay with, and nothing held at all. */
export function NothingYet(props: { header: preact.JSX.Element; why: string; receive: () => void; cancel: () => void }) {
  return (
    <main class="page" data-testid="send-nothing">
      {props.header}
      <Outcome mark="ask" title="Nothing to pay with yet" detail={
          <p class="line-text pre" data-testid="ask">
          {`${props.why}\n\n${RECEIVE_FIRST}`}
        </p>
        }>
        <Button label="Receive" onClick={props.receive} testid="confirm" />
        <Button label="Cancel" kind="quiet" onClick={props.cancel} testid="cancel" />
      </Outcome>
    </main>
  );
}

/** The amount `asked` is outside what providers pay out: `range` said, `nearest` allowed offered instead, if the notes held pay it. */
export function OutsideRange(props: { header: preact.JSX.Element; range: PayoutRange; asked: number | null; nearest: number | null; use: () => Promise<void>; cancel: () => void }) {
  return (
    <main class="page" data-testid="send-outside-range">
      {props.header}
      <Outcome mark="ask" title="Can't send that amount onchain" detail={
          <p class="line-text pre" data-testid="outside-range">
          {payoutRangeSaid(props.range, props.asked)}
        </p>
        }>
        {props.nearest !== null ? <Button label={`Use ${sat(props.nearest)}`} onClick={props.use} testid="use-nearest" /> : null}
        <Button label="Cancel" kind="quiet" onClick={props.cancel} testid="cancel" />
      </Outcome>
    </main>
  );
}
