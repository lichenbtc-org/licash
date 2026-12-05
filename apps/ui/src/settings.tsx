// Settings: the hubs trusted, where Bitcoin is read from and whether
// through Tor, and the 24 words, behind a warning.

import { useState } from "preact/hooks";
import { useAnswer, useCore } from "./app";
import { failureOf } from "./core";
import { host } from "./format";
import { Button, Group, Line, Problem, TestOnly, TopBar } from "./parts";
import { AddHub } from "./setup";
import type { Failure, HostState, Hub } from "./types";

export function Settings(props: { back: () => void; state: HostState }) {
  const core = useCore();
  const [adding, setAdding] = useState(false);
  const [added, setAdded] = useState(0);
  const hubs = useAnswer<Hub[]>("hubs", undefined, added);
  const [chain, setChain] = useState(props.state.chain ?? "");
  const [words, setWords] = useState<string | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);

  if (adding) {
    const done = () => {
      setAdding(false);
      setAdded((n) => n + 1);
    };
    return <AddHub onDone={done} back={done} />;
  }

  const change = async (args: Record<string, unknown>) => {
    setFailure(null);
    try {
      await core.call("settings", args);
    } catch (e) {
      setFailure(failureOf(e));
    }
  };

  return (
    <main data-testid="settings">
      <TopBar title="Settings" back={props.back} />
      <TestOnly network={props.state.network} />
      <Group title="Hubs">
        {(hubs ?? []).map((h) => (
          <Line key={h.url} label={host(h.url)} value={h.mailbox ? "Mailbox" : ""} testid="hub" />
        ))}
        <Button label="Add a hub" kind="quiet" onClick={() => setAdding(true)} testid="to-add-hub" />
      </Group>
      {core.caps.onchain ? (
        <Group title="Bitcoin">
          <label class="field">
            Read from (Esplora or node URL)
            <input value={chain} onInput={(e) => setChain(e.currentTarget.value)} placeholder="the network's default" data-testid="chain" />
          </label>
          <Button label="Save" kind="quiet" onClick={() => change({ chain: chain.trim() })} testid="save-chain" />
        </Group>
      ) : null}
      {core.caps.tor ? (
        <Group title="Privacy">
          <label class="toggle">
            <input type="checkbox" checked={props.state.tor} onChange={(e) => change({ tor: e.currentTarget.checked })} data-testid="tor" />
            Through Tor
          </label>
        </Group>
      ) : null}
      {failure ? <Problem title="Couldn't change it" failure={failure} /> : null}
      <Group title="Backup">
        {words ? (
          <ol class="words" data-testid="words">
            {words.split(/\s+/).map((word, i) => (
              <li key={i}>{word}</li>
            ))}
          </ol>
        ) : (
          <>
            <p class="hint">Anyone who sees the 24 words takes the coins onchain. Balances at hubs are not in them.</p>
            <Button label="Show the 24 words" kind="danger" onClick={async () => setWords(await core.call<string>("words"))} testid="show-words" />
          </>
        )}
      </Group>
    </main>
  );
}
