// While a vault is being opened the host does it on its own and says nothing
// on each step (the desktop's does not bump the state's revision), nor when
// its F is buried and it turns from confirming to protecting: the page asks
// again, every few seconds, so the opening's steps, and its end, are the ones
// on screen.

import { useEffect } from "preact/hooks";
import { pokeAnswers, useAnswer } from "./app";
import { isSettingUp } from "./vault-logic";
import type { Contract } from "./types";

/** Between asks while a vault is opening. */
export const OPENING_POLL_MS = 3000;

export function OpeningWatch() {
  const contracts = useAnswer<Contract[]>("contracts");
  const opening = isSettingUp(contracts ?? []);
  useEffect(() => {
    if (!opening) return;
    const timer = setInterval(pokeAnswers, OPENING_POLL_MS);
    return () => clearInterval(timer);
  }, [opening]);
  return null;
}
