// What the wallet is connected to, after Android's Connections (Sync.kt): a
// dot beside the wordmark, green when all is well, amber while connecting or
// when one of several hubs does not answer, red when what matters is not
// reached; and a sheet saying each connection's state and how long it took to
// answer, with a retry on those that can be asked again and a refresh that
// makes a round now. A connection not answering is said here, never as a
// "Couldn't catch up" problem.

import { Icon } from "./icons";
import { useState } from "preact/hooks";
import { useCore } from "./app";
import { healthOf, said, type Health } from "./health";
import { Button, Problem, Sheet } from "./parts";
import type { Connection, HostState } from "./types";

const DOT: Record<Health, string> = { ok: "dot", trying: "dot going", partial: "dot partial", down: "dot bad" };
const ROW: Record<Connection["state"], string> = { ok: "dot", trying: "dot going", down: "dot bad" };

/** Whether `connection` can be asked again from its row. */
const askable = (c: Connection) => c.kind === "hub" || c.kind === "relays";

export function Connections(props: { state: HostState }) {
  const core = useCore();
  const [open, setOpen] = useState(false);
  const { connections, checking } = props.state;
  const health = healthOf(connections);
  // The round asked for runs on its own: said while it does.
  const refresh = async () => {
    await core.call("refresh").catch(() => {});
  };
  return (
    <>
      <button class="dot-button" aria-label={`Connections: ${said(health)}`} onClick={() => setOpen(true)} data-testid="connections">
        <span class={DOT[health]} role="img" aria-label={health === "down" ? "Not connected" : health === "ok" ? "Connected" : "Connecting"} data-testid="connections-dot" data-health={health} />
      </button>
      {open ? (
        <Sheet title="Connections" close={() => setOpen(false)}>
          {connections.length ? (
            connections.map((c) => (
              <div class="link-row" key={`${c.kind}-${c.url ?? c.name}`} data-testid={`link-${c.kind}`}>
                <span class={ROW[c.state]} aria-hidden="true" />
                <span class="entry-text">
                  <span class="entry-title">{c.name}</span>
                  <span class="entry-sub wrap">{c.detail}</span>
                </span>
                {c.ms !== null ? <span class="link-ms">{c.ms} ms</span> : null}
                {askable(c) ? (
                  <button class="icon-button small" aria-label="Reconnect" disabled={checking} onClick={refresh} data-testid={`retry-${c.kind}`}>
                    {checking ? <span class="spinner" aria-hidden="true" /> : <Icon name="refresh" size={20} />}
                  </button>
                ) : null}
              </div>
            ))
          ) : (
            <p class="quiet">Nothing to connect to yet. Add a hub to start.</p>
          )}
          {props.state.problem ? <Problem title="Couldn't catch up" failure={props.state.problem} /> : null}
          <div class="link-refresh">
            <Button label={checking ? "Checking…" : "Refresh"} kind="text" disabled={checking} onClick={refresh} testid="refresh" />
          </div>
        </Sheet>
      ) : null}
    </>
  );
}
