// The web wallet's content security policy, read from licash-web-serve's
// source (the one place it is written), for the page built for GitHub
// Pages, which sets no response headers: the policy goes in a <meta> tag.

const server = new URL("../web/serve/src/main.rs", import.meta.url);

async function constant(name: string): Promise<string> {
  const source = await Bun.file(server).text();
  const found = new RegExp(`^const ${name}: &str = "([^"\\\\]*)";$`, "m").exec(source);
  if (found?.[1] === undefined) throw new Error(`apps/web/serve/src/main.rs: const ${name} not found. Update apps/ui/csp.ts.`);
  return found[1];
}

/** The policy licash-web-serve sends with no extra connect sources. */
export async function serverPolicy(): Promise<string> {
  return (await constant("CSP_START")) + (await constant("CONNECT")) + (await constant("CSP_END"));
}

/** The same policy for a meta tag, which browsers ignore frame-ancestors in. */
export async function pagesPolicy(): Promise<string> {
  const policy = await serverPolicy();
  const meta = policy.replace("; frame-ancestors 'none'", "");
  if (meta === policy) throw new Error("The server policy has no frame-ancestors directive to leave out.");
  return meta;
}

/** The index with the policy as its first tag after the character set. */
export function withPolicy(html: string, policy: string): string {
  const charset = '<meta charset="utf-8" />';
  if (!html.includes(charset) || policy.includes('"')) throw new Error("index.html no longer takes the policy meta tag.");
  return html.replace(charset, `${charset}\n    <meta http-equiv="Content-Security-Policy" content="${policy}" />`);
}
