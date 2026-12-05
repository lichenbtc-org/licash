// A link to a block explorer's page (Android's "View onchain"). A browser
// opens it in a tab; the desktop shell opens no address outside the app
// (apps/desktop/app/src/main.rs `is_app_origin`, and no opener plugin), so
// there it opens a sheet with the link to copy.

import { useState } from "preact/hooks";
import { useCore } from "./app";
import { Icon } from "./icons";
import { Copy, Entry, Say, Sheet } from "./parts";

export function ExplorerLink(props: { label: string; url: string; testid?: string }) {
  const core = useCore();
  const [showing, setShowing] = useState(false);
  if (core.kind === "web") {
    return (
      <a class="entry" href={props.url} target="_blank" rel="noopener noreferrer" data-testid={props.testid}>
        <span class="entry-text">
          <span class="entry-title">{props.label}</span>
        </span>
        <Icon name="chevron" size={20} class="chevron" />
      </a>
    );
  }
  return (
    <>
      <Entry title={props.label} onClick={() => setShowing(true)} testid={props.testid} />
      {showing ? (
        <Sheet title={props.label} close={() => setShowing(false)}>
          <Say text="Open this link in your browser." />
          <Copy text={props.url} testid="explorer-url" full />
        </Sheet>
      ) : null}
    </>
  );
}
