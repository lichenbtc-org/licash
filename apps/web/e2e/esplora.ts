// An Esplora API over the stack's Bitcoin Core, for the browser: the web
// wallet reads Bitcoin from an Esplora server, which the stack has none of.
// Only what the wallet asks (apps/web/core/src/esplora.rs), answering
// cross-origin requests as the public ones do.

import { createServer, type Server } from "node:http";
import { coreRpc } from "./stack";

export const ESPLORA = "http://127.0.0.1:38391";

/** Where the block-dn stand-in is (under the Esplora's origin, which the page may already connect to): the web server's `--cdn`. */
export const BLOCK_DN = `${ESPLORA}/cdn`;

/** What the page asked of the block-dn stand-in, to tell the filters were used. */
export const blockDnAsked = { status: 0, files: 0, singles: 0, ranges: 0 };

/** How many times the redirect of `/redirected/...` was followed to its target, a stand-in for a private network's address. */
export const redirectFollowed = { hits: 0 };

async function rpc<T>(method: string, params: unknown[] = []): Promise<T> {
  const auth = Buffer.from("licash:licash").toString("base64");
  const response = await fetch(`http://${coreRpc()}/`, {
    method: "POST",
    headers: { authorization: `Basic ${auth}`, "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "1.0", id: "esplora", method, params }),
  });
  const answer = (await response.json()) as { result: T; error: { code: number; message: string } | null };
  if (answer.error) throw Object.assign(new Error(answer.error.message), { code: answer.error.code });
  return answer.result;
}

const CORS = {
  "access-control-allow-origin": "*",
  "access-control-allow-methods": "GET, POST, OPTIONS",
  "access-control-allow-headers": "Content-Type",
};

/**
 * What the public Esplora of Mutinynet lets a browser keep (its `Cache-Control`): the tip's height for four hours,
 * lists of blocks and of the mempool for ten seconds, what never changes for years. A reader going by them thinks
 * the chain stopped, so the wallet must not.
 */
function kept(path: string): string {
  // As block-dn answers (Cloudflare's), its tip's filter included: the page must not go by it.
  if (path.startsWith("/cdn/")) return "public, max-age=14400";
  if (path === "/blocks/tip/height") return "public, max-age=14400";
  if (/^\/(blocks\/\d+|address\/.*\/txs\/mempool)$/.test(path)) return "public, max-age=10";
  return /^\/(block-height\/\d+|block\/[0-9a-f]{64}\/(raw|header)|tx\/[0-9a-f]{64}\/raw)$/.test(path) ? "public, max-age=157784630" : "no-store";
}

/** A Bitcoin CompactSize. */
function compactSize(n: number): Buffer {
  if (n < 0xfd) return Buffer.from([n]);
  const b = Buffer.alloc(3);
  b[0] = 0xfd;
  b.writeUInt16LE(n, 1);
  return b;
}

/** The BIP158 filter of the block at `height`, as Bitcoin Core's filter index has it. */
async function filterAt(height: number): Promise<Buffer> {
  const hash = await rpc<string>("getblockhash", [height]);
  const found = await rpc<{ filter: string }>("getblockfilter", [hash]);
  return Buffer.from(found.filter, "hex");
}

/** The block-dn server (block-dn.org) over the stack's Bitcoin Core: `/status`, `/filters/<start>` (up to 2,000 in a file) and `/filters/single/<height>`. */
async function blockDn(path: string, range: string | undefined): Promise<{ status: number; type: string; body: string | Buffer }> {
  const tip = await rpc<number>("getblockcount");
  let m: RegExpMatchArray | null;
  if (path === "/cdn/status") {
    blockDnAsked.status++;
    const said = { chain_name: "regtest", best_block_height: tip, best_filter_height: tip, entries_per_filter_file: 2000 };
    return { status: 200, type: "application/json", body: JSON.stringify(said) };
  }
  if ((m = path.match(/^\/cdn\/filters\/single\/(\d+)$/))) {
    blockDnAsked.singles++;
    if (Number(m[1]) > tip) return { status: 404, type: "text/plain", body: "not found" };
    return { status: 200, type: "application/octet-stream", body: await filterAt(Number(m[1])) };
  }
  if ((m = path.match(/^\/cdn\/filters\/(\d+)$/))) {
    blockDnAsked.files++;
    const start = Number(m[1]);
    const parts: Buffer[] = [];
    for (let height = start; height < start + 2000 && height <= tip; height++) {
      const filter = await filterAt(height);
      parts.push(compactSize(filter.length), filter);
    }
    return { status: 200, type: "application/octet-stream", body: Buffer.concat(parts) };
  }
  // `/headers/<start>` (100,000 headers of 80 bytes to a file), a range of it asked for: its blocks' headers, from Core.
  if ((m = path.match(/^\/cdn\/headers\/(\d+)$/))) {
    const start = Number(m[1]);
    const asked = range?.match(/^bytes=(\d+)-(\d+)$/);
    if (start % 100_000 !== 0 || !asked) return { status: 400, type: "text/plain", body: "a range of a file of headers" };
    blockDnAsked.ranges++;
    const [first, last] = [Number(asked[1]), Number(asked[2])];
    const parts: Buffer[] = [];
    for (let height = start + Math.floor(first / 80); height <= Math.min(tip, start + Math.floor(last / 80)); height++) {
      const hash = await rpc<string>("getblockhash", [height]);
      parts.push(Buffer.from(await rpc<string>("getblockheader", [hash, false]), "hex"));
    }
    return { status: 206, type: "application/octet-stream", body: Buffer.concat(parts) };
  }
  return { status: 404, type: "text/plain", body: "Not found" };
}

async function answer(method: string, path: string, body: string, range?: string): Promise<{ status: number; type: string; body: string | Buffer }> {
  const text = (value: string | number) => ({ status: 200, type: "text/plain", body: String(value) });
  if (path.startsWith("/cdn/")) return blockDn(path, range);
  if (method === "POST" && path === "/tx") {
    try {
      return text(await rpc<string>("sendrawtransaction", [body.trim()]));
    } catch (e) {
      return { status: 400, type: "text/plain", body: `sendrawtransaction RPC error: ${(e as Error).message}` };
    }
  }
  let m: RegExpMatchArray | null;
  if (path === "/blocks/tip/height") return text(await rpc<number>("getblockcount"));
  if ((m = path.match(/^\/blocks\/(\d+)$/))) {
    const tip = await rpc<number>("getblockcount");
    const listed = [];
    for (let height = Math.min(Number(m[1]), tip); height >= 0 && listed.length < 10; height--) {
      listed.push({ id: await rpc<string>("getblockhash", [height]), height });
    }
    return { status: 200, type: "application/json", body: JSON.stringify(listed) };
  }
  if ((m = path.match(/^\/block-height\/(\d+)$/))) return text(await rpc<string>("getblockhash", [Number(m[1])]));
  if ((m = path.match(/^\/block\/([0-9a-f]{64})\/raw$/))) {
    return { status: 200, type: "application/octet-stream", body: Buffer.from(await rpc<string>("getblock", [m[1], 0]), "hex") };
  }
  if ((m = path.match(/^\/block\/([0-9a-f]{64})\/header$/))) return text(await rpc<string>("getblockheader", [m[1], false]));
  if ((m = path.match(/^\/tx\/([0-9a-f]{64})\/raw$/))) {
    return { status: 200, type: "application/octet-stream", body: Buffer.from(await rpc<string>("getrawtransaction", [m[1], false]), "hex") };
  }
  // What a vault's driver asks on a stall or a forced close: a rate for each target, and whether a transaction is known.
  if (path === "/fee-estimates") return { status: 200, type: "application/json", body: JSON.stringify({ "1": 2, "6": 2, "144": 2 }) };
  if ((m = path.match(/^\/tx\/([0-9a-f]{64})$/))) {
    const known = await rpc("getmempoolentry", [m[1]]).then(
      () => true,
      () => rpc("getrawtransaction", [m![1], false]).then(() => true, () => false),
    );
    return known
      ? { status: 200, type: "application/json", body: JSON.stringify({ txid: m[1] }) }
      : { status: 404, type: "text/plain", body: "Transaction not found" };
  }
  if ((m = path.match(/^\/address\/([0-9a-z]+)\/txs\/mempool$/))) {
    const pool = await rpc<string[]>("getrawmempool");
    const paying: { txid: string }[] = [];
    for (const txid of pool) {
      const tx = await rpc<{ vout: { scriptPubKey: { address?: string } }[] }>("getrawtransaction", [txid, true]);
      if (tx.vout.some((o) => o.scriptPubKey.address === m![1])) paying.push({ txid });
    }
    return { status: 200, type: "application/json", body: JSON.stringify(paying) };
  }
  return { status: 404, type: "text/plain", body: "Not found" };
}

/** Serve the Esplora API at [`ESPLORA`] until the returned server is closed. */
export async function serveEsplora(): Promise<Server> {
  const server = createServer((request, response) => {
    if (request.method === "OPTIONS") {
      response.writeHead(204, CORS).end();
      return;
    }
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => {
      const path = new URL(request.url ?? "/", ESPLORA).pathname;
      if (path.startsWith("/redirected/")) {
        response.writeHead(302, { ...CORS, location: `${ESPLORA}/private/hit` }).end();
        return;
      }
      if (path === "/private/hit") {
        redirectFollowed.hits += 1;
        response.writeHead(200, { ...CORS, "content-type": "text/plain" }).end("private");
        return;
      }
      answer(request.method ?? "GET", path, Buffer.concat(chunks).toString(), request.headers.range)
        .then((a) => response.writeHead(a.status, { ...CORS, "content-type": a.type, "cache-control": kept(path) }).end(a.body))
        .catch((e: Error) => response.writeHead(500, CORS).end(String(e.message)));
    });
  });
  await new Promise<void>((resolve) => server.listen(38391, "127.0.0.1", resolve));
  return server;
}
