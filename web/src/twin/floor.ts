import type { LayoutView, Obb, P2, Route } from "./types";

/** Nearest point on the outline of a turned rectangle, and how far it is. */
function nearest(o: Obb, p: P2): { d: number; at: P2 } {
  const [s, c] = [Math.sin(o.yaw), Math.cos(o.yaw)];
  const [dx, dy] = [p[0] - o.center[0], p[1] - o.center[1]];
  const u = Math.min(Math.max(c * dx + s * dy, -o.half[0]), o.half[0]);
  const v = Math.min(Math.max(c * dy - s * dx, -o.half[1]), o.half[1]);
  const at: P2 = [o.center[0] + c * u - s * v, o.center[1] + s * u + c * v];
  return { d: Math.hypot(p[0] - at[0], p[1] - at[1]), at };
}

export interface Squeeze {
  at: P2;
  /** Direction across the way, unit length. */
  across: P2;
  width_m: number;
}

/**
 * Where a way is narrowest. The engine sends the width, not the place, so the place is
 * looked up on the map. The first and last leg don't count: there the robot pulls in.
 */
export function squeeze(route: Route, l: LayoutView): Squeeze | null {
  const p = route.points;
  if (p.length < 3) return null;
  const { min, max } = l.bounds;
  let best: { d: number; at: P2; to: P2 } | null = null;
  for (let i = 1; i < p.length - 2 || i === 1; i++) {
    const [a, b] = [p[i], p[Math.min(i + 1, p.length - 1)]];
    const n = Math.max(1, Math.ceil(Math.hypot(b[0] - a[0], b[1] - a[1]) / 0.1));
    for (let k = 0; k <= n; k++) {
      const q: P2 = [a[0] + ((b[0] - a[0]) * k) / n, a[1] + ((b[1] - a[1]) * k) / n];
      const walls: { d: number; at: P2 }[] = [
        { d: q[0] - min[0], at: [min[0], q[1]] },
        { d: max[0] - q[0], at: [max[0], q[1]] },
        { d: q[1] - min[1], at: [q[0], min[1]] },
        { d: max[1] - q[1], at: [q[0], max[1]] },
      ];
      for (const s of l.stations) if (s.kind !== "pallet_spot") walls.push(nearest(s.footprint, q));
      for (const w of walls) if (w.d > 0.02 && (!best || w.d < best.d)) best = { d: w.d, at: q, to: w.at };
    }
    if (p.length === 3) break;
  }
  if (!best) return null;
  const across: P2 = [(best.to[0] - best.at[0]) / best.d, (best.to[1] - best.at[1]) / best.d];
  return { at: best.at, across, width_m: route.min_width_m };
}

/** Rounds off the corners of a way, keeping both ends. */
export function rounded(points: P2[], r: number): P2[] {
  if (points.length < 3) return points;
  const out: P2[] = [points[0]];
  for (let i = 1; i < points.length - 1; i++) {
    const [a, b, c] = [points[i - 1], points[i], points[i + 1]];
    const [la, lc] = [Math.hypot(a[0] - b[0], a[1] - b[1]), Math.hypot(c[0] - b[0], c[1] - b[1])];
    if (la < 1e-6 || lc < 1e-6) continue;
    const t = Math.min(r, la / 2, lc / 2);
    const from: P2 = [b[0] + ((a[0] - b[0]) * t) / la, b[1] + ((a[1] - b[1]) * t) / la];
    const to: P2 = [b[0] + ((c[0] - b[0]) * t) / lc, b[1] + ((c[1] - b[1]) * t) / lc];
    for (let k = 0; k <= 6; k++) {
      const s = k / 6;
      const u = 1 - s;
      out.push([u * u * from[0] + 2 * u * s * b[0] + s * s * to[0], u * u * from[1] + 2 * u * s * b[1] + s * s * to[1]]);
    }
  }
  out.push(points[points.length - 1]);
  return out;
}
