// The stack's open bridge, for the browser: a bridge's API does not yet
// answer pages of other origins (its router lacks `licash_serve::for_browsers`,
// which hubs and swap providers have), so a page cannot ask it anything. This
// forwards each request to the bridge and adds what a browser asks the
// answer to say, as a bridge for browsers would.

import { createServer, type Server } from "node:http";

/** The bridge as the stack publishes it, and where the page is to ask it. */
export const BRIDGE = "http://127.0.0.1:38341";
export const BRIDGE_FOR_BROWSERS = "http://127.0.0.1:38392";

const CORS = {
  "access-control-allow-origin": "*",
  "access-control-allow-methods": "GET, POST, OPTIONS",
  "access-control-allow-headers": "Content-Type",
};

/** Serve the bridge at [`BRIDGE_FOR_BROWSERS`] until the returned server is closed. */
export async function serveBridge(): Promise<Server> {
  const server = createServer(async (request, response) => {
    if (request.method === "OPTIONS") {
      response.writeHead(204, CORS).end();
      return;
    }
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(chunk as Buffer);
    try {
      const answer = await fetch(`${BRIDGE}${request.url}`, {
        method: request.method,
        headers: { "content-type": request.headers["content-type"] ?? "application/json" },
        body: request.method === "GET" ? undefined : Buffer.concat(chunks),
      });
      response.writeHead(answer.status, { ...CORS, "content-type": answer.headers.get("content-type") ?? "application/json" });
      response.end(Buffer.from(await answer.arrayBuffer()));
    } catch (e) {
      response.writeHead(502, CORS).end(String(e));
    }
  });
  await new Promise<void>((resolve) => server.listen(38392, "127.0.0.1", resolve));
  return server;
}
