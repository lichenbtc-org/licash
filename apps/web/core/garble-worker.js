// A garbling worker (src/garble.rs): the wallet worker's wasm module run
// in a worker of its own, to build what its jobs ask. It is spawned from the
// wallet worker (src/garble/pool.rs), which first sends the module it runs,
// compiled, then one job at a time as bytes, and gets the bytes built back.
import init, { garble_run } from "./licash_web.js";

let ready;

self.onmessage = async ({ data }) => {
  if (data.start) {
    // The module as the wallet worker has it; if it could not send one, this
    // downloads the wasm beside it.
    ready = init(data.module ? { module_or_path: data.module } : undefined);
    // Said once it has run (the pool starts nothing on a worker that did not),
    // or why it could not.
    ready.then(
      () => self.postMessage({ ready: true }),
      (e) => self.postMessage({ error: String(e) }),
    );
    return;
  }
  try {
    await ready;
    const reply = garble_run(data);
    self.postMessage({ reply }, [reply.buffer]);
  } catch (e) {
    self.postMessage({ error: String(e) });
  }
};
