import { useState } from "preact/hooks";
import { useCore } from "./app";
import { failureOf } from "./core";
import { Button, Group, Problem } from "./parts";
import type { Failure } from "./types";

export function NotSaved() {
  return (
    <p class="test-only" data-testid="not-saved">
      Not saved: this wallet lives in this tab only. Close it and it is gone, unless you wrote down the 24 words.
    </p>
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
      <p class="hint">This password unlocks the wallet in this browser. Only your 24 words can reset it.</p>
      <label class="field">
        Password (at least 8 characters)
        <input type="password" autoComplete="new-password" value={props.password} onInput={(e) => props.setPassword(e.currentTarget.value)} data-testid="password" />
      </label>
      <label class="field">
        Repeat the password
        <input type="password" autoComplete="new-password" value={props.repeated} onInput={(e) => props.setRepeated(e.currentTarget.value)} data-testid="password-repeat" />
      </label>
      {props.repeated && props.password !== props.repeated ? <p class="hint">The passwords must match.</p> : null}
    </Group>
  );
}

export function EraseWallet() {
  const core = useCore();
  const [confirm, setConfirm] = useState("");
  const [failure, setFailure] = useState<Failure | null>(null);
  const erase = async () => {
    setFailure(null);
    try {
      await core.call("erase", { confirm: "erase" });
    } catch (e) {
      setFailure(failureOf(e));
    }
  };
  return (
    <details class="more">
      <summary>Erase this wallet from this browser</summary>
      <label class="field">
        This deletes this browser’s wallet data, including its access to balances at hubs. Type erase to confirm.
        <input value={confirm} onInput={(e) => setConfirm(e.currentTarget.value)} autoComplete="off" />
      </label>
      {failure ? <Problem title="Couldn't erase the wallet" failure={failure} /> : null}
      <Button label="Erase this wallet from this browser" kind="danger" onClick={erase} disabled={confirm !== "erase"} />
    </details>
  );
}
