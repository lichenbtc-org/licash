// The wallet's view, the same in the desktop app and the web page: the
// first run's pages until a wallet is open, then Home and what it opens.

import { createContext } from "preact";
import { useContext, useEffect, useMemo, useRef, useState } from "preact/hooks";
import { Activity } from "./activity";
import { ReceiptContext, useWalletReceipts } from "./receipt-lines";
import { Arrivals } from "./arrivals-view";
import { CloseGuard } from "./keep-open";
import { latestAnswer } from "./latest-answer";
import { LinkWatch } from "./link-watch";
import { NotifyAsk } from "./notify-ask";
import { PayoutWarnings } from "./payout-warnings-view";
import { OpeningWatch } from "./opening-watch";
import { installEnter } from "./enter";
import { MOVE_MS, stillWanted, wayOf } from "./motion";
import { withOutcomes } from "./outcomes";
import { Connections } from "./connections";
import { Contacts } from "./contacts";
import { DetailsPage } from "./details";
import { Money } from "./money";
import { Stats } from "./stats";
import { Vaults } from "./vaults";
import type { Core } from "./core";
import { Home } from "./home";
import { Icon, type IconName } from "./icons";
import { Router, RouterProvider, useRouter, type Page, type Route } from "./router";
import { Receive } from "./receive";
import { Send } from "./send";
import { Settings } from "./settings";
import { Setup, StoredWallet, setupPage } from "./setup";
import { NetworkChip, Wordmark } from "./parts";
import type { HostState } from "./types";

const CoreContext = createContext<Core | null>(null);

export function useCore(): Core {
  const core = useContext(CoreContext);
  if (!core) throw new Error("no core");
  return core;
}

/** The state the core tells, as it changes. */
export function useHostState(): HostState | null {
  const core = useCore();
  const [state, setState] = useState<HostState | null>(null);
  useEffect(() => core.watch(setState), [core]);
  return state;
}

/** Asks of every answer on the page again, as the wallet's state changing does: for what the host does without saying (a vault being opened). */
const pokes = new Set<() => void>();
export const pokeAnswers = (): void => pokes.forEach((poke) => poke());

/**
 * What `method` answers, asked again whenever the wallet may have changed
 * (the state's revision) or `again` does: null until answered. One request
 * at a time, and its answer is kept however slow: asked again meanwhile,
 * it is asked once more when it ends, not dropped (latest-answer.ts).
 */
export function useAnswer<T>(method: string, args?: Record<string, unknown>, again: unknown = null): T | null {
  const core = useCore();
  const state = useHostState();
  const [answer, setAnswer] = useState<T | null>(null);
  const revision = state?.revision ?? -1;
  const key = JSON.stringify(args ?? {});
  const [poked, setPoked] = useState(0);
  useEffect(() => {
    const poke = () => setPoked((n) => n + 1);
    pokes.add(poke);
    return () => void pokes.delete(poke);
  }, []);
  const answers = useRef<ReturnType<typeof latestAnswer<T>> | null>(null);
  answers.current ??= latestAnswer<T>(setAnswer);
  useEffect(() => () => answers.current?.stop(), []);
  useEffect(() => {
    if (!state?.open) return;
    answers.current?.ask([core, method, key], () => core.call<T>(method, args));
  }, [core, method, key, revision, state?.open, again, poked]);
  return answer;
}

/** Whether the window is wide enough for the desktop layout: a rail, the page beside it. */
export function useDesktop(): boolean {
  const query = "(min-width: 960px)";
  const [wide, setWide] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const media = matchMedia(query);
    const change = () => setWide(media.matches);
    media.addEventListener("change", change);
    change();
    return () => media.removeEventListener("change", change);
  }, []);
  return wide;
}

export function App(props: { core: Core }) {
  useEffect(installEnter, []);
  // The end of what the person does is felt and said, once, here: outcomes.ts.
  const core = useMemo(() => withOutcomes(props.core), [props.core]);
  return (
    <CoreContext.Provider value={core}>
      <Screens />
    </CoreContext.Provider>
  );
}

function Screens() {
  const state = useHostState();
  // A first run ends on the page adding a hub, not at once on Home.
  const [settingUp, setSettingUp] = useState(false);
  if (!state) return <main class="page loading">Opening…</main>;
  const page = setupPage(state);
  if (page === "unlock" || page === "partial") {
    return <StoredWallet key={page} state={state} page={page} />;
  }
  if (page === "welcome" || settingUp) {
    return <Setup state={state} onStarted={() => setSettingUp(true)} onDone={() => setSettingUp(false)} />;
  }
  return <OpenScreens state={state} />;
}

/** Home and what it opens, as the router says, with the desktop's rail beside them. */
function OpenScreens({ state }: { state: HostState }) {
  const receipts = useWalletReceipts();
  const router = useMemo(() => new Router(window), []);
  useEffect(() => () => router.dispose(), [router]);
  return (
    <RouterProvider router={router}>
      <ReceiptContext.Provider value={receipts}>
        <Shell state={state} />
      </ReceiptContext.Provider>
      <Arrivals />
      <CloseGuard />
      <PayoutWarnings />
      <OpeningWatch />
      <LinkWatch />
      <NotifyAsk />
    </RouterProvider>
  );
}

/** Which way the screen just changed, for `MOVE_MS` after it did (none where no motion is wanted, nor at the first): deeper or back. */
function useMoving(route: Route): "deeper" | "back" | null {
  const was = useRef(route);
  const [moving, setMoving] = useState<"deeper" | "back" | null>(null);
  useEffect(() => {
    const from = was.current;
    was.current = route;
    if (from === route || (from.page === route.page && from.sub === route.sub) || stillWanted()) return;
    setMoving(wayOf(from, route) === 1 ? "deeper" : "back");
    const timer = setTimeout(() => setMoving(null), MOVE_MS + 40);
    return () => clearTimeout(timer);
  }, [route]);
  return moving;
}

function Shell({ state }: { state: HostState }) {
  const router = useRouter();
  const moving = useMoving(router.route);
  const core = useCore();
  const desktop = useDesktop();
  const { page } = router.route;
  const screen = (() => {
    switch (page) {
      case "receive":
        return <Receive />;
      case "send":
        return <Send key={router.route.sub ?? ""} />;
      case "activity":
        return <Activity />;
      case "details":
        return core.caps.details ? <DetailsPage /> : <Activity />;
      case "stats":
        return core.caps.stats ? <Stats /> : <Activity />;
      case "money":
        return core.caps.holdings ? <Money /> : <Home state={state} />;
      case "vaults":
        return core.caps.vaults ? <Vaults /> : <Home state={state} />;
      case "contacts":
        return core.caps.contacts ? <Contacts /> : <Home state={state} />;
      case "settings":
        return <Settings state={state} />;
      default:
        return <Home state={state} />;
    }
  })();
  // One tree at every width, so a window dragged across the breakpoint keeps what was typed and the sheet that is open: below it the shell and stage are not boxes (style.css) and the rail is not there.
  return (
    <div class="shell">
      {desktop ? <Rail state={state} /> : null}
      <div class="stage" data-moving={moving ?? undefined}>
        {screen}
      </div>
    </div>
  );
}

/** The connection, in a dot: how the connections that matter stand (health.ts); a tap says each one's. */
export function ConnectionDot({ state }: { state: HostState }) {
  return <Connections state={state} />;
}

const RAIL: { page: Page; label: string; icon: IconName }[] = [
  { page: "home", label: "Home", icon: "home" },
  { page: "activity", label: "Activity", icon: "history" },
  { page: "send", label: "Send", icon: "up" },
  { page: "receive", label: "Receive", icon: "down" },
  { page: "settings", label: "Settings", icon: "settings" },
];

function Rail({ state }: { state: HostState }) {
  const router = useRouter();
  return (
    <nav class="rail" aria-label="Wallet">
      <div class="rail-head">
        <Wordmark />
        <NetworkChip network={state.network} />
        <ConnectionDot state={state} />
      </div>
      {RAIL.map((item) => (
        <button
          key={item.page}
          class={router.route.page === item.page ? "rail-item on" : "rail-item"}
          aria-current={router.route.page === item.page ? "page" : undefined}
          onClick={() => router.switchTo({ page: item.page })}
          data-testid={`rail-${item.page}`}
        >
          <Icon name={item.icon} size={22} />
          <span>{item.label}</span>
        </button>
      ))}
    </nav>
  );
}
