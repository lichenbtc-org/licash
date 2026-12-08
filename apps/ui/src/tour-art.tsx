// The pictures of the tour, drawn as Android draws them (Drawings.kt
// `TourDrawing`), inline SVG with no images: gold bars are bitcoin, the user's
// plain, the hub's edged in teal; round tokens are ecash, lichen green the
// user's, teal those paid to her, dashed those beyond her vault (credit); a
// columned building is a hub, a vault company. Flat on dark, outlined on
// light, the same shapes in both, as the system's colors say. Drawn in a
// square of 720 units, each picture coming in part by part, as Android's does
// (900 ms, eased; none where motion is reduced).

import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";

interface Palette {
  gold: string;
  goldEdge: string;
  goldShine: string;
  hub: string;
  mine: string;
  body: string;
  bodyEdge: string;
  inside: string;
  insideEdge: string;
  door: string;
  dim: string;
  strong: string;
  shadow: string;
  ticket: string;
  feet: string;
  /** How thick the lines are, as a multiple. */
  line: number;
}

/** Flat, on the app's dark background. */
const DARK: Palette = {
  gold: "#F2C14E",
  goldEdge: "#C9972B",
  goldShine: "#FFE7A3",
  hub: "#6FB7A8",
  mine: "#A8E06C",
  body: "#181D20",
  bodyEdge: "#39423F",
  inside: "#0F1214",
  insideEdge: "#2A3230",
  door: "#20262A",
  dim: "#8A9590",
  strong: "#E7ECE9",
  shadow: "#14181B",
  ticket: "#181D20",
  feet: "#20262A",
  line: 1,
};

/** Outlined, on the app's cream background. */
const LIGHT: Palette = {
  gold: "#E0A93B",
  goldEdge: "#1E3D0E",
  goldShine: "#F6D88E",
  hub: "#2F7F70",
  mine: "#3F7D20",
  body: "#FFFFFF",
  bodyEdge: "#1E3D0E",
  inside: "#F1EEE7",
  insideEdge: "#C9C5BA",
  door: "#FFFFFF",
  dim: "#5E665F",
  strong: "#1E3D0E",
  shadow: "#EAE7DF",
  ticket: "#FFFFFF",
  feet: "#1E3D0E",
  line: 1.25,
};

const LOAF = "#C98A4B";
const CRUST = "#8A5A2B";

/** Whether the system is in its dark colors, as the style sheet reads it. */
function useDark(): boolean {
  const query = "(prefers-color-scheme: dark)";
  const [dark, setDark] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const media = matchMedia(query);
    const change = () => setDark(media.matches);
    media.addEventListener("change", change);
    change();
    return () => media.removeEventListener("change", change);
  }, []);
  return dark;
}

type Bar = "gold" | "hub";

/** Milliseconds a picture takes to come in (Drawings.kt `tween(900)`). */
const COMING_MS = 900;

/** Android's FastOutSlowInEasing, cubic-bezier(0.4, 0, 0.2, 1): `x` of the way in time, how far it has come. */
export function eased(x: number): number {
  if (x <= 0) return 0;
  if (x >= 1) return 1;
  const at = (t: number, a: number, b: number) => 3 * a * t * (1 - t) ** 2 + 3 * b * t * t * (1 - t) + t ** 3;
  let lo = 0;
  let hi = 1;
  for (let i = 0; i < 24; i++) {
    const mid = (lo + hi) / 2;
    if (at(mid, 0.4, 0.2) < x) lo = mid;
    else hi = mid;
  }
  return at((lo + hi) / 2, 0, 1);
}

/** How far the picture of `slide` has come in, 0 to 1: from the moment it is shown, once; whole at once where motion is reduced. */
function useComing(slide: number): number {
  const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
  const [t, setT] = useState(still ? 1 : 0);
  useEffect(() => {
    if (still) return void setT(1);
    const start = performance.now();
    let frame = 0;
    const tick = (now: number) => {
      const x = Math.min((now - start) / COMING_MS, 1);
      setT(eased(x));
      if (x < 1) frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [slide, still]);
  return t;
}

/** The slide `slide` (0 to 4) of the tour, drawn, coming in as it is shown. */
export function TourArt(props: { slide: number }) {
  const p = useDark() ? DARK : LIGHT;
  const t = useComing(props.slide);
  const w = (width: number) => width * p.line;
  const round = { "stroke-linecap": "round", "stroke-linejoin": "round" } as const;
  /** How far part `i` of `n` has come in: one after the other (Drawings.kt `part`). */
  const part = (i: number, n: number) => Math.min(Math.max(((t - i / (n + 1)) * (n + 1)) / 2, 0), 1);

  const line = (key: string, x1: number, y1: number, x2: number, y2: number, color: string, width: number, dash?: string, alpha = 1) => (
    <line key={key} x1={x1} y1={y1} x2={x2} y2={y2} stroke={color} stroke-width={w(width)} stroke-linecap="round" stroke-dasharray={dash} opacity={alpha} />
  );
  const rect = (key: string, x: number, y: number, width: number, height: number, r: number, fill: string, edge?: string, edgeWidth = 4) => (
    <rect key={key} x={x} y={y} width={width} height={height} rx={r} fill={fill} stroke={edge} stroke-width={edge ? w(edgeWidth) : undefined} {...round} />
  );
  const poly = (key: string, points: [number, number][], fill: string, edge?: string, edgeWidth = 6, alpha = 1) => (
    <polygon key={key} points={points.map(([x, y]) => `${x},${y}`).join(" ")} fill={fill} stroke={edge} stroke-width={edge ? w(edgeWidth) : undefined} opacity={alpha} {...round} />
  );

  /** A bar at (`x`, `y`), `s` times the size of a vault's; coming in, it drops a little into its place. */
  const bar = (key: string, x: number, y: number, kind: Bar, s = 1, alpha = 1) => {
    if (alpha <= 0) return null;
    const dy = (1 - alpha) * -24;
    const points: [number, number][] = [
      [x + 12 * s, y + dy],
      [x + 80 * s, y + dy],
      [x + 92 * s, y + 36 * s + dy],
      [x, y + 36 * s + dy],
    ];
    return (
      <g key={key}>
        {poly("shape", points, p.gold, kind === "gold" ? p.goldEdge : p.hub, kind === "gold" ? 4 : 7, alpha)}
        {line("shine", x + 22 * s, y + 10 * s + dy, x + 66 * s, y + 10 * s + dy, kind === "gold" ? p.goldShine : p.hub, 4, undefined, alpha)}
      </g>
    );
  };

  /** An ecash token: a coin with a ring and a dot; only outlined and dashed, beyond the vault. Dropping in as it comes. */
  const token = (key: string, cx: number, cyAt: number, color: string, dashed = false, alpha = 1, r = 30) => {
    if (alpha <= 0) return null;
    const cy = cyAt + (1 - alpha) * -16;
    return (
      <g key={key} opacity={alpha}>
        {dashed ? null : <circle cx={cx} cy={cy} r={r} fill={p.ticket} />}
        <circle cx={cx} cy={cy} r={r} fill="none" stroke={color} stroke-width={w(5)} stroke-dasharray={dashed ? "8 7" : undefined} {...round} />
        <circle cx={cx} cy={cy} r={r * 0.6} fill="none" stroke={color} stroke-width={w(3)} opacity={dashed ? 0.5 : 1} />
        {dashed ? null : <circle cx={cx} cy={cy} r={r * 0.2} fill={color} />}
      </g>
    );
  };

  /** An open vault, its six places filled from the bottom row up, one after the other. */
  const vault = (bars: Bar[]) => {
    const spots: [number, number][] = [[214, 446], [314, 446], [414, 446], [264, 398], [364, 398], [314, 350]];
    return (
      <g>
        <ellipse cx={370} cy={566} rx={250} ry={16} fill={p.shadow} />
        {rect("f1", 186, 540, 56, 22, 6, p.feet)}
        {rect("f2", 478, 540, 56, 22, 6, p.feet)}
        {rect("body", 150, 140, 420, 404, 36, p.body, p.bodyEdge, 6)}
        {rect("inside", 192, 182, 336, 320, 20, p.inside, p.insideEdge, 4)}
        {spots.slice(0, bars.length).map(([x, y], i) => bar(`bar${i}`, x, y, bars[i]!, 1, part(i, spots.length)))}
        {poly("door", [[570, 152], [644, 122], [644, 578], [570, 548]], p.door, p.bodyEdge, 6)}
        <ellipse cx={610} cy={350} rx={20} ry={46} fill="none" stroke={p.dim} stroke-width={w(6)} />
        {line("d1", 610, 304, 610, 396, p.dim, 6)}
        {line("d2", 592, 350, 628, 350, p.dim, 6)}
        {rect("h1", 562, 210, 14, 40, 5, p.bodyEdge)}
        {rect("h2", 562, 440, 14, 40, 5, p.bodyEdge)}
      </g>
    );
  };

  /** The user's key, under the vault. */
  const key = (alpha: number, cx = 268, cy = 634) =>
    alpha <= 0 ? null : (
      <g opacity={alpha}>
        <circle cx={cx} cy={cy} r={26} fill="none" stroke={p.mine} stroke-width={w(12)} />
        {line("k1", cx + 26, cy, cx + 176, cy, p.mine, 12)}
        {line("k2", cx + 136, cy, cx + 136, cy + 24, p.mine, 12)}
        {line("k3", cx + 168, cy, cx + 168, cy + 30, p.mine, 12)}
      </g>
    );

  /** An hourglass `sand` of the way run, its neck at (`cx`, `top` + 70). */
  const hourglass = (cx: number, top: number, sand: number) => {
    const wd = 46;
    const h = 70;
    const upper = 0.85 * (1 - 0.8 * sand);
    const lower = 0.85 * (0.15 + 0.85 * sand);
    return (
      <g>
        {poly("up", [[cx - wd * upper, top + h - h * upper], [cx + wd * upper, top + h - h * upper], [cx, top + h - 4]], p.gold)}
        {poly("low", [[cx - wd * lower, top + 2 * h - 4], [cx + wd * lower, top + 2 * h - 4], [cx, top + 2 * h - 4 - h * lower]], p.gold)}
        {sand < 1 ? line("stream", cx, top + h, cx, top + 2 * h - 6, p.gold, 3) : null}
        <polygon
          points={`${cx - wd},${top} ${cx + wd},${top} ${cx + 4},${top + h} ${cx + wd},${top + 2 * h} ${cx - wd},${top + 2 * h} ${cx - 4},${top + h}`}
          fill="none"
          stroke={p.strong}
          stroke-width={w(6)}
          {...round}
        />
        {line("cap1", cx - wd - 14, top, cx + wd + 14, top, p.strong, 10)}
        {line("cap2", cx - wd - 14, top + 2 * h, cx + wd + 14, top + 2 * h, p.strong, 10)}
      </g>
    );
  };

  /** A loaf of bread, its left at `x` and its top at `y`, on a board. */
  const loaf = (x: number, y: number) => (
    <g>
      {rect("board", x - 16, y + 124, 212, 18, 8, CRUST)}
      <path
        d={`M${x} ${y + 114} L${x} ${y + 62} A90 62 0 0 1 ${x + 180} ${y + 62} L${x + 180} ${y + 114} Q${x + 180} ${y + 124} ${x + 170} ${y + 124} L${x + 10} ${y + 124} Q${x} ${y + 124} ${x} ${y + 114} Z`}
        fill={LOAF}
        stroke={CRUST}
        stroke-width={w(6)}
        {...round}
      />
      {[50, 86, 122].map((cut) => {
        const dy = cut === 86 ? 22 : 34;
        return line(`cut${cut}`, x + cut, y + dy, x + cut + 16, y + dy + 36, CRUST, 6);
      })}
    </g>
  );

  /** A word under a symbol of the picture, centered on `cx`, its top at `y`. */
  const caption = (text: string, cx: number, y: number, alpha: number) =>
    alpha <= 0 ? null : (
      <text key={text} x={cx} y={y} dy="0.8em" text-anchor="middle" font-size={38} font-weight={600} fill={p.strong} opacity={alpha}>
        {text}
      </text>
    );

  const clamp = (x: number) => Math.min(Math.max(x, 0), 1);
  const fee = part(1, 3);
  const seen = part(2, 3);
  const open = part(0, 1);
  const fan: [number, number][] = [[150, 260], [236, 196], [322, 156], [410, 156], [496, 196], [580, 260], [270, 268], [360, 236], [450, 268]];
  const covered = part(5, 7);
  const beyond = part(6, 7);

  const pictures: ComponentChildren[] = [
    // Bitcoin is gold in a vault.
    vault(Array(6).fill("gold")),
    // A gold bar for a loaf: an hourglass between them, its sand run (slow), a sliver of the bar falling away (the fee), an eye over it all (public).
    <g>
      {bar("big", 24, 334, "gold", 2.4)}
      {hourglass(340, 290, part(0, 3))}
      {loaf(436, 300)}
      {line("fee", 140, 432, 140, 432 + 64 * fee, p.dim, 4, "4 8", fee)}
      {bar("sliver", 116, 500 + 30 * fee, "gold", 0.5, fee)}
      <g opacity={seen}>
        <path d="M270 160 Q340 96 410 160 Q340 224 270 160 Z" fill="none" stroke={p.strong} stroke-width={w(6)} {...round} />
        <circle cx={340} cy={160} r={17} fill={p.strong} />
      </g>
      {/* Each symbol named, so that the picture reads without the words beside it (Drawings.kt `caption`). */}
      {caption("Slow", 340, 452, part(0, 3))}
      {caption("Fee", 139, 572, fee)}
      {caption("Public", 340, 56, seen)}
    </g>,
    // A hub: a vault company's columned building, tokens fanning out of its roof.
    <g>
      <ellipse cx={360} cy={620} rx={200} ry={14} fill={p.shadow} />
      {rect("s1", 186, 584, 348, 24, 6, p.body, p.bodyEdge, 4)}
      {rect("s2", 206, 560, 308, 26, 6, p.body, p.bodyEdge, 4)}
      {[0, 1, 2, 3].map((i) => rect(`col${i}`, 232 + i * 76, 430, 32, 130, 6, p.body, p.bodyEdge, 4))}
      {rect("arch", 206, 404, 308, 28, 6, p.body, p.bodyEdge, 4)}
      {poly("roof", [[190, 404], [360, 318], [530, 404]], p.body, p.bodyEdge, 6)}
      <circle cx={360} cy={372} r={18} fill={p.gold} />
      {fan.map(([x, y], i) => token(`t${i}`, 360 + (x - 360) * open, 330 + (y - 330) * open, p.strong, false, Math.min(open * 3, 1)))}
    </g>,
    // The user's own vault: her gold in it, a token for each bar, and her key.
    <g>
      {vault(Array(3).fill("gold"))}
      {[570, 498, 426].map((y, i) => token(`m${y}`, 74, y, p.mine, false, part(3 + i, 6)))}
      {key(part(3, 5))}
    </g>,
    // What the vault protects, her gold and the hub's in it: tokens up to its balance; those beyond, not.
    <g>
      {vault([...Array<Bar>(3).fill("gold"), ...Array<Bar>(3).fill("hub")])}
      {Array.from({ length: 6 }, (_, i) => token(`c${i}`, 76 + i * 82, 640, p.mine, false, clamp(covered * 6 - i)))}
      {line("edge", 560, 592, 560, 688, p.dim, 4, "4 8", beyond)}
      {[6, 7].map((i) => token(`b${i}`, 76 + i * 82 + 12, 640, p.dim, true, beyond))}
    </g>,
  ];
  return (
    <svg class="tour-art" viewBox="0 0 720 720" role="img" aria-hidden="true" data-testid="tour-art" data-slide={props.slide} data-playing={String(t < 1)}>
      {pictures[props.slide] ?? pictures[0]}
    </svg>
  );
}
