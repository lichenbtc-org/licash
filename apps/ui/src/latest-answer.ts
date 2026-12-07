/**
 * The answer to the latest question, however slow: `ask` sends the request,
 * and `apply` gets what it answers when it arrives. The same question (its
 * items equal) asked while a request is under way is not sent beside it: one
 * more request is sent when that ends, however many asked. A different
 * question is sent at once, and what an older one answers, whenever it
 * arrives, is never applied. A request that fails changes nothing and is
 * not told. After `stop`, nothing is applied or sent.
 */
export function latestAnswer<T>(apply: (answer: T) => void): {
  ask: (question: readonly unknown[], request: () => Promise<T>) => void;
  stop: () => void;
} {
  let question: readonly unknown[] = [];
  let request: () => Promise<T> = () => Promise.reject(new Error("no question"));
  let sent = 0;
  let underWay = false;
  let again = false;
  let stopped = false;

  const send = () => {
    const mine = ++sent;
    underWay = true;
    again = false;
    const settle = (answered: { value: T } | null) => {
      // Superseded by another question's request, or over.
      if (stopped || mine !== sent) return;
      underWay = false;
      if (answered) apply(answered.value);
      if (again) send();
    };
    new Promise<T>((resolve) => resolve(request())).then(
      (value) => settle({ value }),
      () => settle(null),
    );
  };

  return {
    ask(next, nextRequest) {
      if (stopped) return;
      request = nextRequest;
      if (underWay && next.length === question.length && next.every((item, i) => Object.is(item, question[i]))) {
        again = true;
        return;
      }
      question = next;
      send();
    },
    stop() {
      stopped = true;
    },
  };
}
