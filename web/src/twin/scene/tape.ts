import {
  CanvasTexture,
  Group,
  Mesh,
  MeshBasicMaterial,
  MeshStandardMaterial,
  PlaneGeometry,
  RepeatWrapping,
  SRGBColorSpace,
  Vector3,
} from "three";
import type { P3 } from "../types";
import { Kit } from "./kit";
import { PAINT as C } from "./palette";

/** One metre of a measuring tape. */
function tapeTexture(): CanvasTexture {
  const canvas = document.createElement("canvas");
  canvas.width = 1024;
  canvas.height = 128;
  const c = canvas.getContext("2d");
  if (c) {
    c.fillStyle = C.tape;
    c.fillRect(0, 0, 1024, 128);
    c.fillStyle = C.tapeInk;
    for (let i = 0; i < 20; i++) {
      const x = (i / 20) * 1024;
      const long = i === 0 ? 128 : i === 10 ? 74 : i % 2 === 0 ? 50 : 30;
      c.fillRect(x - (i === 0 ? 9 : 5), 0, i === 0 ? 18 : 10, long);
      if (i === 0) c.fillRect(1024 - 9, 0, 9, 128);
    }
  }
  const map = new CanvasTexture(canvas);
  map.colorSpace = SRGBColorSpace;
  map.wrapS = RepeatWrapping;
  map.anisotropy = 8;
  return map;
}

/**
 * A size, drawn as what it is: a measuring tape pulled out from one end to the other.
 * It shines through things that stand in the way.
 */
export class Tape extends Group {
  private readonly map = tapeTexture();
  private readonly solid = new MeshBasicMaterial({ map: this.map, side: 2, toneMapped: false });
  private readonly ghost = new MeshBasicMaterial({ map: this.map, side: 2, transparent: true, opacity: 0.4, depthTest: false, depthWrite: false });
  private readonly strip: Mesh<PlaneGeometry, MeshBasicMaterial>;
  private readonly through: Mesh<PlaneGeometry, MeshBasicMaterial>;
  private readonly box: Mesh;
  private readonly hook: Mesh;
  private a = new Vector3();
  private b = new Vector3();
  private wide = 0.1;

  constructor(paint: MeshStandardMaterial) {
    super();
    const flat = new PlaneGeometry(1, 1);
    flat.translate(0.5, 0, 0);
    this.strip = new Mesh(flat, this.solid);
    this.through = new Mesh(flat, this.ghost);
    this.through.renderOrder = 5;
    const k = new Kit();
    // The case of the tape, a rounded yellow block with a dark face.
    k.box(-0.42, 0, 0, 0.9, 0.62, 0.95, C.tape, 0.14);
    k.rod(-0.42, 0, 0.5, 0.3, 0.66, "y", C.tapeInk, 26);
    k.box(0.02, 0, 0, 0.12, 0.5, 0.2, C.tapeInk, 0.02);
    this.box = new Mesh(k.build(), paint);
    this.box.castShadow = true;
    const h = new Kit();
    h.box(0, 0, -0.1, 0.08, 1.4, 0.75, C.tapeInk, 0.02);
    this.hook = new Mesh(h.build(), paint);
    this.add(this.strip, this.through, this.box, this.hook);
    this.visible = false;
  }

  /** `scale` is about how large the model is, so that the tape is seen from afar. */
  set(line: [P3, P3], scale: number) {
    this.a.set(...line[0]);
    this.b.set(...line[1]);
    const length = this.a.distanceTo(this.b);
    this.wide = Math.min(Math.max(length * 0.05, scale * 0.009), scale * 0.022);
    this.visible = true;
    this.pull(1);
  }

  /** Pulls the tape out to a share of its length. */
  pull(k: number) {
    const dir = this.b.clone().sub(this.a);
    const length = Math.max(dir.length(), 1e-3);
    dir.divideScalar(length);
    const upright = Math.abs(dir.z) > 0.7;
    const flat = upright ? new Vector3(0.45, -0.9, 0).normalize() : new Vector3(0, 0, 1);
    const side = new Vector3().crossVectors(flat, dir).normalize();
    const out = Math.max(length * k, 0.001);
    for (const m of [this.strip, this.through]) {
      m.matrixAutoUpdate = false;
      m.matrix.makeBasis(dir.clone().multiplyScalar(out), side.clone().multiplyScalar(this.wide), flat);
      m.matrix.setPosition(this.a.clone().addScaledVector(flat, upright ? 0 : 0.02));
    }
    this.map.repeat.x = out;
    const size = this.wide * 1.55;
    const at = (m: Mesh, p: Vector3) => {
      m.matrixAutoUpdate = false;
      m.matrix.makeBasis(dir.clone().multiplyScalar(size), side.clone().multiplyScalar(size), flat.clone().multiplyScalar(size)).setPosition(p);
    };
    at(this.box, this.a);
    at(this.hook, this.a.clone().addScaledVector(dir, out));
  }

  middle(): P3 {
    const m = this.a.clone().add(this.b).multiplyScalar(0.5);
    return [m.x, m.y, m.z];
  }

  dispose() {
    this.removeFromParent();
    this.map.dispose();
    this.solid.dispose();
    this.ghost.dispose();
    for (const m of [this.strip, this.box, this.hook]) m.geometry.dispose();
  }
}
