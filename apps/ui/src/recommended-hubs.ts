// The hubs recommended to start with, a build's own choice: the env
// `LICASH_RECOMMENDED_HUBS` read as JSON when the view is built (build.ts)
// and carried in it. None by default: a first run then looks for hubs.
//
//   LICASH_RECOMMENDED_HUBS='{"mutinynet":[{"url":"https://hub.example.org","name":"example.org"}]}'

import type { Network } from "./types";

/** A hub shipped with the app, to start with: its address and the name shown. */
export interface Known {
  url: string;
  name: string;
}

export type Recommended = Partial<Record<Network, Known[]>>;

const NETWORKS: Network[] = ["bitcoin", "signet", "mutinynet", "regtest"];

/**
 * `text` (the env's value; empty or none is `{}`) as the hubs recommended by
 * network, or an Error saying what is wrong with it: a build with a malformed
 * value must fail, not ship none.
 */
export function parseRecommended(text: string | undefined): Recommended {
  if (!text?.trim()) return {};
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (e) {
    throw new Error(`LICASH_RECOMMENDED_HUBS is not JSON: ${(e as Error).message}`);
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new Error("LICASH_RECOMMENDED_HUBS must be an object of hubs by network");
  }
  const out: Recommended = {};
  for (const [network, hubs] of Object.entries(parsed)) {
    if (!NETWORKS.includes(network as Network)) {
      throw new Error(`LICASH_RECOMMENDED_HUBS: no network "${network}" (${NETWORKS.join(", ")})`);
    }
    if (!Array.isArray(hubs)) throw new Error(`LICASH_RECOMMENDED_HUBS: "${network}" must be a list of hubs`);
    out[network as Network] = hubs.map((hub: unknown, i) => {
      const { url, name } = (hub ?? {}) as Partial<Known>;
      if (typeof url !== "string" || !/^https?:\/\/[^\s/]+/.test(url)) {
        throw new Error(`LICASH_RECOMMENDED_HUBS: "${network}"[${i}] needs a "url" of http or https`);
      }
      if (typeof name !== "string" || !name.trim()) throw new Error(`LICASH_RECOMMENDED_HUBS: "${network}"[${i}] needs a "name"`);
      return { url, name: name.trim() };
    });
  }
  return out;
}

declare const __RECOMMENDED_HUBS__: Recommended;

/** What this build carries: none where it was not given any (a test, a build with the env unset). */
export const configured = (): Recommended => (typeof __RECOMMENDED_HUBS__ === "undefined" ? {} : __RECOMMENDED_HUBS__);
