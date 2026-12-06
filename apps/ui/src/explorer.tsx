// A link to a block explorer's page (Android's "View onchain"). A browser
// opens it in a tab; the desktop shell takes the new-window request of
// `target=_blank` and opens an `https:` address in the system browser
// (apps/desktop/app/src/main.rs `on_new_window`), as Android does.

import { useState } from "preact/hooks";
import { Icon } from "./icons";
import { Button, Field, Group } from "./parts";
import { explorerChoice, explorerProblem, pageStore, writeExplorerChoice } from "./prefs";

export function ExplorerLink(props: { label: string; url: string; testid?: string }) {
  return (
    <a class="entry" href={props.url} target="_blank" rel="noopener noreferrer" data-testid={props.testid}>
      <span class="entry-text">
        <span class="entry-title">{props.label}</span>
      </span>
      <Icon name="chevron" size={20} class="chevron" />
    </a>
  );
}

/** Settings, Advanced: the block explorer payments link to (Settings.kt, "Block explorer"): default, an address, or none. */
export function ExplorerChoice() {
  const [typed, setTyped] = useState(() => explorerChoice(pageStore()));
  const [saved, setSaved] = useState(false);
  const problem = explorerProblem(typed);
  return (
    <Group title="Block explorer">
      <div class="stack">
        <div class="recovery-row">
          <Field label="Block explorer" hint="default, an address, or empty for none">
            <input
              value={typed}
              onInput={(e) => {
                setTyped(e.currentTarget.value);
                setSaved(false);
              }}
              autoComplete="off"
              spellcheck={false}
              data-testid="explorer-choice"
            />
          </Field>
          <Button
            label={saved ? "Saved" : "Save"}
            kind="quiet"
            disabled={problem !== null || saved}
            onClick={() => {
              writeExplorerChoice(pageStore(), typed);
              setSaved(true);
            }}
            testid="explorer-save"
          />
        </div>
        {problem ? <p class="hint error" data-testid="explorer-problem">{problem}</p> : null}
      </div>
    </Group>
  );
}
