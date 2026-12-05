// What the wallet is connected to, after Android's Connections (Sync.kt): a
// dot beside the wordmark, green when all is well, and a sheet saying each
// link's state: Bitcoin (the chain source and how far it caught up), the
// hubs, Tor when on, and what went wrong last.

import { useState } from "preact/hooks";
import { useAnswer } from "./app";
import { digits, host } from "./format";
import { Problem, Sheet } from "./parts";
import type { HostState, Hub } from "./types";

type Reach = "up" | "going" | "down";
interface Link {
  name: string;
  detail: string;
  reach: Reach;
}

/** The links of `state`, each as well as the state says it. */
export function linksOf(state: HostState, hubs: number | null): Link[] {
  const links: Link[] = [];
  const scan = state.scan;
  const behind = scan !== null && scan.height > 0 && scan.next < scan.height;
  links.push({
    name: "Bitcoin",
    detail: behind ? `Catching up: block ${digits(scan!.next)} of ${digits(scan!.height)}` : state.chain ? `Up to date, ${host(state.chain)}` : "Up to date",
    reach: behind ? "going" : "up",
  });
  links.push({ name: "Hubs", detail: hubs === null ? "Reading" : hubs === 0 ? "None added" : hubs === 1 ? "1 hub" : `${hubs} hubs`, reach: state.problem ? "down" : "up" });
  if (state.tor) links.push({ name: "Tor", detail: "On: hubs and Bitcoin are reached through it", reach: "up" });
  return links;
}

export function Connections(props: { state: HostState; well: boolean }) {
  const [open, setOpen] = useState(false);
  const hubs = useAnswer<Hub[]>("hubs");
  const links = linksOf(props.state, hubs ? hubs.length : null);
  const worst: Reach = props.well ? (links.some((l) => l.reach === "going") ? "going" : "up") : "down";
  const said = worst === "up" ? "up to date" : worst === "going" ? "connecting" : "a problem";
  return (
    <>
      <button class="dot-button" aria-label={`Connections: ${said}`} onClick={() => setOpen(true)} data-testid="connections">
        <span class={worst === "up" ? "dot" : worst === "going" ? "dot going" : "dot bad"} role="img" aria-label={worst === "down" ? "Not connected" : "Connected"} />
      </button>
      {open ? (
        <Sheet title="Connections" close={() => setOpen(false)}>
          {links.map((l) => (
            <div class="link-row" key={l.name} data-testid={`link-${l.name.toLowerCase()}`}>
              <span class={l.reach === "up" ? "dot" : l.reach === "going" ? "dot going" : "dot bad"} aria-hidden="true" />
              <span class="entry-text">
                <span class="entry-title">{l.name}</span>
                <span class="entry-sub wrap">{l.detail}</span>
              </span>
            </div>
          ))}
          {props.state.problem ? <Problem title="Couldn't catch up" failure={props.state.problem} /> : null}
        </Sheet>
      ) : null}
    </>
  );
}
