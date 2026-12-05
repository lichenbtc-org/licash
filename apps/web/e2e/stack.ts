// The regtest stack of apps/e2e/docker-compose.yml, as the browser tests
// reach what lies outside the wallet: the Lightning node paying and
// being paid, and the chain.

import { execFile, execFileSync } from "node:child_process";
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

/** Pay `sat` to `address` from the miner's wallet, in no block yet: the transaction's id. */
export function sendTo(address: string, sat: number): string {
  return core("sendtoaddress", [address, (sat / 1e8).toFixed(8)], "miner");
}

/** The stack's Bitcoin Core as `host:port` of the JSON-RPC, as the host reaches it. */
export function coreRpc(): string {
  return compose(["port", "bitcoind", "18443"]).trim().replace(/^0\.0\.0\.0/, "127.0.0.1");
}
