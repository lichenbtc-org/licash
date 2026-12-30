// What the desktop app keeps on the computer, after Android's Settings: how
// much (Storage), its log to read (Show the log) and save (Export logs),
// Tor started afresh (Reset Tor) and the wallet deleted (Delete wallet).
// The web page has none of these calls: its settings do not show them.

import { useEffect, useState } from "preact/hooks";
import { useAction } from "./action";
import { useAnswer, useCore } from "./app";
import { saveFile } from "./files";
import { DELETE_SAYS, deleteHolds } from "./home-logic";
import { Button, Entry, Group, Line, Problem, Say, Sheet, Toggle, typedWord, WordField } from "./parts";
import type { Balance, Contract, Staged, Storage } from "./types";

/** A size as Android's `formatShortFileSize` words it: "812 B", "1.2 MB", "34 MB". */
export function bytesWord(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  const units = ["kB", "MB", "GB", "TB"];
  let value = bytes / 1000;
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) (value /= 1000, unit++);
  return `${value < 10 ? value.toFixed(1) : Math.round(value)} ${units[unit]}`;
}

/** The word to type before the wallet is deleted. */
export const DELETE_WORD = "delete";

/** About's rows: what is kept (its sizes open in a sheet), and the logs to save. */
export function DeviceRows() {
  const core = useCore();
  const [kept, setKept] = useState<Storage | null>(null);
  const [sizes, setSizes] = useState(false);
  const { failure, run, clear } = useAction();
  useEffect(() => {
    // The desktop host sums its files; a browser says only what the page's origin uses (the web core keeps no sizes).
    if (core.kind === "web") {
      void navigator.storage?.estimate?.().then(
        (e) => setKept(e.usage === undefined ? null : { total: e.usage, wallet: e.usage, tor: 0, logs: 0 }),
        () => setKept(null),
      );
      return;
    }
    core.call<Storage>("storage").then(setKept, () => setKept(null));
  }, [core]);
  return (
    <>
      <Group>
        <Entry title="Storage" value={kept ? bytesWord(kept.total) : "…"} onClick={() => (clear(), setSizes(true))} testid="storage" />
        <Entry
          title="Export logs"
          onClick={async () => {
            const file = await run(() => core.call<Staged>("export_logs"));
            if (file) saveFile(file.name, file.base64, "text/plain");
          }}
          testid="export-logs"
        />
        {failure ? <Problem title="Could not export the logs" failure={failure} /> : null}
      </Group>
      {sizes && kept ? <StorageUsed kept={kept} close={() => setSizes(false)} /> : null}
    </>
  );
}

/** What is kept on the computer, by what keeps it; in a browser, the page's total. */
function StorageUsed(props: { kept: Storage; close: () => void }) {
  const { kept } = props;
  const core = useCore();
  return (
    <Sheet title="Storage" close={props.close}>
      <Line label="Total" value={bytesWord(kept.total)} testid="storage-total" />
      {core.kind === "web" ? (
        <Say text="What this page keeps in the browser: the wallet, its settings and its log." />
      ) : (
        <>
          <Line label="Wallet" value={bytesWord(kept.wallet)} />
          {kept.tor > 0 ? <Line label="Tor" value={bytesWord(kept.tor)} /> : null}
          <Line label="Logs" value={bytesWord(kept.logs)} />
        </>
      )}
    </Sheet>
  );
}

/** Advanced's first row: the newest lines of the log, asked again every two seconds while shown. */
export function ShowLog() {
  const core = useCore();
  const [shown, setShown] = useState(false);
  const [lines, setLines] = useState<string[]>([]);
  useEffect(() => {
    if (!shown) return;
    let live = true;
    const ask = () => core.call<string[]>("logs").then((l) => live && setLines(l), () => {});
    void ask();
    const timer = setInterval(ask, 2000);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [core, shown]);
  return (
    <Group>
      <Toggle title="Show the log" on={shown} set={setShown} testid="show-log" />
      {shown ? <pre class="log-lines" data-testid="log-lines">{lines.slice(-80).join("\n")}</pre> : null}
    </Group>
  );
}

/** Advanced's last row: delete the wallet, after the word typed. */
export function DeleteWallet() {
  const core = useCore();
  const [asking, setAsking] = useState(false);
  const [typed, setTyped] = useState("");
  const [deleting, setDeleting] = useState(false);
  const { failure, run, clear } = useAction();
  const holds = deleteHolds(useAnswer<Balance>("balance"), useAnswer<Contract[]>("contracts") ?? []);
  const close = () => (setAsking(false), setTyped(""), clear());
  return (
    <>
      <Group>
        <Entry title="Delete wallet" danger onClick={() => setAsking(true)} testid="delete-wallet" />
      </Group>
      {asking ? (
        <Sheet title="Delete this wallet?" close={close} busy={deleting}>
          {holds ? <Say text={holds} /> : null}
          <Say text={DELETE_SAYS} />
          <WordField word={DELETE_WORD} value={typed} set={setTyped} testid="delete-confirm" />
          {failure ? <Problem title="Couldn't delete the wallet" failure={failure} /> : null}
          <Button
            label={deleting ? "Deleting…" : "Delete"}
            kind="danger"
            disabled={!typedWord(typed, DELETE_WORD)}
            onClick={async () => {
              setDeleting(true);
              // Done, the first screen shows in its place.
              await run(() => core.call("delete_wallet", { confirm: DELETE_WORD }));
              setDeleting(false);
            }}
            testid="delete"
          />
          <Button label="Cancel" kind="quiet" onClick={close} />
        </Sheet>
      ) : null}
    </>
  );
}

/** Tor's page: start it afresh, after a yes. */
export function ResetTor() {
  const core = useCore();
  const [asking, setAsking] = useState(false);
  const [resetting, setResetting] = useState(false);
  const { failure, run, clear } = useAction();
  return (
    <Group>
      <Entry title="Reset Tor" sub="Forget what Tor learned and connect afresh" onClick={() => (clear(), setAsking(true))} testid="reset-tor" />
      {failure ? <Problem title="Couldn't reset Tor" failure={failure} /> : null}
      {asking ? (
        <Sheet title="Reset Tor?" close={() => setAsking(false)} busy={resetting}>
          <Say text="Forgets what Tor learned of its network and connects from the start. Use it when Tor does not connect. Nothing you hold is touched." />
          <Button
            label={resetting ? "Resetting…" : "Reset"}
            onClick={async () => {
              setResetting(true);
              await run(() => core.call("reset_tor"));
              setResetting(false);
              setAsking(false);
            }}
            testid="reset-tor-confirm"
          />
          <Button label="Cancel" kind="quiet" onClick={() => setAsking(false)} />
        </Sheet>
      ) : null}
    </Group>
  );
}
