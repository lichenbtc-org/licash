// Backup, after Android's Backup.kt: the recovery words behind their warning
// (`Phrase`, the one view of them), the backup file saved as a download, and
// the encrypted backup in files.

import { useState } from "preact/hooks";
import { useAction } from "./action";
import { AutoBackupSheet, autoBackupState } from "./auto-backup";
import { useAnswer, useCore, useHostState } from "./app";
import { HubBackupsSheet, hubBackupsState } from "./hub-backups";
import { BACKUP_BOTH, NO_WORDS, ONE_COPY, WORDS_NOT_VAULT, WRITE_DOWN, phraseCopy } from "./backup-says";
import { canShare, saveFile, shareFile } from "./files";
import { COPY_ADVICE, COPY_WARNING, WORDS_COPIED, copySecret } from "./secret-copy";
import { Button, Entry, Group, Notice, Problem, Say, Sheet } from "./parts";
import type { Contract, HubBackupStatus, PreparedBackup, StateBundle } from "./types";

/** A moment, in the person's own language and zone. */
export const when = (seconds: number) => new Date(seconds * 1000).toLocaleString();

export function Backup() {
  const core = useCore();
  const [sheet, setSheet] = useState<"words" | "file" | "files" | "auto" | "hubs" | null>(null);
  const backup = useHostState()?.backup;
  const contracts = useAnswer<Contract[]>("contracts");
  const hubBackups = useAnswer<boolean>("hub_backups");
  const hubStatus = useAnswer<HubBackupStatus[]>("hub_backup_status");
  const due = useHostState()?.hub_backups_due === true;
  // A vault is not in the words: the page says so while the wallet holds one.
  const vault = core.caps.vaults && (contracts ?? []).length > 0;
  return (
    <>
      {vault ? (
        <Notice text={WORDS_NOT_VAULT} testid="backup-vault" />
      ) : null}
      <Group>
        {/* As Android's page: words, the backup kept by itself (here, the encrypted one), the file as of now; no glyphs. */}
        <Entry title="Recovery words" sub="Your keys, on paper" onClick={() => setSheet("words")} testid="backup-words" />
        <Entry title="Hub backups" sub={hubBackupsState(hubBackups, due, hubStatus)} onClick={() => setSheet("hubs")} testid="backup-hubs" />
        {core.caps.backupFolder ? <Entry title="Automatic backup" sub={autoBackupState(backup)} onClick={() => setSheet("auto")} testid="backup-auto" /> : null}
        {core.caps.backupFiles ? (
          <>
            <Entry title="Encrypted backup" sub="Everything, encrypted with your words" onClick={() => setSheet("files")} testid="backup-files" />
            {core.caps.stateBundle ? <Entry title="Backup file" sub="Everything, as of now" onClick={() => setSheet("file")} testid="backup-file" /> : null}
          </>
        ) : null}
      </Group>
      {sheet === "words" ? <Phrase close={() => setSheet(null)} /> : null}
      {sheet === "file" ? <BackupFile close={() => setSheet(null)} /> : null}
      {sheet === "files" ? <EncryptedBackup close={() => setSheet(null)} /> : null}
      {sheet === "auto" ? <AutoBackupSheet close={() => setSheet(null)} /> : null}
      {sheet === "hubs" ? <HubBackupsSheet close={() => setSheet(null)} /> : null}
    </>
  );
}

/** The recovery words behind a warning; `close` is told whether they were shown. */
export function Phrase(props: { close: (shown: boolean) => void }) {
  const core = useCore();
  const [words, setWords] = useState<string[] | null>(null);
  const [birthday, setBirthday] = useState<number | null>(null);
  const [copied, setCopied] = useState(false);
  // The second warning, before the words are copied (Android's `copying`).
  const [copying, setCopying] = useState(false);
  const { failure, run } = useAction();
  const wordless = useAnswer<boolean>("has_words") === false;
  if (wordless) {
    return (
      <Sheet title="Recovery words" close={() => props.close(false)}>
        <Say text={NO_WORDS} />
        <Button label="Done" onClick={() => props.close(false)} testid="no-words-done" />
      </Sheet>
    );
  }
  return (
    <Sheet title={words && copying ? "Copy the words?" : "Recovery words"} close={() => props.close(words !== null)}>
      {words && copying ? (
        <>
          <Notice text={COPY_WARNING} testid="copy-warning" />
          <Say text={COPY_ADVICE} />
          <Button
            label="Copy anyway"
            onClick={async () => {
              // The words and, on a line after them, the birthday: what the restore reads back.
              await copySecret(phraseCopy(words, birthday));
              setCopying(false);
              setCopied(true);
            }}
            testid="copy-words-confirm"
          />
          <Button label="Back" kind="quiet" onClick={() => setCopying(false)} testid="copy-words-back" />
        </>
      ) : words ? (
        <>
          <ol class="words" data-testid="words">
            {words.map((word, i) => (
              <li key={i}>{word}</li>
            ))}
          </ol>
          {birthday ? (
            <>
              <div class="line" data-testid="birthday">
                <span class="label">Wallet birthday</span>
                <span class="value">Block {birthday.toLocaleString("en-US")}</span>
              </div>
              <Say text={WRITE_DOWN} />
            </>
          ) : null}
          {copied ? <Say text={WORDS_COPIED} /> : null}
          <Button label="Done" onClick={() => props.close(true)} testid="words-done" />
          <Button label={copied ? "Copied" : "Copy words"} kind="quiet" disabled={copied} onClick={() => setCopying(true)} testid="copy-words" />
        </>
      ) : (
        <>
          <Say text="Anyone with these words can take your money. Write them on paper and never share them." />
          <Say text={BACKUP_BOTH(!!core.caps.backupFolder)} />
          {failure ? <Problem title="Couldn't show the words" failure={failure} /> : null}
          <Button
            label="Show words"
            kind="danger"
            onClick={async () => {
              const phrase = await run(() => core.call<string>("words"));
              if (phrase === undefined) return;
              setWords(phrase.split(/\s+/));
              setBirthday((await core.call<number | null>("birthday").catch(() => null)) ?? null);
            }}
            testid="show-words"
          />
        </>
      )}
    </Sheet>
  );
}

function BackupFile(props: { close: () => void }) {
  const core = useCore();
  const [saved, setSaved] = useState(false);
  const { failure, run } = useAction();
  return (
    <Sheet title="Backup file" close={props.close}>
      {saved ? (
        <>
          <Say text="Saved. Save a new one after new payments." />
          <Button label="Done" onClick={props.close} testid="backup-done" />
        </>
      ) : (
        <>
          <Say text="Everything this wallet holds, as of now. It is not encrypted: keep it private." />
          <Say text={ONE_COPY} />
          {failure ? <Problem title="Couldn't save the file" failure={failure} /> : null}
          <Button
            label="Save file"
            onClick={async () => {
              const bundle = await run(() => core.call<StateBundle>("export_state_bundle"));
              if (!bundle) return;
              saveFile(bundle.name, bundle.base64);
              setSaved(true);
            }}
            testid="backup-save"
          />
          {canShare() ? (
            <Button
              label="Share file"
              kind="quiet"
              onClick={async () => {
                const bundle = await run(() => core.call<StateBundle>("export_state_bundle"));
                if (!bundle) return;
                await shareFile(bundle.name, bundle.base64);
                setSaved(true);
              }}
              testid="backup-share"
            />
          ) : null}
        </>
      )}
    </Sheet>
  );
}

/** The backup of the wallet in files (what Android writes to a synced folder), saved to be put there. */
function EncryptedBackup(props: { close: () => void }) {
  const core = useCore();
  const [saved, setSaved] = useState<number | null>(null);
  const { failure, run } = useAction();
  return (
    <Sheet title="Encrypted backup" close={props.close}>
      {saved !== null ? (
        <>
          <Say text={saved ? `Saved ${saved} ${saved === 1 ? "file" : "files"}. Keep them together, in a folder you sync.` : "Nothing changed since the last backup."} />
          <Button label="Done" onClick={props.close} testid="backup-done" />
        </>
      ) : (
        <>
          <Say text="Everything this wallet holds, encrypted with your recovery words, as files to keep in a folder you sync." />
          <Say text="Restoring needs the files and your recovery words." />
          {failure ? <Problem title="Couldn't make the backup" failure={failure} /> : null}
          <Button
            label="Save files"
            onClick={async () => {
              const made = await run(() => core.call<PreparedBackup>("prepare_backup", { present: [], force: true, others: [] }));
              if (!made) return;
              for (const file of made.files) saveFile(file.name, file.base64);
              if (made.step.type === "write") {
                const generation = made.step.run.generation;
                await run(() => core.call("backup_published", { generation }));
              }
              setSaved(made.files.length);
            }}
            testid="backup-save-files"
          />
        </>
      )}
    </Sheet>
  );
}
