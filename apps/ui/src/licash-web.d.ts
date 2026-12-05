declare module "*/licash_web.js" {
  export default function init(input?: unknown): Promise<unknown>;
  export function storage(): Promise<"opfs" | "memory">;
  export function state(): import("./types").HostState;
  export function call(method: string, args: Record<string, unknown>): Promise<unknown>;
  export function round(progress?: () => void): Promise<void>;
}
