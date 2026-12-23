import { BufferAttribute, BufferGeometry, Color, Matrix4, Vector3 } from "three";

type V = [number, number, number];

/**
 * Collects simple coloured solids into one geometry, so that a whole factory is a
 * handful of draw calls. Coordinates are the engine's: metres, z up. Edges get a small
 * chamfer that catches the light, which is what makes them look cut from board.
 */
export class Kit {
  private pos: number[] = [];
  private nor: number[] = [];
  private col: number[] = [];
  private m = new Matrix4();
  private readonly c = new Color();
  private readonly v = new Vector3();

  /** Everything after this is placed in this frame. */
  frame(m: Matrix4): this {
    this.m = m;
    return this;
  }

  at(x: number, y: number, z = 0, yaw = 0): this {
    this.m = new Matrix4().makeRotationZ(yaw).setPosition(x, y, z);
    return this;
  }

  get empty(): boolean {
    return this.pos.length === 0;
  }

  /** A flat convex face. `out` says which side is outside. */
  face(points: V[], out: V, color: string | number): this {
    this.c.set(color);
    const [a, b, c] = points;
    const u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    const w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    const n: V = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
    const len = Math.hypot(...n) || 1;
    const flip = n[0] * out[0] + n[1] * out[1] + n[2] * out[2] < 0;
    const s = (flip ? -1 : 1) / len;
    const normal: V = [n[0] * s, n[1] * s, n[2] * s];
    for (let i = 1; i < points.length - 1; i++) {
      this.vertex(points[0], normal);
      this.vertex(points[flip ? i + 1 : i], normal);
      this.vertex(points[flip ? i : i + 1], normal);
    }
    return this;
  }

  private vertex(p: V, n: V) {
    this.v.set(p[0], p[1], p[2]).applyMatrix4(this.m);
    this.pos.push(this.v.x, this.v.y, this.v.z);
    this.v.set(n[0], n[1], n[2]).transformDirection(this.m);
    this.nor.push(this.v.x, this.v.y, this.v.z);
    this.col.push(this.c.r, this.c.g, this.c.b);
  }

  /** A box standing on `z`, centred on x and y. */
  box(x: number, y: number, z: number, w: number, d: number, h: number, color: string | number, chamfer?: number): this {
    const [a, b, c] = [w / 2, d / 2, h / 2];
    const r = Math.min(chamfer ?? 0.018, a * 0.45, b * 0.45, c * 0.45);
    const o: V = [x, y, z + c];
    const half: V = [a, b, c];
    const p = (sx: number, sy: number, sz: number, flat: number): V => {
      const s = [sx, sy, sz];
      return [0, 1, 2].map((i) => o[i] + s[i] * (half[i] - (i === flat ? 0 : r))) as V;
    };
    const signs = [-1, 1];
    for (let axis = 0; axis < 3; axis++) {
      const [i, j] = [(axis + 1) % 3, (axis + 2) % 3];
      const corner = (s: number, si: number, sj: number, flat: number) => {
        const v = [0, 0, 0];
        v[axis] = s;
        v[i] = si;
        v[j] = sj;
        return p(v[0], v[1], v[2], flat);
      };
      for (const s of signs) {
        const out: V = [0, 0, 0];
        out[axis] = s;
        this.face([corner(s, -1, -1, axis), corner(s, 1, -1, axis), corner(s, 1, 1, axis), corner(s, -1, 1, axis)], out, color);
        if (r <= 0.0005) continue;
        for (const t of signs) {
          // The edge between this face and the next one, along the third axis.
          const edge: V = [0, 0, 0];
          edge[axis] = s;
          edge[i] = t;
          this.face([corner(s, t, -1, axis), corner(s, t, 1, axis), corner(s, t, 1, i), corner(s, t, -1, i)], edge, color);
        }
      }
    }
    if (r > 0.0005) {
      for (const sx of signs) for (const sy of signs) for (const sz of signs) {
        this.face([p(sx, sy, sz, 0), p(sx, sy, sz, 1), p(sx, sy, sz, 2)], [sx, sy, sz], color);
      }
    }
    return this;
  }

  /** A turned shape round the z axis from (radius, height) points, bottom to top. */
  lathe(x: number, y: number, z: number, profile: [number, number][], color: string | number, seg = 28): this {
    this.c.set(color);
    for (let k = 0; k < profile.length - 1; k++) {
      const [r0, z0] = profile[k];
      const [r1, z1] = profile[k + 1];
      const len = Math.hypot(r1 - r0, z1 - z0) || 1;
      const [nr, nz] = [(z1 - z0) / len, (r0 - r1) / len];
      for (let i = 0; i < seg; i++) {
        const a = (i / seg) * 2 * Math.PI;
        const b = ((i + 1) / seg) * 2 * Math.PI;
        const pt = (r: number, h: number, t: number): V => [x + r * Math.cos(t), y + r * Math.sin(t), z + h];
        const no = (t: number): V => [nr * Math.cos(t), nr * Math.sin(t), nz];
        if (r0 > 0) {
          this.vertex(pt(r0, z0, a), no(a));
          this.vertex(pt(r0, z0, b), no(b));
          this.vertex(pt(r1, z1, b), no(b));
        }
        if (r1 > 0) {
          this.vertex(pt(r0, z0, a), no(a));
          this.vertex(pt(r1, z1, b), no(b));
          this.vertex(pt(r1, z1, a), no(a));
        }
      }
    }
    return this;
  }

  /** An upright cylinder standing on `z`. */
  cyl(x: number, y: number, z: number, r: number, h: number, color: string | number, seg = 24): this {
    const c = Math.min(0.02, r * 0.2, h * 0.2);
    return this.lathe(x, y, z, [[0, 0], [r - c, 0], [r, c], [r, h - c], [r - c, h], [0, h]], color, seg);
  }

  /** A cylinder along x or y with its middle at (x, y, z). */
  rod(x: number, y: number, z: number, r: number, length: number, along: "x" | "y", color: string | number, seg = 16): this {
    const keep = this.m;
    const lie = along === "x" ? new Matrix4().makeRotationY(Math.PI / 2) : new Matrix4().makeRotationX(-Math.PI / 2);
    this.m = keep.clone().multiply(new Matrix4().makeTranslation(x, y, z)).multiply(lie);
    this.cyl(0, 0, -length / 2, r, length, color, seg);
    this.m = keep;
    return this;
  }

  /** A box between two points, for arms, legs and pipes. */
  beam(a: V, b: V, w: number, h: number, color: string | number): this {
    const keep = this.m;
    const from = new Vector3(...a);
    const dir = new Vector3(...b).sub(from);
    const len = dir.length();
    dir.normalize();
    const up = Math.abs(dir.z) > 0.99 ? new Vector3(1, 0, 0) : new Vector3(0, 0, 1);
    const side = new Vector3().crossVectors(up, dir).normalize();
    const top = new Vector3().crossVectors(dir, side);
    this.m = keep.clone().multiply(new Matrix4().makeBasis(dir, side, top).setPosition(from));
    this.box(len / 2, 0, -h / 2, len, w, h, color);
    this.m = keep;
    return this;
  }

  build(): BufferGeometry {
    const g = new BufferGeometry();
    g.setAttribute("position", new BufferAttribute(new Float32Array(this.pos), 3));
    g.setAttribute("normal", new BufferAttribute(new Float32Array(this.nor), 3));
    g.setAttribute("color", new BufferAttribute(new Float32Array(this.col), 3));
    return g;
  }
}
