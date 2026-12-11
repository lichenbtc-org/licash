// A wallet of a build before value notes does not open. Its owner may keep
// its coins on Bitcoin and give its notes up: what is kept and what is given
// up is said first, and what is worth something or under way asks twice.

import { useState } from "preact/hooks";
import { useAction } from "./action";
import { useCore } from "./app";
import { saveFile } from "./files";
import { msat, sat, shortHost } from "./format";
import { Actions, Button, Group, Line, Notice, Problem, Say, Toggle } from "./parts";
import type { Staged, UpgradeSummary } from "./types";

export const UPGRADE_TITLE = "This wallet is from before value notes";
export const UPGRADE_COPY = "A copy of the old wallet is kept beside it, for a build from before value notes to read.";
export const UPGRADE_COPY_WEB = "A copy of the old wallet is kept in this browser, and saved as a download, for a build from before value notes to read.";

const count = (n: number) => n.toLocaleString("en-US");

/** What stays of the wallet, as label and value rows. */
export function keptLines(s: UpgradeSummary): [string, string][] {
  const lines: [string, string][] = [[`Coins on Bitcoin (${count(s.coins.count)})`, sat(s.coins.total)]];
  if (s.cold) lines.push([`Cold storage coins (${count(s.cold.count)})`, sat(s.cold.total)]);
  if (s.unconfirmed_spends > 0) lines.push(["Transactions not yet confirmed, sent again", String(s.unconfirmed_spends)]);
  return lines;
}

/** What is given up, as label and value rows: none when nothing is worth anything or under way. */
export function givenUpLines(s: UpgradeSummary): [string, string][] {
  const lines: [string, string][] = s.notes.map((n) => [`Notes at ${shortHost(n.hub)} (${count(n.count)})`, msat(n.msat)]);
  if (s.contracts.count > 0) lines.push([`Contracts not ended (${count(s.contracts.count)})`, sat(s.contracts.total)]);
  if (s.payouts > 0) lines.push(["Payouts under way", String(s.payouts)]);
  if (s.deposits > 0) lines.push(["Deposits under way", String(s.deposits)]);
  if (s.owed_locks > 0) lines.push(["Payments owed", String(s.owed_locks)]);
  return lines;
}

export function UpgradeWallet(props: { summary: UpgradeSummary }) {
  const core = useCore();
  const { summary } = props;
  const [understood, setUnderstood] = useState(false);
  const { failure, run } = useAction();
  const given = givenUpLines(summary);
  return (
    <div class="stack upgrade" data-testid="upgrade-wallet">
      <Notice title={UPGRADE_TITLE} text="Its coins on Bitcoin can be kept. Its notes cannot be read by this build: they would have to be given up." strong />
      <Group title="Kept">
        {keptLines(summary).map(([label, value]) => (
          <Line label={label} value={value} />
        ))}
      </Group>
      <Group title="Given up">
        {given.length ? given.map(([label, value]) => <Line label={label} value={value} />) : <Say text="Nothing: it holds no notes, and nothing is under way." />}
      </Group>
      <Say text={core.kind === "web" ? UPGRADE_COPY_WEB : UPGRADE_COPY} />
      {summary.pending ? <Toggle title="I understand what is given up" on={understood} set={setUnderstood} testid="upgrade-understood" /> : null}
      {failure ? <Problem title="Couldn't keep the coins" failure={failure} /> : null}
      <Actions>
        <Button
          label="Keep the coins, give up the notes"
          disabled={summary.pending && !understood}
          onClick={async () => {
            const done = await run(() => core.call<{ copy?: Staged }>("give_up_notes", {}));
            if (done?.copy) saveFile(done.copy.name, done.copy.base64);
          }}
          testid="give-up-notes"
        />
      </Actions>
    </div>
  );
}
