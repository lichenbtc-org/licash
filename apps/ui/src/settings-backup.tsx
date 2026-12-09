// Backup, after Android's Backup.kt: the 24 words behind their warning,
// the backup file saved as a download, and (here, for the first run's
// Restore) a wallet brought back from a backup file or from the encrypted
// files of a backup together with its words.

import { useState } from "preact/hooks";
import { useAction } from "./action";
import { AutoBackupSheet, autoBackupState } from "./auto-backup";
import { useAnswer, useCore, useHostState } from "./app";
import { BACKUP_BOTH, WORDS_NOT_VAULT, WRITE_DOWN, parsePhrase, phraseCopy } from "./backup-says";
import { PasswordFields, validPassword } from "./browser-controls";
import { PickFile, canShare, readFile, saveFile, shareFile } from "./files";
import { canReadFolder, chooseBackupFolder } from "./folder-read";
import { COPY_ADVICE, COPY_WARNING, WORDS_COPIED, copySecret } from "./secret-copy";
import { Actions, Button, Entry, Group, Notice, Problem, Say, Sheet, TopBar } from "./parts";
import type { BackupFound, Contract, PreparedBackup, Network, StateBundle, Staged } from "./types";

/** A moment, in the person's own language and zone. */
export const when = (seconds: number) => new Date(seconds * 1000).toLocaleString();

export function Backup() {
  const core = useCore();
  const [sheet, setSheet] = useState<"words" | "file" | "files" | "auto" | null>(null);
  const backup = useHostState()?.backup;
  const contracts = useAnswer<Contract[]>("contracts");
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
    </>
  );
}

export function Phrase(props: { close: () => void }) {
  const core = useCore();
  const [words, setWords] = useState<string[] | null>(null);
  const [birthday, setBirthday] = useState<number | null>(null);
  const [copied, setCopied] = useState(false);
  // The second warning, before the words are copied (Android's `copying`).
  const [copying, setCopying] = useState(false);
  const { failure, run } = useAction();
  return (
    <Sheet title={words && copying ? "Copy the words?" : "Recovery words"} close={props.close}>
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
          <Button label="Done" onClick={props.close} testid="words-done" />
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
          <Say text="Use it on one phone only: a wallet live on two phones can lose money." />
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
          <Say text="Restoring needs the files and your 24 words." />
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

/**
 * The first run's Restore, from a file: a backup file (everything, as saved)
 * or the encrypted files of a backup with the words that open them.
 */
export function RestoreFromFile(props: {
  back: () => void;
  making: () => Record<string, unknown>;
  onStarted: () => void;
  onRestored: () => void;
  onFailed: () => void;
}) {
  const core = useCore();
  const [files, setFiles] = useState<Staged[]>([]);
  // Whether the files came from the backup folder, as Android says of its words (Backup.kt "in the folder").
  const [folderRead, setFolderRead] = useState(false);
  const [words, setWords] = useState("");
  const [found, setFound] = useState<BackupFound | null>(null);
  // A browser wallet is unlocked by a password of its own, set as it is restored.
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");
  const picking = useAction();
  const restoring = useAction();
  // The birthday line copying the words adds is not a word (it has no field here: the files hold it).
  const phrase = parsePhrase(words).words;
  const count = phrase.split(/\s+/).filter(Boolean).length;
  const network = props.making().network as Network;
  const chainAndTor = () => {
    const { chain, tor } = props.making();
    return { ...(chain ? { chain } : {}), ...(tor ? { tor } : {}) };
  };
  const started = async (restore: () => Promise<unknown>) => {
    props.onStarted();
    if ((await restoring.run(restore)) === undefined) props.onFailed();
    else props.onRestored();
  };
  return (
    <main class="page" data-testid="restore-file">
      <TopBar title="Restore from a backup" back={props.back} />
      {core.caps.lock ? <PasswordFields {...{ password, repeated, setPassword, setRepeated }} /> : null}
      {core.caps.stateBundle ? <Group title="Backup file">
        <div class="stack">
          <p class="hint">Everything, as saved.</p>
          {core.caps.lock && !validPassword(password, repeated) ? (
            <p class="hint" data-testid="restore-file-password-first">Choose a password for this browser first.</p>
          ) : (
            <PickFile
              label="Choose the backup file"
              testid="restore-file-pick"
              chosen={async ([file]) => {
                await started(async () => {
                  const most = await core.call<number>("state_bundle_most").catch(() => undefined);
                  const bundle = await readFile(file!, most);
                  return core.call("from_state_bundle", { bundle: bundle.base64, ...(core.caps.lock ? { password } : {}), ...chainAndTor() });
                });
              }}
            />
          )}
        </div>
      </Group> : null}
      <Group title="Encrypted backup files">
        <div class="stack">
          <p class="hint">{folderRead ? "Your 24 words open the backups in the folder." : "Your 24 words open the backup files."}</p>
          {canReadFolder(core) ? (
            <>
            <p class="hint">Everything, as last backed up.</p>
            <Button
              label="Choose the backup folder"
              kind="quiet"
              testid="restore-folder-pick"
              onClick={async () => {
                setFound(null);
                const read = await picking.run(async () => {
                  const most = await core.call<number>("backup_file_most").catch(() => 64 * 1024 * 1024);
                  const staged = await chooseBackupFolder(core, most);
                  if (!staged) return null;
                  if (!staged.length) throw { kind: "failed", message: "No backup files are in that folder." };
                  return staged;
                });
                if (read) (setFiles(read), setFolderRead(true));
              }}
            />
            </>
          ) : null}
          <PickFile
            label={files.length ? `${files.length} ${files.length === 1 ? "file" : "files"} chosen` : "Choose the files"}
            testid="restore-files-pick"
            multiple
            chosen={async (picked) => {
              setFound(null);
              const most = await core.call<number>("backup_file_most").catch(() => undefined);
              const read = await picking.run(() => Promise.all(picked.map((file) => readFile(file, most))));
              if (read) (setFiles(read), setFolderRead(false));
            }}
          />
          <textarea rows={4} value={words} onInput={(e) => (setWords(e.currentTarget.value), setFound(null))} placeholder="24 words" aria-label="24 words" spellcheck={false} autoComplete="off" data-testid="restore-files-words" />
          {picking.failure ? <Problem title="Couldn't read the files" failure={picking.failure} /> : null}
          {found ? (
            <>
              <Say text={`Your backup of ${when(found.made_at)}: everything as it was then.`} />
              {found.newer_unusable ? <Say text="A newer one is in these files but cannot be used yet: wait for the sync to finish, or restore this older one." /> : null}
              {found.writers > 1 ? <Say text={`Backups of ${found.writers} wallets are in these files: this is the newest, so use it on one device only.`} /> : null}
            </>
          ) : null}
          {restoring.failure ? <Problem title="Couldn't restore" failure={restoring.failure} /> : null}
          <Actions>
            {found ? (
              <Button
                label="Restore"
                disabled={core.caps.lock && !validPassword(password, repeated)}
                onClick={() => started(() => core.call("from_backup", { phrase, network, files, generation: found.generation, ...(core.caps.lock ? { password } : {}), ...chainAndTor() }))}
                testid="restore-files-go"
              />
            ) : (
              <Button
                label="Find backup"
                disabled={!files.length || count !== 24}
                onClick={async () => {
                  const answer = await restoring.run(() => core.call<BackupFound | null>("find_backup", { phrase, network, files }));
                  if (answer === null) restoring.run(() => Promise.reject({ kind: "failed", message: "No backup of these words there, on this network." }));
                  else if (answer) setFound(answer);
                }}
                testid="restore-files-find"
              />
            )}
          </Actions>
        </div>
      </Group>
    </main>
  );
}
