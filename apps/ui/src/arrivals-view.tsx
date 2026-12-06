// Watches the history for money in and for what finished (settled.ts), the
// vaults for what they came to, and tells it: a banner over the screen (money
// in not on Receive, which says it in place by `ArrivedLine`), a buzz where
// the device has one (feel.ts), and a system notification while the window is
// out of sight. Mount `<Arrivals />` once in the open wallet, inside the router.

import { useEffect, useRef, useState } from "preact/hooks";
import { useAnswer, useHostState } from "./app";
import { arrivalsSince, arrivedText, comingText } from "./arrivals";
import { feelConfirm, feelReject } from "./feel";
import { Icon } from "./icons";
import { pageStore, readTold, writeTold } from "./prefs";
import { finishedSince, news, settled, stateOf, under, vaultNotices, type Told } from "./settled";
import { onTold } from "./toast";
import { Cheer, announce } from "./cheer";
import { keyOf } from "./everyday";
import { notifyPayment } from "./notify";
import { useRouter } from "./router";
import type { Activity, Contract } from "./types";

/** How long the banner stays over the screen, in ms. */
const BANNER_MS = 4000;

/** What the banner says: money in is a cheer, a line finished too; one that failed, or a vault not opened, is a warning. */
interface Shown {
  text: string;
  line: Activity | null;
  cheer: boolean;
  failed: boolean;
  /** Money in: on Receive it is said in place, not here. */
  money: boolean;
}

/**
 * Watches the history for money in and for what finished, and the vaults
 * for what they came to, and tells it. Mount once inside the router, while
 * a wallet is open: `<Arrivals />`. Renders the banner.
 */
export function Arrivals() {
  const router = useRouter();
  const state = useHostState();
  const history = useAnswer<Activity[]>("history");
  const contracts = useAnswer<Contract[]>("contracts");
  const seen = useRef<Set<string> | null>(null);
  // What was under way at the last look (none before the first: all of it is old), and the vaults' states.
  const before = useRef<Set<string> | null>(null);
  const states = useRef<Map<string, string> | null>(null);
  const told = useRef<Set<string>>(readTold(pageStore()));
  const [banner, setBanner] = useState<Shown | null>(null);
  const incoming = state?.incoming;
  const onReceive = router.route.page === "receive";

  /** Keep what was told, so a reload does not tell it again. */
  const remember = (keys: string[]) => {
    for (const key of keys) told.current.add(key);
    writeTold(pageStore(), told.current);
  };

  useEffect(() => {
    if (!history) return;
    const found = arrivalsSince(seen.current, history, incoming ?? []);
    // What finished is not money in said already: a Lightning invoice paid is `Received…` there.
    const finished = finishedSince(history, before.current, seen.current, told.current).filter((a) => !(a.kind === "invoice" && a.state === "done"));
    seen.current = found.seen;
    before.current = under(history);
    const lines = finished.map((a) => ({ a, said: settled(a) })).filter((x): x is { a: Activity; said: Told } => x.said !== null);
    remember(lines.map((x) => keyOf(x.a)));
    const failure = lines.find((x) => x.said.failed);
    if (failure) {
      setBanner({ text: failure.said.text, line: failure.a, cheer: false, failed: true, money: false });
      feelReject();
    } else if (found.arrived.length || lines.length) {
      const last = lines[lines.length - 1];
      if (found.arrived.length) {
        const text = arrivedText(found.arrived);
        const line = found.arrived[found.arrived.length - 1]!;
        announce(text, line);
        setBanner({ text, line: found.arrived.length === 1 ? line : null, cheer: true, failed: false, money: true });
      } else if (last) {
        setBanner({ text: last.said.text, line: last.a, cheer: true, failed: false, money: false });
      }
      feelConfirm();
    } else if (found.coming.length) {
      setBanner({ text: comingText(found.coming), line: found.coming.length === 1 ? found.coming[0]! : null, cheer: false, failed: false, money: true });
    }
    // Out of sight: a notification of each, amounts only.
    for (const a of found.arrived) void notifyPayment(arrivedText([a]));
    for (const { a } of lines) {
      const words = news(a);
      if (words) void notifyPayment(words);
    }
  }, [history, incoming]);

  useEffect(() => {
    if (!contracts) return;
    const noticed = vaultNotices(states.current, contracts).filter((n) => !told.current.has(`vault:${n.text}`));
    states.current = stateOf(contracts);
    const last = noticed[noticed.length - 1];
    if (!last) return;
    remember(noticed.map((n) => `vault:${n.text}`));
    setBanner({ text: last.text, line: null, cheer: !last.failed, failed: last.failed, money: false });
    if (last.failed) feelReject();
    else feelConfirm();
  }, [contracts]);

  // What the person just did, said as Android's notices are: a vault closed, a forced close signed.
  useEffect(
    () =>
      onTold((said) => {
        setBanner({ text: said.text, line: null, cheer: !said.failed, failed: said.failed, money: false });
        if (said.failed) feelReject();
        else feelConfirm();
      }),
    [],
  );

  useEffect(() => {
    if (!banner) return;
    const timer = setTimeout(() => setBanner(null), BANNER_MS);
    return () => clearTimeout(timer);
  }, [banner]);

  if (!banner || (onReceive && banner.money)) return null;
  const line = banner.line;
  const body = (
    <>
      {banner.cheer ? <Cheer size={28} sparks={false} /> : null}
      {banner.failed ? <Icon name="warning" size={24} /> : null}
      <span class="banner-text">{banner.text}</span>
    </>
  );
  return (
    <div class={banner.failed ? "banner failed" : "banner"} role="status" data-testid="banner">
      {line ? (
        <button
          class="banner-body"
          onClick={() => {
            setBanner(null);
            router.push({ page: "details", sub: keyOf(line) });
          }}
        >
          {body}
        </button>
      ) : (
        <div class="banner-body">{body}</div>
      )}
    </div>
  );
}
