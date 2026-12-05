// A fee in a row that opens what it is made of, after Android's FeeLine and
// FeeSheet (Fees.kt): its amount and share on the row, its parts by who
// gets them in the sheet, and what is known and not said plainly.

import { useState } from "preact/hooks";
import type { ComponentChildren } from "preact";
import { rateLines, breakdown, type FeeBreakdown } from "./fees";
import { msat, share } from "./format";
import { Line, Say, Sheet } from "./parts";

/** The fee `fee` of `amount` (msat) as a row: `value` if not its amount; a tap opens `parts`. */
export function FeeLine(props: { label: string; fee: number; amount: number; value?: string; parts?: FeeBreakdown; testid?: string }) {
  const [showing, setShowing] = useState(false);
  const value = props.value ?? (props.fee === 0 ? "None" : msat(props.fee));
  return (
    <>
      <button class="line fee-line" onClick={() => setShowing(true)} data-testid={props.testid ?? "fee"} aria-haspopup="dialog">
        <span class="label">{props.label}</span>
        <span class="value">
          {value}
          {share(props.fee, props.amount) ? <span class="quiet-part"> · {share(props.fee, props.amount)}</span> : null}
        </span>
      </button>
      {showing ? <FeeSheet fee={props.parts ?? breakdown(props.amount, props.fee)} close={() => setShowing(false)} /> : null}
    </>
  );
}

export function FeeSheet(props: { fee: FeeBreakdown; close: () => void }) {
  const { fee } = props;
  const line = (label: ComponentChildren, amount: number, of?: number) => <Line key={String(label)} label={label} value={msat(amount)} quiet={of === undefined ? undefined : (share(amount, of) ?? undefined)} />;
  const rate = rateLines(fee);
  return (
    <Sheet title={fee.title} close={props.close}>
      <div data-testid="fee-sheet">
        {line(fee.amountLabel, fee.amount)}
        {fee.components.map(([who, amount]) => line(who, amount, fee.amount))}
        {rate.map(([label, value]) => (
          <Line key={label} label={label} value={value} />
        ))}
        {rate.length ? <Say text="The relative fee is rounded up to a whole millisatoshi." /> : null}
        {line(fee.totalLabel, fee.fee, fee.amount)}
        <Say text={fee.explanation} />
      </div>
    </Sheet>
  );
}
