import { expect, test } from "bun:test";
import { oneAtATime } from "../src/one-at-a-time";

/** A run that ends when told, counting how many began. */
function held() {
  let began = 0;
  const ends: (() => void)[] = [];
  const run = () => {
    began += 1;
    return new Promise<void>((end) => ends.push(end));
  };
  const endNext = async () => {
    ends.shift()?.();
    // Its continuation, and the next run if one is due, start.
    for (let i = 0; i < 5; i++) await Promise.resolve();
  };
  return { run, endNext, began: () => began };
}

test("a tick while a round runs starts none beside it, nor after it", async () => {
  const { run, endNext, began } = held();
  const ask = oneAtATime(run);
  const first = ask(false);
  const tick = ask(false);
  expect(began()).toBe(1);
  await endNext();
  await Promise.all([first, tick]);
  expect(began()).toBe(1);
  // Over: the next tick runs.
  void ask(false);
  expect(began()).toBe(2);
});

test("asks after something changed while a round runs make one more round, however many", async () => {
  const { run, endNext, began } = held();
  const ask = oneAtATime(run);
  const first = ask(false);
  const woke = ask(true);
  const refreshed = ask(true);
  void ask(false);
  expect(began()).toBe(1);
  await endNext();
  expect(began()).toBe(2);
  await endNext();
  await Promise.all([first, woke, refreshed]);
  expect(began()).toBe(2);
});

test("a round that fails fails its callers, and the next ask runs again", async () => {
  let runs = 0;
  const ask = oneAtATime(async () => {
    runs += 1;
    if (runs === 1) throw new Error("no network");
  });
  await expect(ask(false)).rejects.toThrow("no network");
  await ask(false);
  expect(runs).toBe(2);
});
