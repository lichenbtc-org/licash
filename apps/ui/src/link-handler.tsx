// Settings: make this wallet the one payment links open in (payment-link.ts),
// an explicit action and never on its own.
//   - The web page asks the browser, which asks the person.
//   - The desktop app asks the system (Linux's MIME handlers, Windows' registry)
//     where an installer did not already; macOS has only the installed app's,
//     so nothing is offered there.

import { useEffect, useState } from "preact/hooks";
import { useCore } from "./app";
import { Entry, Group } from "./parts";
import { canRegister, linksAsked, registerHandlers, writeLinksAsked } from "./payment-link";
import { pageStore } from "./prefs";

interface Tauri {
  core: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> };
}

type Registered = "registered" | "not" | "installer";

const SAYS = "Bitcoin, Lightning and Licash links open this wallet";

export function LinkHandler() {
  const core = useCore();
  return core.kind === "web" ? <BrowserLinks /> : <SystemLinks />;
}

function BrowserLinks() {
  const [asked, setAsked] = useState(() => linksAsked(pageStore()));
  if (!canRegister()) return null;
  return (
    <Group>
      <Entry
        title="Open payment links here"
        sub={asked ? "Asked: the browser lets you choose" : SAYS}
        icon="link"
        onClick={() => {
          if (registerHandlers(navigator, location.href).length) {
            writeLinksAsked(pageStore());
            setAsked(true);
          }
        }}
        testid="register-links"
      />
    </Group>
  );
}

function SystemLinks() {
  const app = (globalThis as { __TAURI__?: Tauri }).__TAURI__;
  const [state, setState] = useState<Registered | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => {
    void app?.core.invoke("links_state").then((s) => setState(s as Registered), () => setState(null));
  }, [app]);
  if (!app || state === null || state === "installer") return null;
  return (
    <Group>
      <Entry
        title="Open payment links here"
        sub={failed ?? (state === "registered" ? "This computer opens them with Licash" : SAYS)}
        icon="link"
        onClick={async () => {
          try {
            await app.core.invoke("register_links");
            setFailed(null);
            setState((await app.core.invoke("links_state")) as Registered);
          } catch (e) {
            setFailed(`Could not register: ${typeof e === "string" ? e : "the system refused"}`);
          }
        }}
        testid="register-links"
      />
    </Group>
  );
}
