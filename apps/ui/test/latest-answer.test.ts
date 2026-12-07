import { expect, test } from "bun:test";
import { latestAnswer } from "../src/latest-answer";

/** Requests that end when told, in the order sent. */
function held() {
  const ends: { ok: (v: string) => void; fail: () => void }[] = [];
  const request = () => new Promise<string>((ok, fail) => ends.push({ ok, fail: () => fail(new Error("no")) }));
  const settle = async () => {
    for (let i = 0; i < 5; i++) await Promise.resolve();
  };
  return {
    request,
    sent: () => ends.length,
    answer: async (index: number, value: string) => {
      ends[index]?.ok(value);
      await settle();
    },
    fail: async (index: number) => {
      ends[index]?.fail();
      await settle();
    },
  };
}

test("a slow answer is applied, however many asks came while it was under way", async () => {
  const got: string[] = [];
  const { request, sent, answer } = held();
  const { ask } = latestAnswer<string>((v) => got.push(v));
  ask(["a"], request);
  ask(["a"], request);
  ask(["a"], request);
  expect(sent()).toBe(1);
  await answer(0, "slow");
  expect(got).toEqual(["slow"]);
});

test("asks of the same question meanwhile make exactly one more request", async () => {
  const got: string[] = [];
  const { request, sent, answer } = held();
  const { ask } = latestAnswer<string>((v) => got.push(v));
  ask(["a"], request);
  ask(["a"], request);
  ask(["a"], request);
  await answer(0, "one");
  expect(sent()).toBe(2);
  expect(got).toEqual(["one"]);
  await answer(1, "two");
  expect(sent()).toBe(2);
  expect(got).toEqual(["one", "two"]);
  // Idle again: the next ask sends at once.
  ask(["a"], request);
  expect(sent()).toBe(3);
});

test("a changed question is sent at once and an older answer is never applied", async () => {
  const got: string[] = [];
  const { request, sent, answer } = held();
  const { ask } = latestAnswer<string>((v) => got.push(v));
  ask(["a", 1], request);
  ask(["a", 2], request);
  expect(sent()).toBe(2);
  await answer(1, "new");
  await answer(0, "old");
  expect(got).toEqual(["new"]);
  expect(sent()).toBe(2);
});

test("an older question's end does not run a follow-up asked of the new one", async () => {
  const got: string[] = [];
  const { request, sent, answer } = held();
  const { ask } = latestAnswer<string>((v) => got.push(v));
  ask(["a"], request);
  ask(["b"], request);
  ask(["b"], request);
  await answer(0, "old");
  expect(sent()).toBe(2);
  await answer(1, "b");
  expect(sent()).toBe(3);
  expect(got).toEqual(["b"]);
});

test("a core (an item by identity) that changes is a new question", async () => {
  const got: string[] = [];
  const { request, sent } = held();
  const { ask } = latestAnswer<string>((v) => got.push(v));
  const core = {};
  ask([core, "m", "{}"], request);
  ask([core, "m", "{}"], request);
  expect(sent()).toBe(1);
  ask([{}, "m", "{}"], request);
  expect(sent()).toBe(2);
});

test("after stop nothing is applied and no follow-up is sent", async () => {
  const got: string[] = [];
  const { request, sent, answer } = held();
  const { ask, stop } = latestAnswer<string>((v) => got.push(v));
  ask(["a"], request);
  ask(["a"], request);
  stop();
  await answer(0, "late");
  expect(got).toEqual([]);
  expect(sent()).toBe(1);
  ask(["b"], request);
  expect(sent()).toBe(1);
});

test("a rejection keeps what was answered and still runs the follow-up", async () => {
  const got: string[] = [];
  const { request, sent, answer, fail } = held();
  const { ask } = latestAnswer<string>((v) => got.push(v));
  ask(["a"], request);
  await answer(0, "first");
  ask(["a"], request);
  ask(["a"], request);
  await fail(1);
  expect(got).toEqual(["first"]);
  expect(sent()).toBe(3);
  await answer(2, "third");
  expect(got).toEqual(["first", "third"]);
});

test("a rejection with nothing asked meanwhile sends nothing more", async () => {
  const { request, sent, fail } = held();
  const { ask } = latestAnswer<string>(() => {});
  ask(["a"], request);
  await fail(0);
  expect(sent()).toBe(1);
  ask(["a"], request);
  expect(sent()).toBe(2);
});
