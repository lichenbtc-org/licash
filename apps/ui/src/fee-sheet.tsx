// A fee in a row that opens what it is made of, after Android's FeeLine and
// FeeSheet (Fees.kt): its amount and share on the row, its parts by who
// gets them in the sheet, and what is known and not said plainly.

import { useState } from "preact/hooks";
import { breakdown, moreLines, type FeeBreakdown } from "./fees";
import { msat, msatGroup, share } from "./format";
import { Breakdown, feePart } from "./breakdown";
import { Line, More, Say, Sheet, Value } from "./parts";

/** The fee `fee` of `amount` (msat) as a row: `value` if not its amount; a tap opens `parts`. */
export function FeeLine(props: { label: string; fee: number; amount: number; value?: string; parts?: FeeBreakdown; testid?: string }) {
  const [showing, setShowing] = useState(false);
  const value = props.value ?? (props.fee === 0 ? "None" : msat(props.fee));
  return (
    <>
      <button class="line fee-line" onClick={() => setShowing(true)} data-testid={props.testid ?? "fee"} aria-haspopup="dialog">
        <span class="label">{props.label}</span>
        <span class="value">
          <Value value={value} />
          {share(props.fee, props.amount) ? <span class="quiet-part"> · {share(props.fee, props.amount)}</span> : null}
        </span>
      </button>
      {showing ? <FeeSheet fee={props.parts ?? breakdown(props.amount, props.fee)} close={() => setShowing(false)} /> : null}
    </>
  );
}

/** What a fee is made of, as one bar of its parts against the fee alone (the amount's share is on its row), and a row of each, all said to the same decimals; the terms it was figured by are for those who want them, under More. */
export function FeeSheet(props: { fee: FeeBreakdown; close: () => void }) {
  const { fee } = props;
  const more = moreLines(fee);
  const parts = (fee.components.length ? fee.components : ([[fee.totalLabel, fee.fee]] as [string, number][])).filter(([, amount]) => amount > 0);
  const said = msatGroup([...parts.map(([, amount]) => amount), fee.fee]);
  const moreSaid = more ? msatGroup(more.map(([, amount]) => amount)) : [];
  return (
    <Sheet title={fee.title} close={props.close}>
      <div data-testid="fee-sheet">
        <Line label={fee.amountLabel} value={msat(fee.amount)} />
        <Breakdown slices={parts.map(([who, amount], i) => ({ label: who, weight: amount, value: said[i]!, part: feePart(who) }))} />
        <Line label={fee.totalLabel} value={said[said.length - 1]!} quiet={share(fee.fee, fee.amount) ?? undefined} />
        <Say text={fee.explanation} />
        {more ? (
          <More>
            {more.map(([label], i) => (
              <Line key={label} label={label} value={moreSaid[i]!} />
            ))}
            <Say text="The relative fee is rounded up to a whole millisatoshi." />
          </More>
        ) : null}
      </div>
    </Sheet>
  );
}
