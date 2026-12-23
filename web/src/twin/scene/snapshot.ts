import { AmbientLight, Color, DirectionalLight, Group, Mesh, MeshStandardMaterial, PerspectiveCamera, Scene, Vector3 } from "three";
import { DEMOS, layoutOf } from "../demos";
import { SAMPLE_RECT, SAMPLE_VIEW, type Sample, sampleOf } from "../sample";
import { Slab, WALL } from "./hall";
import { Kit } from "./kit";
import { drawStation, newKits } from "./machines";
import type { Stage } from "./stage";

const HIGH = 3.4;

/** Takes the made-up photo: the workshop at full size, as somebody on a ladder sees it. */
export function takeSample(stage: Stage): Sample | null {
  if (stage.lost) return null;
  const layout = layoutOf(DEMOS[0]);
  const { width, height, eye, target, across } = SAMPLE_VIEW;
  const [w, d] = layout.bounds.max;
  const scene = new Scene();
  scene.background = new Color("#8d9693");
  const root = new Group();
  root.rotation.x = -Math.PI / 2;
  scene.add(root);

  const kits = newKits();
  for (const s of layout.stations) drawStation(kits, s);
  kits.matte.at(0, 0);
  const wall = "#d9d8cf";
  const dado = "#7f978f";
  for (const [x, y, l, b] of [[w / 2, d + WALL / 2, w + 2 * WALL, WALL], [w / 2, -WALL / 2, w + 2 * WALL, WALL], [-WALL / 2, d / 2, WALL, d]]) {
    kits.matte.box(x, y, 0, l, b, HIGH, wall, 0);
    kits.matte.box(x, y, 0, l + (l < b ? 0.02 : 0), b + (l < b ? 0 : 0.02), 1.1, dado, 0);
  }
  const tape = new Kit();
  const { min, max } = SAMPLE_RECT;
  const t = 0.05;
  const [mx, my] = [(min[0] + max[0]) / 2, (min[1] + max[1]) / 2];
  // Its outer edge is what one measures and taps.
  for (const y of [min[1] + t / 2, max[1] - t / 2]) tape.box(mx, y, 0.001, max[0] - min[0], t, 0.003, "#f2c811", 0);
  for (const x of [min[0] + t / 2, max[0] - t / 2]) tape.box(x, my, 0.001, t, max[1] - min[1], 0.003, "#f2c811", 0);

  const slab = new Slab(layout, null);
  slab.mesh.material.color.set("#b9bcb4");
  const flat = new MeshStandardMaterial({ vertexColors: true, roughness: 0.9 });
  const meshes = [
    new Mesh(kits.matte.build(), stage.materials.matte),
    new Mesh(kits.metal.build(), stage.materials.metal),
    new Mesh(kits.glass.build(), stage.materials.glass),
    new Mesh(tape.build(), flat),
  ];
  for (const m of meshes) m.castShadow = m.receiveShadow = true;
  meshes[2].castShadow = false;
  root.add(slab.mesh, ...meshes);

  scene.add(new AmbientLight("#eef3f0", 1.7));
  const lamp = new DirectionalLight("#fff3dc", 2.5);
  lamp.position.set(7.5, 9, 1);
  lamp.target.position.set(5, 0, -4);
  lamp.castShadow = true;
  lamp.shadow.mapSize.setScalar(2048);
  lamp.shadow.normalBias = 0.02;
  Object.assign(lamp.shadow.camera, { left: -9, right: 9, top: 9, bottom: -9, near: 0.5, far: 22 });
  scene.add(lamp, lamp.target);

  const aspect = width / height;
  const up = (2 * Math.atan(Math.tan((across * Math.PI) / 360) / aspect) * 180) / Math.PI;
  const camera = new PerspectiveCamera(up, aspect, 0.05, 60);
  const world = ([x, y, z]: readonly number[]) => new Vector3(x, z, -y);
  camera.position.copy(world(eye));
  camera.lookAt(world(target));

  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const c = canvas.getContext("2d");
  stage.shoot(scene, camera, width, height, (from) => c?.drawImage(from, 0, 0));
  slab.dispose();
  for (const m of meshes) m.geometry.dispose();
  flat.dispose();
  lamp.dispose();
  if (!c) return null;
  develop(c, width, height);
  return sampleOf(canvas.toDataURL("image/jpeg", 0.88), layout);
}

/** Dark corners and grain, as from a phone, and a stamp that says what it is. */
function develop(c: CanvasRenderingContext2D, w: number, h: number) {
  const dark = c.createRadialGradient(w / 2, h / 2, h * 0.45, w / 2, h / 2, w * 0.68);
  dark.addColorStop(0, "rgba(20,24,22,0)");
  dark.addColorStop(1, "rgba(20,24,22,.3)");
  c.fillStyle = dark;
  c.fillRect(0, 0, w, h);
  const data = c.getImageData(0, 0, w, h);
  let s = 11;
  for (let i = 0; i < data.data.length; i += 4) {
    s = (s * 16807) % 2147483647;
    const n = (s / 2147483647 - 0.5) * 13;
    data.data[i] += n;
    data.data[i + 1] += n;
    data.data[i + 2] += n;
  }
  c.putImageData(data, 0, 0);
  c.font = "700 30px system-ui,sans-serif";
  const text = "Made-up photo";
  const wide = c.measureText(text).width;
  c.fillStyle = "rgba(9,36,29,.78)";
  c.fillRect(20, h - 68, wide + 32, 48);
  c.fillStyle = "#fff";
  c.textBaseline = "middle";
  c.fillText(text, 36, h - 43);
}
