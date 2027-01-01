// The one Restore, after Android's (Backup.kt `Restore`): a backup folder, a
// backup file, or the recovery words, each its own step behind an entry. The
// first run's Restore (a wallet to make from them) and a stored wallet's
// (its password forgotten, the words setting a new one) are this one.

import { useState } from "preact/hooks";
import { useAction } from "./action";
import { ONE_COPY, PHRASE_WORDS, RESTORE_WORDS, birthdayHint, birthdayOk, parsePhrase } from "./backup-says";
import { NetworkChoices } from "./network-choices";
import { PasswordFields, validPassword } from "./browser-controls";
import { failureOf } from "./core";
import { useCore } from "./app";
import { PickFile, readFile, readFiles } from "./files";
import { canReadFolder, chooseBackupFolder } from "./folder-read";
import { Actions, Button, Entry, Field, Group, Problem, Say, TopBar } from "./parts";
import { when } from "./settings-backup";
import type { BackupFound, Failure, Network, Staged } from "./types";

type Step = "choose" | "words" | "file" | "folder";

type Making = {
  reset?: never;
  making: () => Record<string, unknown>;
  onStarted: () => void;
  /** `keysOnly`: made of the words alone, the notes and hubs to be looked for at the hubs. */
  onRestored: (keysOnly: boolean) => void;
  onFailed: () => void;
};

const NO_BACKUP = "No backup of these words there, on this network.";

export function Restore(
  props: {
    back: () => void;
  } & (
    | {
        /** A stored wallet whose password is forgotten: its words set a new one. */
        reset: { network: Network | null };
      }
    | Making
  ),
) {
  const core = useCore();
  const [step, setStep] = useState<Step>(props.reset ? "words" : "choose");
  const [text, setText] = useState("");
  const [birthday, setBirthday] = useState("");
  const [network, setNetwork] = useState<Network>("mutinynet");
  // A browser wallet is unlocked by a password of its own, set as it is restored.
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");
  const [failure, setFailure] = useState<Failure | null>(null);
  const [files, setFiles] = useState<Staged[]>([]);
  // Whether the files came from the backup folder, as Android says of its words (Backup.kt "in the folder").
  const [folderRead, setFolderRead] = useState(false);
  const [found, setFound] = useState<BackupFound | null>(null);
  const picking = useAction();
  // What was pasted may carry the `birthday BLOCK` line copying the words adds: not a word.
  const phrase = parsePhrase(text).words;
  const count = phrase.split(/\s+/).filter(Boolean).length;
  const badBirthday = birthday !== "" && !birthdayOk(birthday);
  const passwordOk = !core.caps.lock || validPassword(password, repeated);
  const canFolder = canReadFolder(core);
  const folderEntry = canFolder ? "Backup folder" : "Backup files";

  const target = () => (props.reset ? { network: props.reset.network ?? network } : props.making());
  const chainAndTor = () => {
    const { chain, tor } = props.reset ? ({} as Record<string, unknown>) : props.making();
    return { ...(chain ? { chain } : {}), ...(tor ? { tor } : {}) };
  };
  const restoreWith = async (restore: () => Promise<unknown>, keysOnly = false) => {
    setFailure(null);
    if (!props.reset) props.onStarted();
    try {
      await restore();
      if (!props.reset) props.onRestored(keysOnly);
    } catch (e) {
      if (!props.reset) props.onFailed();
      setFailure(failureOf(e));
    }
  };
  const open = (to: Step) => {
    setFailure(null);
    setStep(to);
  };
  const leave = () => (step === "choose" || props.reset ? props.back() : open("choose"));

  const typed = (value: string) => {
    const pasted = parsePhrase(value);
    setFound(null);
    if (pasted.birthday === null) return setText(value);
    setBirthday(pasted.birthday);
    setText(pasted.words);
  };
  const phraseField = (
    <>
      <textarea rows={step === "words" ? 6 : 4} value={text} onInput={(e) => typed(e.currentTarget.value)} placeholder={`${PHRASE_WORDS} words`} aria-label={`${PHRASE_WORDS} words`} spellcheck={false} autoComplete="off" data-testid="phrase" />
      <p class={count > PHRASE_WORDS ? "hint error" : "hint"} data-testid="phrase-count">{count} of {PHRASE_WORDS}</p>
    </>
  );
  const passwords = core.caps.lock ? <PasswordFields {...{ password, repeated, setPassword, setRepeated }} /> : null;
  const problem = failure ? <Problem title="Couldn't restore" failure={failure} /> : null;

  return (
    <main class="page" data-testid="restore-page">
      <TopBar title={props.reset ? "Restore" : "Restore a wallet"} back={leave} />
      {step === "choose" ? (
        <>
          <Say text={ONE_COPY} />
          <Group>
            {core.caps.backupFiles ? <Entry title={folderEntry} sub="Everything, as last backed up" onClick={() => open("folder")} testid="restore-folder" /> : null}
            {core.caps.backupFiles && core.caps.stateBundle ? <Entry title="Backup file" sub="Everything, as saved" onClick={() => open("file")} testid="restore-file" /> : null}
            <Entry title="Recovery words" sub={RESTORE_WORDS} onClick={() => open("words")} testid="restore-words" />
          </Group>
        </>
      ) : null}
      {step === "words" ? (
        <>
          <p class="hint">{props.reset
            ? "Use this wallet's recovery words to set a new password."
            : core.kind === "web"
              ? "The recovery words bring back the wallet's keys. Onchain coins received before come back only if you name a block to look from; with none, it looks from now. Balances at hubs come back from a backup only: your hubs are asked for one next."
              : "The recovery words bring back the wallet's coins onchain. Balances at hubs come back from a backup only: your hubs are asked for one next."}</p>
          {props.reset && !props.reset.network ? <NetworkChoices network={network} select={setNetwork} /> : null}
          {phraseField}
          {core.caps.onchain ? (
            <Field label="Wallet birthday (optional)" hint={birthdayHint(core.kind, badBirthday)} error={badBirthday}>
              <input inputMode="numeric" value={birthday} onInput={(e) => setBirthday(e.currentTarget.value.replace(/\D/g, ""))} placeholder={core.kind === "web" ? "now" : "its first"} aria-invalid={badBirthday} data-testid="restore-birthday" />
            </Field>
          ) : null}
          {passwords}
          {problem}
          <Actions>
            <Button
              label={props.reset ? "Set a new password" : "Restore"}
              disabled={count !== PHRASE_WORDS || badBirthday || !passwordOk}
              onClick={() =>
                restoreWith(
                  () => core.call("restore", { ...target(), words: phrase, ...(birthday.trim() ? { birthday: Number(birthday.trim()) } : {}), ...(core.caps.lock ? { password } : {}) }),
                  true,
                )
              }
              testid="restore"
            />
          </Actions>
        </>
      ) : null}
      {step === "file" ? (
        <>
          <Say text="Everything, as saved." />
          {passwords}
          {core.caps.lock && !passwordOk ? (
            <p class="hint" data-testid="restore-file-password-first">Choose a password for this browser first.</p>
          ) : (
            <PickFile
              label="Choose the backup file"
              testid="restore-file-pick"
              chosen={([file]) =>
                restoreWith(async () => {
                  const most = await core.call<number>("state_bundle_most").catch(() => undefined);
                  const bundle = await readFile(file!, most);
                  return core.call("from_state_bundle", { bundle: bundle.base64, ...(core.caps.lock ? { password } : {}), ...chainAndTor() });
                })
              }
            />
          )}
          {problem}
        </>
      ) : null}
      {step === "folder" ? (
        <>
          {passwords}
          <Say text={folderRead ? "Your recovery words open the backups in the folder." : "Your recovery words open the backup files."} />
          {canFolder ? (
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
          ) : null}
          <PickFile
            label={files.length ? `${files.length} ${files.length === 1 ? "file" : "files"} chosen` : "Choose the files"}
            testid="restore-files-pick"
            multiple
            chosen={async (picked) => {
              setFound(null);
              const most = await core.call<number>("backup_file_most").catch(() => 64 * 1024 * 1024);
              const read = await picking.run(() => readFiles(picked, most));
              if (read) (setFiles(read), setFolderRead(false));
            }}
          />
          {phraseField}
          {picking.failure ? <Problem title="Couldn't read the files" failure={picking.failure} /> : null}
          {found ? (
            <>
              <Say text={`Your backup of ${when(found.made_at)}: everything as it was then.`} />
              {found.newer_unusable ? <Say text="A newer one is in these files but cannot be used yet: wait for the sync to finish, or restore this older one." /> : null}
              {found.writers > 1 ? <Say text={`Backups of ${found.writers} wallets are in these files: this is the newest, so use it on one device only.`} /> : null}
            </>
          ) : null}
          {problem}
          <Actions>
            {found ? (
              <Button
                label="Restore"
                disabled={!passwordOk}
                onClick={() => restoreWith(() => core.call("from_backup", { phrase, network: (target().network as Network), files, generation: found.generation, ...(core.caps.lock ? { password } : {}), ...chainAndTor() }))}
                testid="restore"
              />
            ) : (
              <Button
                label="Find backup"
                disabled={!files.length || count !== PHRASE_WORDS}
                onClick={async () => {
                  setFailure(null);
                  try {
                    const answer = await core.call<BackupFound | null>("find_backup", { phrase, network: target().network, files });
                    if (answer === null) setFailure({ kind: "failed", message: NO_BACKUP });
                    else if (answer) setFound(answer);
                  } catch (e) {
                    setFailure(failureOf(e));
                  }
                }}
                testid="find-backup"
              />
            )}
          </Actions>
        </>
      ) : null}
    </main>
  );
}
