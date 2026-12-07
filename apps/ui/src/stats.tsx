// Stats, after Android's Stats.kt: what came in and went out in a day, week,
// month, year or all of it, what it cost and how long it took. Worked out here
// from the host's own records (`stats`, `balance_over`, `balance_samples`);
// the balance is drawn as an inline SVG, no chart library.

import { useEffect, useState } from "preact/hooks";
import { useCore, useDesktop, useHostState } from "./app";
import { failureOf } from "./core";
import {
  PERIODS,
  WAYS,
  averaged,
  barOf,
  change,
  chartPaths,
  instants,
  periodLabel,
  ppmShare,
  spanOf,
  summarize,
  took,
  totalOf,
  type Costs,
  type Period,
  type Summary,
  type Tally,
} from "./everyday";
import { digits, msat, msatExact, share } from "./format";
import { Icon } from "./icons";
import { Entry, Group, Host, Info, Line, More, Segmented, Sheet, TopBar } from "./parts";
import { useAdvanced } from "./prefs";
import { useRouter } from "./router";
import type { BalancePoint, BalanceSample, Stats as StatsRecords, Way } from "./types";

const SAID: Record<Way, string> = { licash: "In Licash", lightning: "Over Lightning", bitcoin: "Onchain" };
const lower = (s: string) => s.charAt(0).toLowerCase() + s.slice(1);
const cost = (fee: number, ppm: number | null) => (fee === 0 ? "None" : msatExact(fee) + (ppmShare(ppm) ? ` · ${ppmShare(ppm)}` : ""));
const tallied = (t: Tally) => `${digits(t.count)} · ${msat(t.amount)}`;

export function Stats() {
  const core = useCore();
  const router = useRouter();
  const state = useHostState();
  const [advanced] = useAdvanced();
  const [period, setPeriod] = useState<Period>("month");
  const [back, setBack] = useState(0);
  const [failure, setFailure] = useState<string | null>(null);
  const [records, setRecords] = useState<StatsRecords | null>(null);
  const [points, setPoints] = useState<BalancePoint[]>([]);
  const [samples, setSamples] = useState<BalanceSample[] | null | "unread">(null);
  const now = Math.floor(Date.now() / 1000);
  const revision = state?.revision ?? -1;
  const first = records?.events.reduce<number | null>((m, e) => (e.at === null ? m : m === null ? e.at : Math.min(m, e.at)), null) ?? null;
  const shown = spanOf(period, now, back);
  const wide = useDesktop();

  useEffect(() => {
    let current = true;
    core.call<StatsRecords>("stats").then(
      (s) => current && (setRecords(s), setFailure(null)),
      (e) => current && setFailure(failureOf(e).message),
    );
    core.call<BalanceSample[]>("balance_samples").then(
      (s) => current && setSamples(s),
      () => current && setSamples("unread"),
    );
    return () => {
      current = false;
    };
  }, [core, revision]);
  const at = instants(shown, now, first);
  const key = at.join(",");
  useEffect(() => {
    let current = true;
    core.call<BalancePoint[]>("balance_over", { instants: at }).then(
      (p) => current && setPoints(p),
      () => {},
    );
    return () => {
      current = false;
    };
  }, [core, key, revision]);

  const summary = records ? summarize(records.events, records.unlinks, shown) : null;
  const choose = (p: Period) => {
    setPeriod(p);
    setBack(0);
  };
  return (
    <main class={wide ? "page wide-stats" : "page"} data-testid="stats">
      <TopBar title="Stats" back={() => router.pop()}>
        <Info title="Stats" text={`Worked out ${core.kind === "web" ? "in this browser" : "on your computer"} from your own payments. Fees count once paid; a payment that failed costs nothing. Usual is the middle of them, so one odd payment does not move it; the average is in the details.`} />
      </TopBar>
      <Segmented name="period" label="Period" chosen={period} choose={choose} options={PERIODS.map((p) => ({ value: p.value, label: p.word, testid: `period-${p.value}` }))} />
      {period !== "all" ? (
        <div class="stepper">
          <button class="icon-button" aria-label="Earlier" disabled={!(first !== null && shown.start > first)} onClick={() => setBack(back + 1)} data-testid="stats-older">
            <Icon name="back" />
          </button>
          <span class="stepper-label" data-testid="stats-period">
            {periodLabel(period, now, back)}
          </span>
          <button class="icon-button" aria-label="Later" disabled={back === 0} onClick={() => setBack(back - 1)} data-testid="stats-newer">
            <Icon name="back" class="flip" />
          </button>
        </div>
      ) : null}
      {failure ? <p class="state failed" data-testid="error">{failure}</p> : null}
      {!summary ? (failure ? null : <p class="empty">Reading your payments</p>) : summary.events === 0 && points.every((p) => totalOf(p) === 0) ? (
        <p class="empty" data-testid="stats-none">{period === "all" ? "Nothing yet" : `Nothing this ${PERIODS.find((p) => p.value === period)!.word.toLowerCase()}`}</p>
      ) : (
        <div class="stats-body">
          <Overview s={summary} />
          <div class="stats-cols">
            <div class="stats-col">
              <BalanceGroup points={points} advanced={advanced} />
              <Protected samples={samples} shown={shown} now={now} period={period} />
              <Flows s={summary} />
            </div>
            <div class="stats-col">
              <Costing s={summary} />
              <Spending s={summary} advanced={advanced} />
              <Timing s={summary} advanced={advanced} />
            </div>
          </div>
        </div>
      )}
    </main>
  );
}

/** What the fees came to, first: the number that says whether it is cheap. */
function Overview(props: { s: Summary }) {
  const sent = Object.values(props.s.sent).reduce((n, t) => n + t!.amount, 0);
  const part = share(props.s.fees.total, sent);
  return (
    <div class="overview">
      <span class="overline">Fees paid</span>
      <div class="figures heading">
        <span class="figure-number" data-testid="stats-fees">
          {props.s.fees.total === 0 ? "None" : msatExact(props.s.fees.total).replace(/ sat$/, "")}
        </span>
        {props.s.fees.total === 0 ? null : <span class="figure-unit"> sat</span>}
        {part ? <span class="quiet-part" data-testid="stats-fees-share"> · {part} of what you sent</span> : null}
      </div>
    </div>
  );
}

/** The balance over time: a line and the area under it, no more than the numbers say. */
export function Chart(props: { points: BalancePoint[] }) {
  const W = 320;
  const H = 120;
  const values = props.points.map(totalOf);
  const paths = chartPaths(values, W, H);
  const said = props.points.length ? `Balance from ${msat(values[0]!)} to ${msat(values[values.length - 1]!)}` : "No balance";
  return (
    <svg class="chart" viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-label={said} data-testid="stats-chart">
      {paths ? (
        <>
          <path d={paths.area} class="chart-area" />
          <path d={paths.line} class="chart-line" vector-effect="non-scaling-stroke" />
        </>
      ) : null}
    </svg>
  );
}

function BalanceGroup(props: { points: BalancePoint[]; advanced: boolean }) {
  const c = change(props.points);
  if (!c) return null;
  const last = props.points[props.points.length - 1]!;
  const totals = props.points.map(totalOf);
  return (
    <Group title="Balance">
      <Chart points={props.points} />
      <Line label="At the start" value={msatExact(c.start)} testid="stats-start" />
      <Line label="At the end" value={msatExact(c.end)} testid="stats-end" />
      <Line label="Change" value={c.by === 0 ? "None" : `${c.up ? "+" : "−"}${msatExact(c.by)}`} quiet={share(c.by, c.start) ?? undefined} testid="stats-change" />
      <More label="Where it was">
        <Line label="In Licash" value={msatExact(last.licash_msat)} />
        {last.bitcoin_msat > 0 ? <Line label="Onchain" value={msatExact(last.bitcoin_msat)} /> : null}
        {last.hubs.map((h) => (
          <Line key={h.hub} label={<Host url={h.hub} />} value={msatExact(h.amount_msat)} />
        ))}
        <Line label="Most" value={msatExact(Math.max(...totals))} />
        <Line label="Least" value={msatExact(Math.min(...totals))} />
        {props.advanced ? <Line label="Read at" value={`${digits(props.points.length)} moments`} /> : null}
      </More>
    </Group>
  );
}


/** How much of what was held was protected on average, from what the wallet wrote down as its balance changed. */
function Protected(props: { samples: BalanceSample[] | null | "unread"; shown: ReturnType<typeof spanOf>; now: number; period: Period }) {
  const { samples } = props;
  const word = PERIODS.find((p) => p.value === props.period)!.word.toLowerCase();
  let body;
  if (samples === "unread") body = <p class="say">Not available right now.</p>;
  else if (!samples || !samples.length) body = <p class="say">Written down from the day this version first ran: nothing yet.</p>;
  else {
    const a = averaged(samples, props.shown, props.now);
    if (!a) body = <p class="say">Nothing was written down {props.period === "all" ? "yet" : `in this ${word}`}.</p>;
    else {
      const pct = Math.floor((a.recorded * 100) / a.spanSecs);
      body = (
        <>
          <Line label="Protected, on average" value={msatExact(a.protected)} quiet={ppmShare(a.ppm) ?? undefined} testid="stats-protected" />
          <Line label="Not protected, on average" value={msatExact(a.unprotected)} quiet={ppmShare(1_000_000 - a.ppm) ?? undefined} testid="stats-unprotected" />
          {a.recorded < a.spanSecs ? <Line label="Written down for" value={pct === 0 ? "under 1% of it" : `${pct}% of it`} testid="stats-recorded" /> : null}
          {a.since > props.shown.start ? <Line label="Since" value={new Date(a.since * 1000).toLocaleString("en-US", { dateStyle: "medium", timeStyle: "short" })} testid="stats-since" /> : null}
        </>
      );
    }
  }
  return <Group title="Protected">{body}</Group>;
}

/** What came and what went, how many and how much, by way. */
function Flows(props: { s: Summary }) {
  const { s } = props;
  const all = (m: Partial<Record<Way, Tally>>): Tally => Object.values(m).reduce<Tally>((a, t) => ({ count: a.count + t!.count, amount: a.amount + t!.amount }), { count: 0, amount: 0 });
  const rows = (m: Partial<Record<Way, Tally>>, tag: string) =>
    WAYS.filter((w) => m[w]).map((w) => <Line key={w} label={SAID[w]} value={tallied(m[w]!)} testid={`stats-${tag} ${w}`} />);
  return (
    <>
      {Object.keys(s.received).length ? (
        <Group title="Received">
          {rows(s.received, "received")}
          {Object.keys(s.received).length > 1 ? <Line label="All" value={tallied(all(s.received))} /> : null}
        </Group>
      ) : null}
      {Object.keys(s.sent).length || s.failed > 0 ? (
        <Group title="Sent">
          {rows(s.sent, "sent")}
          {Object.keys(s.sent).length > 1 ? <Line label="All" value={tallied(all(s.sent))} /> : null}
          {s.failed > 0 ? <Line label="Couldn't pay" value={digits(s.failed)} testid="stats-failed" /> : null}
        </Group>
      ) : null}
    </>
  );
}

/** Each way of paying, the cheapest first: what it usually cost and how long it usually took. */
function Costing(props: { s: Summary }) {
  const { s } = props;
  const ranked = WAYS.filter((w) => s.sending[w]).sort((a, b) => (s.sending[a]!.usualPpm ?? Infinity) - (s.sending[b]!.usualPpm ?? Infinity));
  const others: [string, Costs][] = [];
  if (s.moving) others.push(["From onchain to notes", s.moving]);
  if (s.swapping) others.push(["Between your hubs", s.swapping]);
  if (s.protecting) others.push(["Contracts", s.protecting]);
  if (!ranked.length && !others.length) return null;
  const worst = Math.max(0, ...ranked.map((w) => s.sending[w]!.usualPpm ?? 0));
  return (
    <Group title="What it costs">
      {ranked.map((w, i) => (
        <CostRow key={w} title={SAID[w]} c={s.sending[w]!} cheapest={i === 0 && ranked.length > 1} bar={barOf(s.sending[w]!.usualPpm, worst)} testid={`cost ${w}`} />
      ))}
      {others.map(([title, c]) => (
        <CostRow key={title} title={title} c={c} cheapest={false} bar={null} testid={`cost ${title}`} />
      ))}
    </Group>
  );
}

function CostRow(props: { title: string; c: Costs; cheapest: boolean; bar: number | null; testid: string }) {
  const [open, setOpen] = useState(false);
  const { c } = props;
  const sub = `${props.cheapest ? "Cheapest · " : ""}${digits(c.count)} paid${c.usualSecs !== null ? ` · usually ${took(c.usualSecs)}` : ""}`;
  return (
    <div class="cost-row">
      <Entry title={props.title} sub={sub} value={cost(c.usualFee, c.usualPpm)} onClick={() => setOpen(true)} testid={props.testid} />
      {props.bar !== null ? <div class="cost-bar" style={{ width: `${Math.round(props.bar * 100)}%` }} /> : null}
      {open ? (
        <Sheet title={props.title} close={() => setOpen(false)}>
          <Line label="Paid" value={digits(c.count)} />
          <Line label="Usual fee" value={cost(c.usualFee, c.usualPpm)} testid="usual-fee" />
          <Line label="Average fee" value={cost(c.meanFee, c.meanPpm)} testid="mean-fee" />
          {c.usualSecs !== null ? <Line label="Usual time" value={took(c.usualSecs)} /> : null}
          {c.meanSecs !== null ? <Line label="Average time" value={took(c.meanSecs)} /> : null}
        </Sheet>
      ) : null}
    </div>
  );
}

/** What was paid, for what, and to whom. */
function Spending(props: { s: Summary; advanced: boolean }) {
  const { s } = props;
  const f = s.fees;
  if (f.total === 0) return null;
  const upkeep: [string, Costs | null][] = [["Optimizing", s.optimizing], ["Renewing", s.renewing], ["Exact notes", s.normalizing]];
  return (
    <Group title="Fees by purpose">
      {WAYS.filter((w) => f.sending[w]).map((w) => (
        <Line key={w} label={`Sending ${lower(SAID[w])}`} value={msatExact(f.sending[w]!)} quiet={share(f.sending[w]!, s.sent[w]?.amount ?? 0) ?? undefined} />
      ))}
      {f.moving > 0 ? <Line label="Moving" value={msatExact(f.moving)} quiet={share(f.moving, s.moved.amount) ?? undefined} /> : null}
      {f.upkeep > 0 ? <Line label="Keeping notes in shape" value={msatExact(f.upkeep)} quiet={share(f.upkeep, s.reshaped.amount) ?? undefined} /> : null}
      {f.protection > 0 ? <Line label="Contracts" value={msatExact(f.protection)} quiet={share(f.protection, s.covered.amount) ?? undefined} /> : null}
      <More label="Who was paid">
        <Line label="Hubs" value={msatExact(f.hub)} testid="paid-hubs" />
        {f.provider > 0 ? <Line label="Swap providers" value={msatExact(f.provider)} /> : null}
        {f.network > 0 ? <Line label="Bitcoin's miners" value={msatExact(f.network)} /> : null}
        {f.unsplit > 0 ? <Line label="Not itemized" value={msatExact(f.unsplit)} /> : null}
      </More>
      {props.advanced && upkeep.some(([, c]) => c) ? (
        <More label="Note upkeep">
          {upkeep.map(([title, c]) => (c ? <Line key={title} label={title} value={`${digits(c.count)} · usually ${msatExact(c.usualFee)}`} quiet={ppmShare(c.usualPpm) ?? undefined} /> : null))}
        </More>
      ) : null}
    </Group>
  );
}

/** How long things usually took. */
function Timing(props: { s: Summary; advanced: boolean }) {
  const { s } = props;
  const rows: [string, number][] = [];
  for (const w of WAYS) if (s.sending[w]?.usualSecs != null) rows.push([`Sending ${lower(SAID[w])}`, s.sending[w]!.usualSecs!]);
  if (s.swapping?.usualSecs != null) rows.push(["Moving between hubs", s.swapping.usualSecs]);
  if (s.optimizing?.usualSecs != null) rows.push(["Optimizing notes", s.optimizing.usualSecs]);
  if (props.advanced && s.renewing?.usualSecs != null) rows.push(["Renewing notes", s.renewing.usualSecs]);
  if (s.unlinking) rows.push(["Until notes are unlinked", s.unlinking.usual]);
  if (!rows.length) return null;
  return (
    <Group title="How long it takes">
      {rows.map(([title, secs]) => (
        <Line key={title} label={title} value={took(secs)} testid={`took ${title}`} />
      ))}
      <More label="About these times">
        <p class="say">The middle of them, from the start of each to its end. A payment that is not done yet, or failed, is not timed.</p>
        {s.unlinking ? (
          <>
            <Line label="Notes unlinked" value={digits(s.unlinking.count)} />
            <Line label="Average wait" value={took(s.unlinking.mean)} />
          </>
        ) : null}
      </More>
    </Group>
  );
}
