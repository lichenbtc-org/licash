// The wallet's view, the same in the desktop app and the web page: the
// first run's pages until a wallet is open, then Home and what it opens.

import { createContext } from "preact";
import { useContext, useEffect, useState } from "preact/hooks";
import type { Core } from "./core";
import { Home } from "./home";
import { Receive } from "./receive";
import { Send } from "./send";
import { Settings } from "./settings";
import { Setup, StoredWallet, setupPage } from "./setup";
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

/**
 * What `method` answers, asked again whenever the wallet may have changed
 * (the state's revision) or `again` does: null until answered.
 */
export function useAnswer<T>(method: string, args?: Record<string, unknown>, again: unknown = null): T | null {
  const core = useCore();
  const state = useHostState();
  const [answer, setAnswer] = useState<T | null>(null);
  const revision = state?.revision ?? -1;
  const key = JSON.stringify(args ?? {});
  useEffect(() => {
    if (!state?.open) return;
    let current = true;
    core.call<T>(method, args).then(
      (answered) => current && setAnswer(answered),
      () => {},
    );
    return () => {
      current = false;
    };
  }, [core, method, key, revision, state?.open, again]);
  return answer;
}

export type Screen = "home" | "receive" | "send" | "settings";

export function App(props: { core: Core }) {
  return (
    <CoreContext.Provider value={props.core}>
      <Screens />
    </CoreContext.Provider>
  );
}

function Screens() {
  const state = useHostState();
  // A first run ends on the page adding a hub, not at once on Home.
  const [settingUp, setSettingUp] = useState(false);
  if (!state) return <main class="loading">Opening…</main>;
  const page = setupPage(state);
  if (page === "unlock" || page === "partial") {
    return <StoredWallet key={page} state={state} page={page} />;
  }
  if (page === "welcome" || settingUp) {
    return <Setup state={state} onStarted={() => setSettingUp(true)} onDone={() => setSettingUp(false)} />;
  }
  return <OpenScreens state={state} />;
}

function OpenScreens({ state }: { state: HostState }) {
  const [screen, setScreen] = useState<Screen>("home");
  const home = () => setScreen("home");
  switch (screen) {
    case "receive":
      return <Receive back={home} />;
    case "send":
      return <Send back={home} />;
    case "settings":
      return <Settings back={home} state={state} />;
    default:
      return <Home state={state} go={setScreen} />;
  }
}
