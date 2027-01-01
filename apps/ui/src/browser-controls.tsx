import { useState } from "preact/hooks";
import { useAction } from "./action";
import { useCore } from "./app";
import { Button, Entry, Field, Group, Notice, Problem, Say, Sheet, typedWord, WordField } from "./parts";

export function NotSaved() {
  return (
    <Notice title="Not saved" text="This wallet lives in this tab only. Close it and it is gone, unless you wrote down the recovery words." testid="not-saved" />
  );
}

export function validPassword(password: string, repeated: string) {
  return [...password].length >= 8 && password === repeated;
}

export function PasswordFields(props: {
  password: string;
  repeated: string;
  setPassword: (value: string) => void;
  setRepeated: (value: string) => void;
}) {
  return (
    <Group title="Password">
      <div class="stack">
        <p class="hint">This password unlocks the wallet in this browser. Only your recovery words can reset it.</p>
        <Field label="Password (at least 8 characters)">
          <input type="password" autoComplete="new-password" value={props.password} onInput={(e) => props.setPassword(e.currentTarget.value)} data-testid="password" />
        </Field>
        <Field label="Repeat the password">
          <input type="password" autoComplete="new-password" value={props.repeated} onInput={(e) => props.setRepeated(e.currentTarget.value)} data-testid="password-repeat" />
        </Field>
        {props.repeated && props.password !== props.repeated ? <p class="hint error">The passwords must match.</p> : null}
      </div>
    </Group>
  );
}

/** The word to type before the wallet is erased; the core checks it again. */
export const ERASE_WORD = "erase";

/** Erase, in a group of its own: a red row, then a sheet asking for the word (as the desktop's Delete wallet). */
export function EraseWallet() {
  const core = useCore();
  const [asking, setAsking] = useState(false);
  const [typed, setTyped] = useState("");
  const [erasing, setErasing] = useState(false);
  const { failure, run, clear } = useAction();
  const close = () => (setAsking(false), setTyped(""), clear());
  return (
    <>
      <Group>
        <Entry title="Erase this wallet from this browser" danger onClick={() => setAsking(true)} testid="erase-wallet" />
      </Group>
      {asking ? (
        <Sheet title="Erase this wallet?" close={close} busy={erasing}>
          <Say text="This deletes this browser’s wallet data, including its access to balances at hubs." />
          <WordField word={ERASE_WORD} value={typed} set={setTyped} testid="erase-confirm" />
          {failure ? <Problem title="Couldn't erase the wallet" failure={failure} /> : null}
          <Button
            label={erasing ? "Erasing…" : "Erase"}
            kind="danger"
            disabled={!typedWord(typed, ERASE_WORD)}
            onClick={async () => {
              setErasing(true);
              // Done, the first screen shows in its place.
              await run(() => core.call("erase", { confirm: ERASE_WORD }));
              setErasing(false);
            }}
            testid="erase"
          />
          <Button label="Cancel" kind="quiet" onClick={close} />
        </Sheet>
      ) : null}
    </>
  );
}
