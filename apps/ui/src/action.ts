// What a settings control does when pressed: run a call, keep the
// failure it was rejected with to be said under the control.

import { useState } from "preact/hooks";
import { failureOf } from "./core";
import type { Failure } from "./types";

/** `run` a call: its answer, or undefined with `failure` set. */
export function useAction() {
  const [failure, setFailure] = useState<Failure | null>(null);
  const run = async <T,>(call: () => Promise<T>): Promise<T | undefined> => {
    setFailure(null);
    try {
      return await call();
    } catch (e) {
      setFailure(failureOf(e));
      return undefined;
    }
  };
  return { failure, run, clear: () => setFailure(null) };
}
