import type { Joint, P3, RobotConcept } from "./types";

/** The joints that move, in the order of the joint values in a track. */
export function movingJoints(c: RobotConcept): Joint[] {
  return c.joints.filter((j) => j.kind !== "fixed");
}

/** Joint limits for a slider. Wheels turn for ever, so they get one turn. */
export function sliderRange(j: Joint): [number, number] {
  const endless = j.upper - j.lower > 100;
  return endless ? [-Math.PI, Math.PI] : [j.lower, j.upper];
}

export interface LinkPose {
  xyz: P3;
  /** Row-major rotation, link frame to base frame. */
  r: number[];
}

/** Turn by `angle` about a unit `axis`, row-major. */
function turn(axis: P3, angle: number): number[] {
  const [x, y, z] = axis;
  const [s, c] = [Math.sin(angle), Math.cos(angle)];
  const t = 1 - c;
  return [
    t * x * x + c, t * x * y - s * z, t * x * z + s * y,
    t * x * y + s * z, t * y * y + c, t * y * z - s * x,
    t * x * z - s * y, t * y * z + s * x, t * z * z + c,
  ];
}

const apply = (r: number[], v: P3): P3 => [
  r[0] * v[0] + r[1] * v[1] + r[2] * v[2],
  r[3] * v[0] + r[4] * v[1] + r[5] * v[2],
  r[6] * v[0] + r[7] * v[1] + r[8] * v[2],
];

const times = (a: number[], b: number[]): number[] =>
  [0, 1, 2].flatMap((i) =>
    [0, 1, 2].map((j) => a[3 * i] * b[j] + a[3 * i + 1] * b[3 + j] + a[3 * i + 2] * b[6 + j]),
  );

/** Where every link is for joint values `q`, by link name, in the robot's own frame. */
export function linkPoses(c: RobotConcept, q: readonly number[]): Map<string, LinkPose> {
  const poses = new Map<string, LinkPose>();
  const first = c.links[0];
  if (!first) return poses;
  poses.set(first.name, { xyz: [0, 0, 0], r: [1, 0, 0, 0, 1, 0, 0, 0, 1] });
  let next = 0;
  for (const j of c.joints) {
    const value = j.kind === "fixed" ? 0 : (q[next++] ?? 0);
    const parent = poses.get(j.parent);
    if (!parent) continue;
    const slide = j.kind === "prismatic" ? value : 0;
    const at = j.origin.map((o, i) => o + slide * j.axis[i]) as P3;
    const off = apply(parent.r, at);
    poses.set(j.child, {
      xyz: parent.xyz.map((p, i) => p + off[i]) as P3,
      r: j.kind === "revolute" ? times(parent.r, turn(j.axis, value)) : parent.r,
    });
  }
  return poses;
}

/** A resting position in the middle of the joints' ranges, arm bent. */
export function restPose(c: RobotConcept): number[] {
  return movingJoints(c).map((j) => {
    const [lo, hi] = sliderRange(j);
    if (j.kind === "prismatic") return lo + (hi - lo) * (c.mobile ? 0 : 0.45);
    if (lo > 0) return Math.min(hi, 1.25);
    if (hi < 0) return Math.max(lo, -1.25);
    return j.name === "shoulder" ? -0.5 : 0;
  });
}
