import { DoubleSide, MeshStandardMaterial, type Plane, type Texture } from "three";

/** The few materials that everything shares. */
export class Materials {
  readonly matte = new MeshStandardMaterial({ vertexColors: true, roughness: 0.78, metalness: 0 });
  readonly metal = new MeshStandardMaterial({ vertexColors: true, roughness: 0.34, metalness: 0.55 });
  readonly glass = new MeshStandardMaterial({
    vertexColors: true,
    roughness: 0.08,
    metalness: 0,
    transparent: true,
    opacity: 0.34,
    depthWrite: false,
    side: DoubleSide,
  });

  all() {
    return [this.matte, this.metal, this.glass];
  }

  light(env: Texture) {
    for (const m of this.all()) m.envMap = env;
    this.matte.envMapIntensity = 0.3;
    this.metal.envMapIntensity = 0.62;
    this.glass.envMapIntensity = 0.8;
  }

  dispose() {
    for (const m of this.all()) m.dispose();
  }
}

/** The same materials, cut off above a plane while the model grows. */
export function clipped(m: Materials, plane: Plane): Materials {
  const out = new Materials();
  for (const [i, own] of out.all().entries()) {
    own.copy(m.all()[i]);
    own.clippingPlanes = [plane];
    own.clipShadows = true;
  }
  return out;
}
