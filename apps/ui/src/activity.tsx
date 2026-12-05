// What happened: the wallet's activity as rows, newest first, and the
// payments on their way. U3 grows this into the Android History screen
// (grouping, details, stats); the row is the part Home shares.

import { useAnswer, useHostState } from "./app";
import { ago, msat } from "./format";
import type { IconName } from "./icons";
import { Entry, Group, TopBar } from "./parts";
import { useRouter } from "./router";
import type { Activity as Item, Kind, Stage } from "./types";

const KIND_WORDS: Record<Kind, string> = {
  sent: "Sent",
  received: "Received",
  moved: "Moved to Licash",
  onchain: "Received onchain",
  lightning: "Paid over Lightning",
  invoice: "Received over Lightning",
  payout: "Sent onchain",
  contract: "Vault",
  swap: "Swapped",
  optimized: "Tidied up",
  funded: "Vault set up",
  closed: "Vault ended",
};

const KIND_ICONS: Record<Kind, IconName> = {
  sent: "up",
  received: "down",
  moved: "swap",
  onchain: "bitcoin",
  lightning: "bolt",
  invoice: "bolt",
  payout: "bitcoin",
  contract: "vault",
  swap: "swap",
  optimized: "swap",
  funded: "vault",
  closed: "vault",
};

const INCOMING: Kind[] = ["received", "onchain", "invoice"];
const OUTGOING: Kind[] = ["sent", "lightning", "payout"];
const STAGE_WORDS: Record<Stage, string> = { done: "", pending: "Pending", failed: "Failed" };

/** One thing that happened: what, when (and how it stands), the memo after, the amount at the end. */
export function ActivityRow(props: { activity: Item }) {
  const a = props.activity;
  const sign = INCOMING.includes(a.kind) ? "+" : OUTGOING.includes(a.kind) ? "−" : "";
  const sub = [STAGE_WORDS[a.state], a.at ? ago(a.at) : "", a.memo ?? ""].filter(Boolean).join(" · ");
  return (
    <Entry
      title={KIND_WORDS[a.kind]}
      sub={sub}
      icon={KIND_ICONS[a.kind]}
      tone={a.state === "failed" ? "error" : INCOMING.includes(a.kind) ? "primary" : "secondary"}
      value={`${sign}${msat(a.amount_msat)}`}
      testid="activity"
    />
  );
}

export function Activity() {
  const router = useRouter();
  const state = useHostState();
  const history = useAnswer<Item[]>("history");
  const incoming = state?.incoming ?? [];
  return (
    <main class="page" data-testid="activity-page">
      <TopBar title="Activity" back={() => router.pop()} />
      {incoming.length ? (
        <Group title="On their way">
          {incoming.map((a) => (
            <ActivityRow key={a.id} activity={a} />
          ))}
        </Group>
      ) : null}
      {history && history.length ? (
        <Group>
          {history.map((a) => (
            <ActivityRow key={`${a.kind}-${a.id}`} activity={a} />
          ))}
        </Group>
      ) : history && !incoming.length ? (
        <p class="empty">Nothing yet</p>
      ) : null}
    </main>
  );
}
