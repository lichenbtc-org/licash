// The regtest stack of apps/e2e/docker-compose.yml, as the browser tests
// reach what lies outside the wallet: the Lightning node paying and
// being paid, and the chain.

import { execFile, execFileSync, spawn } from "node:child_process";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";

const file = fileURLToPath(new URL("../../e2e/docker-compose.yml", import.meta.url));
const project = process.env.LICASH_E2E_PROJECT ?? "licash-e2e";

function compose(args: string[]): string {
  return execFileSync("docker", ["compose", "-p", project, "-f", file, ...args], {
    encoding: "utf8",
    maxBuffer: 16 << 20,
  });
}

function lncli(node: string, args: string[]): string {
  return compose(["exec", "-T", node, "lncli", "--network=regtest", ...args]);
}

export const OUTSIDE = "outside-ln";

/** An invoice of `node` for `sat`: its request and hash. */
export function invoice(node: string, sat: number): { request: string; hash: string } {
  const added = JSON.parse(lncli(node, ["addinvoice", "--amt", String(sat)]));
  return { request: added.payment_request, hash: added.r_hash };
}

/**
 * Whether `node` paid `request`, in the background: the payment waits for
 * the wallet to take it, which the page does meanwhile.
 */
export async function pay(node: string, request: string): Promise<boolean> {
  const args = ["compose", "-p", project, "-f", file, "exec", "-T", node, "lncli", "--network=regtest",
    "payinvoice", "--force", "--json", "--timeout=3m", request];
  try {
    const { stdout } = await promisify(execFile)("docker", args, { maxBuffer: 16 << 20 });
    return stdout.includes('"SUCCEEDED"');
  } catch (e) {
    // lncli exits non-zero on a failed payment, with its answer on stdout.
    return String((e as { stdout?: string }).stdout ?? "").includes('"SUCCEEDED"');
  }
}

/** Where `node`'s invoice of `hash` stands, such as SETTLED. */
export function invoiceState(node: string, hash: string): string {
  return JSON.parse(lncli(node, ["lookupinvoice", hash])).state;
}

/** The stack's Nostr relay, as the browser reaches it. */
export const RELAY = "ws://127.0.0.1:38390";

/** Stop the stack's relay (so that it refuses connections), or start it again. */
export function relay(up: boolean): void {
  compose([up ? "start" : "stop", "relay"]);
}

/**
 * Run the stack's helper test `name` (apps/e2e/tests/web.rs), which takes
 * the payment `code` of a web wallet: it fails if the helper does.
 */
export function helper(name: string, code: string): void {
  const root = fileURLToPath(new URL("../../..", import.meta.url));
  execFileSync(
    "cargo",
    ["test", "--locked", "--manifest-path", "apps/Cargo.toml", "-p", "licash-e2e", "--test", "web",
      "--", "--ignored", "--exact", name, "--nocapture"],
    { cwd: root, env: { ...process.env, LICASH_WEB_PAYEE: code }, encoding: "utf8", stdio: "inherit", timeout: 10 * 60_000 },
  );
}

/**
 * The recovery device's side (apps/e2e/tests/web.rs), started in the
 * background in `dir`: it writes its pairing code there as `pairing`, waits for
 * the web wallet's export saved as `export`, imports it and writes what it
 * imported as `imported`. Done when its test is, which fails if the device's
 * import did.
 */
export function startDevice(dir: string): Promise<void> {
  const root = fileURLToPath(new URL("../../..", import.meta.url));
  return new Promise((resolve, reject) => {
    const child = spawn(
      "cargo",
      ["test", "--locked", "--manifest-path", "apps/Cargo.toml", "-p", "licash-e2e", "--test", "web",
        "--", "--ignored", "--exact", "a_recovery_device_imports_a_web_wallets_notes", "--nocapture"],
      { cwd: root, env: { ...process.env, LICASH_WEB_DEVICE_DIR: dir }, stdio: "inherit" },
    );
    child.on("error", reject);
    child.on("exit", (code) => (code === 0 ? resolve() : reject(new Error(`the recovery device's test exited with ${code}`))));
  });
}

/** Bitcoin Core's answer to `method` of the stack's regtest node, through its wallet `wallet` if one. */
function core(method: string, params: (string | number)[] = [], wallet?: string): string {
  return compose(["exec", "-T", "bitcoind", "bitcoin-cli", "-regtest", "-rpcuser=licash", "-rpcpassword=licash",
    ...(wallet ? [`-rpcwallet=${wallet}`] : []), method, ...params.map(String)]).trim();
}

/** Mine `blocks` blocks on the stack's regtest chain. */
export function mine(blocks = 1): void {
  const address = core("getnewaddress", [], "miner");
  core("generatetoaddress", [blocks, address]);
}

/**
 * How many blocks deep output `vout` of transaction `txid` is, unspent: 0 in
 * no block, or spent or unknown (the node keeps no index of transactions).
 */
export function confirmations(txid: string, vout = 0): number {
  const out = core("gettxout", [txid, vout, "true"]);
  return out ? ((JSON.parse(out) as { confirmations?: number }).confirmations ?? 0) : 0;
}

/** Pay `sat` to `address` from the miner's wallet, in no block yet: the transaction's id. */
export function sendTo(address: string, sat: number): string {
  return core("sendtoaddress", [address, (sat / 1e8).toFixed(8)], "miner");
}

/**
 * The swap provider funded on Bitcoin, if need be, to pay out `atLeast` sat
 * (its largest coin, `chain.max` of its info): once its own wallet found the
 * coins.
 */
export async function fundProvider(atLeast: number): Promise<void> {
  const max = async (): Promise<number> => {
    const info = (await (await fetch("http://127.0.0.1:38340/v1/swaps/info")).json()) as { chain?: { max: number } };
    return info.chain?.max ?? 0;
  };
  if ((await max()) >= atLeast) return;
  sendTo(compose(["exec", "-T", "swaps", "licash-swaps", "address"]).trim(), 300_000);
  for (let tries = 0; tries < 60 && (await max()) < atLeast; tries++) {
    mine(1);
    await new Promise((resolve) => setTimeout(resolve, 2_000));
  }
}

/**
 * An invoice of `msat` for the Lightning Address `name@host`, as a payer's
 * wallet asks it (LNURL-pay): its request.
 */
export async function addressInvoice(address: string, msat: number): Promise<string> {
  const [name, host] = address.split("@");
  const pay = (await (await fetch(`http://${host}/.well-known/lnurlp/${name}`)).json()) as { callback: string; minSendable: number };
  if (msat < pay.minSendable) throw new Error(`${address} takes at least ${pay.minSendable} msat`);
  const answer = (await (await fetch(`${pay.callback}?amount=${msat}`)).json()) as { pr?: string; reason?: string };
  if (!answer.pr) throw new Error(answer.reason ?? "no invoice");
  return answer.pr;
}

/** A new address of the miner's wallet, to be paid on Bitcoin. */
export function newAddress(): string {
  return core("getnewaddress", [], "miner");
}

/** What `address` of the miner's wallet was paid in blocks, in sat. */
export function receivedBy(address: string): number {
  return Math.round(Number(core("getreceivedbyaddress", [address, 1], "miner")) * 1e8);
}

/** The stack's Bitcoin Core as `host:port` of the JSON-RPC, as the host reaches it. */
export function coreRpc(): string {
  // Asked of Docker once: a `docker compose port` takes a good part of a second, blocking the test's process, and
  // the Esplora stand-in asks for each call to Core (a file of filters is two calls a block).
  rpcAddress ??= compose(["port", "bitcoind", "18443"]).trim().replace(/^0\.0\.0\.0/, "127.0.0.1");
  return rpcAddress;
}
let rpcAddress: string | undefined;
