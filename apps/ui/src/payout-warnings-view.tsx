// Mounted while a wallet is open: tells, once each, of a payout nearing the
// block it must be claimed by (payout-warnings.ts), out of sight as the other
// notices are. The details of the payouts under way are asked as the wallet
// changes, only while there are any.

import { useEffect, useRef } from "preact/hooks";
import { useAnswer, useCore, useHostState } from "./app";
import { keyOf } from "./everyday";
import { notifyDeadline } from "./notify";
import { pageStore, readWarned, writeWarned } from "./prefs";
import { nearing, stillWarned, underWay, warningText } from "./payout-warnings";
import type { Activity, Details } from "./types";

/** The most payouts whose details are asked: the newest. */
const MOST = 8;

export function PayoutWarnings() {
  const core = useCore();
  const state = useHostState();
  const history = useAnswer<Activity[]>("history");
  const warned = useRef<Set<string> | null>(null);
  const under = history ? underWay(history).slice(0, MOST) : [];
  const key = under.map(keyOf).join(",");
  const revision = state?.revision ?? -1;
  const height = state?.scan?.height ?? 0;

  useEffect(() => {
    if (!history || !core.caps.details) return;
    warned.current ??= readWarned(pageStore());
    // Those no longer under way are forgotten, so a payout of the same kind later is warned of.
    const kept = stillWarned(warned.current, history);
    if (kept.size !== warned.current.size) {
      warned.current = kept;
      writeWarned(pageStore(), kept);
    }
    if (!under.length) return;
    let current = true;
    void Promise.all(under.map((a) => core.call<Details>("details", { kind: a.kind, id: a.id }).then((d) => [keyOf(a), d] as const, () => null))).then((found) => {
      if (!current) return;
      const details = new Map(found.filter((f): f is readonly [string, Details] => f !== null));
      const told = warned.current!;
      const fresh = [...nearing(history, details, height)].filter(([k]) => !told.has(k));
      if (!fresh.length) return;
      // Kept before it is said, so a launch cut short does not say it again.
      for (const [k] of fresh) told.add(k);
      writeWarned(pageStore(), told);
      for (const [, by] of fresh) void notifyDeadline(warningText(by, core.caps.watchesClosed));
    });
    return () => {
      current = false;
    };
  }, [core, history, key, revision, height]);
  return null;
}
