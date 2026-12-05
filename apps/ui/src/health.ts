// How the connections add up to the dot beside the wordmark, after Android's
// (Sync.kt `Connections`: the worst of the links), except that of several
// hubs one not answering is only partial trouble: red once none answers.

import type { Connection } from "./types";

/** `ok` all well; `trying` still connecting; `partial` one of several hubs down; `down` what matters is not reached. */
export type Health = "ok" | "trying" | "partial" | "down";

export function healthOf(connections: Connection[]): Health {
  let worst: Health = "ok";
  const raise = (to: Health) => {
    const order: Health[] = ["ok", "trying", "partial", "down"];
    if (order.indexOf(to) > order.indexOf(worst)) worst = to;
  };
  const hubs = connections.filter((c) => c.kind === "hub");
  const hubsDown = hubs.filter((c) => c.state === "down").length;
  if (hubs.length && hubsDown === hubs.length) raise("down");
  else if (hubsDown) raise("partial");
  for (const c of connections) {
    if (c.kind === "hub") {
      if (c.state === "trying") raise("trying");
    } else if (c.state === "down") raise("down");
    else if (c.state === "trying") raise("trying");
  }
  return worst;
}

/** What the dot says, for a screen reader and the tooltip. */
export function said(health: Health): string {
  switch (health) {
    case "ok":
      return "up to date";
    case "trying":
      return "connecting";
    case "partial":
      return "partly connected";
    case "down":
      return "a problem";
  }
}
