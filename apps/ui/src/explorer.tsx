// A link to a block explorer's page (Android's "View onchain"). A browser
// opens it in a tab; the desktop shell takes the new-window request of
// `target=_blank` and opens an `https:` address in the system browser
// (apps/desktop/app/src/main.rs `on_new_window`), as Android does.

import { Icon } from "./icons";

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
