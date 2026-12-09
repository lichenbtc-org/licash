// The notes of a line of the history, drawn as Android draws them (Flow.kt
// `NotesFlow`): a line saying how many in and out, and under it the bars,
// spent on the left, made on the right by whom they went to, a curve from each
// to the middle. No identifiers: only how large each note is and where it went.
// Under way, the notes not made yet show faint, as one bar for their part.

import { msatDigits } from "./format";
import { BAR, HEAD, LABEL, ROW, WIDTH, barLength, fit, flowOf, inAndOut, shortTo, sizeOf, spentHeading, type Flow, type PaidTo } from "./notes-flow";
import type { Activity, NotesOf } from "./types";

/** A bar's colour by whom it went to; spent, none. */
const colorOf = (to: PaidTo | null): string => (to === "hub" ? "#C98A2B" : to === "kept" ? "var(--secondary)" : "var(--primary)");

/** A curve from `a` to `b`, leaving and arriving level. */
const curve = (ax: number, ay: number, bx: number, by: number): string => {
  const mid = (ax + bx) / 2;
  return `M${ax} ${ay} C${mid} ${ay} ${mid} ${by} ${bx} ${by}`;
};

export function NotesFlow(props: { activity: Activity; notes: NotesOf }) {
  const flow = flowOf(props.notes);
  if (!flow) return null;
  return <Drawing activity={props.activity} flow={flow} />;
}

function Drawing(props: { activity: Activity; flow: Flow }) {
  const { activity, flow } = props;
  const pending = activity.state === "pending";
  const { height, left, right, most } = sizeOf(flow);
  const shown = flow.out.map((b) => ({ b, notes: b.notes.length ? b.notes : [b.amount] }));
  const leftEdge = WIDTH * 0.36;
  const rightEdge = WIDTH * 0.56;
  const longest = Math.min(leftEdge, WIDTH - rightEdge) - LABEL;
  const middle = { x: (leftEdge + rightEdge) / 2, y: height / 2 };
  const described = `Spent ${flow.spent.map(msatDigits).join(", ") || "none"}. ${shown.map(({ b, notes }) => `${shortTo(activity.kind, b.to)}: ${notes.map(msatDigits).join(", ")}.`).join(" ")}`;
  const text = 15;
  const spentColor = "var(--on-var)";

  const parts: preact.JSX.Element[] = [];
  // Spent: bars ending at the column's edge, amounts outside.
  let y = (height - (HEAD + ROW * left)) / 2;
  parts.push(
    <text key="sh" x={0} y={y + text} class="flow-label" style={{ fill: spentColor }}>
      {fit(spentHeading(flow, activity.kind), leftEdge)}
    </text>,
  );
  y += HEAD;
  const ends: { x: number; y: number }[] = [];
  if (flow.spent.length === 0) ends.push({ x: leftEdge, y: y + ROW / 2 });
  flow.spent.forEach((amount, i) => {
    const len = barLength(amount, most, longest);
    parts.push(<rect key={`s${i}`} x={leftEdge - len} y={y + (ROW - BAR) / 2} width={len} height={BAR} rx={4} style={{ fill: spentColor }} opacity={0.8} />);
    parts.push(
      <text key={`st${i}`} x={leftEdge - len - 4} y={y + text} text-anchor="end" class="flow-label" style={{ fill: spentColor }}>
        {fit(msatDigits(amount), leftEdge - len - 4)}
      </text>,
    );
    ends.push({ x: leftEdge, y: y + ROW / 2 });
    y += ROW;
  });
  const curves = ends.map((e, i) => <path key={`cs${i}`} d={curve(e.x, e.y, middle.x, middle.y)} fill="none" style={{ stroke: spentColor }} stroke-width={1.5} opacity={0.45} />);

  // Made, by whom: a heading, then bars from the column's edge, amounts outside.
  y = (height - (HEAD * shown.length + ROW * right)) / 2;
  shown.forEach(({ b, notes }, g) => {
    const color = colorOf(b.to);
    parts.push(
      <text key={`h${g}`} x={rightEdge} y={y + text} class="flow-label" style={{ fill: color }}>
        {fit(`${shortTo(activity.kind, b.to)} · ${msatDigits(b.amount)}`, WIDTH - rightEdge)}
      </text>,
    );
    y += HEAD;
    const faint = pending && b.notes.length === 0 && b.to !== "hub";
    notes.forEach((amount, i) => {
      const len = barLength(amount, most, longest);
      curves.push(<path key={`c${g}-${i}`} d={curve(middle.x, middle.y, rightEdge, y + ROW / 2)} fill="none" style={{ stroke: color }} stroke-width={1.5} opacity={faint ? 0.25 : 0.55} />);
      parts.push(<rect key={`b${g}-${i}`} x={rightEdge} y={y + (ROW - BAR) / 2} width={len} height={BAR} rx={4} style={{ fill: color }} opacity={faint ? 0.35 : 1} />);
      parts.push(
        <text key={`t${g}-${i}`} x={rightEdge + len + 4} y={y + text} class="flow-label" style={{ fill: color }}>
          {fit(msatDigits(amount), WIDTH - rightEdge - len - 4)}
        </text>,
      );
      y += ROW;
    });
  });
  return (
    <div class="notes-flow">
      <p class="flow-says" data-testid="notes-in-out">
        {inAndOut(flow)}
      </p>
      <svg class="flow-art" viewBox={`0 0 ${WIDTH} ${height}`} role="img" aria-label={described} data-testid="notes-flow">
        {curves}
        {parts}
        <circle cx={middle.x} cy={middle.y} r={3} style={{ fill: spentColor }} />
      </svg>
    </div>
  );
}
