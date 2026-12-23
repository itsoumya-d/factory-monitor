import { BufferAttribute, BufferGeometry, Color, Points, ShaderMaterial } from "three";
import type { P3, Rect } from "../types";

/**
 * The points the cameras measured. They sweep in camera by camera, and vanish from the
 * floor up as the solid model takes their place.
 */
export class Cloud {
  readonly points: Points<BufferGeometry, ShaderMaterial>;

  constructor(cloud: P3[], bounds: Rect, top: number, pixelRatio: number) {
    const slack = 0.35;
    // Points of the roof would hide everything, and strays outside the walls mean nothing.
    const keep = cloud.filter(
      ([x, y, z]) =>
        z > -0.12 && z < top * 0.9 &&
        x > bounds.min[0] - slack && x < bounds.max[0] + slack &&
        y > bounds.min[1] - slack && y < bounds.max[1] + slack,
    );
    const pos = new Float32Array(keep.length * 3);
    const order = new Float32Array(keep.length);
    keep.forEach((p, i) => {
      pos.set(p, i * 3);
      order[i] = i / keep.length;
    });
    const g = new BufferGeometry();
    g.setAttribute("position", new BufferAttribute(pos, 3));
    g.setAttribute("order", new BufferAttribute(order, 1));
    const size = Math.max(bounds.max[0] - bounds.min[0], bounds.max[1] - bounds.min[1]);
    this.points = new Points(
      g,
      new ShaderMaterial({
        transparent: true,
        depthWrite: false,
        uniforms: {
          shown: { value: 0 },
          solid: { value: -1 },
          top: { value: top },
          size: { value: size * 0.0052 * pixelRatio * 900 },
          low: { value: new Color("#8fe0c0") },
          high: { value: new Color("#ffffff") },
        },
        vertexShader: `
          attribute float order;
          uniform float shown, solid, top, size;
          uniform vec3 low, high;
          varying vec3 tint;
          varying float alpha;
          void main() {
            float age = shown - order;
            float fresh = 1.0 - smoothstep(0.0, 0.05, age);
            float gone = smoothstep(solid + 0.02, solid - 0.1 - top * 0.05, position.z);
            alpha = step(0.0, age) * (1.0 - gone);
            tint = mix(mix(low, high, clamp(position.z / top, 0.0, 1.0)), vec3(1.0), fresh);
            vec3 p = position + vec3(0.0, 0.0, fresh * top * 0.12);
            vec4 mv = modelViewMatrix * vec4(p, 1.0);
            gl_Position = projectionMatrix * mv;
            gl_PointSize = alpha > 0.0 ? clamp(size * (1.0 + fresh) / -mv.z, 1.5, 9.0) : 0.0;
          }`,
        fragmentShader: `
          varying vec3 tint;
          varying float alpha;
          void main() {
            float d = length(gl_PointCoord - 0.5);
            if (d > 0.5 || alpha <= 0.0) discard;
            gl_FragColor = vec4(tint, alpha * 0.92);
            #include <colorspace_fragment>
          }`,
      }),
    );
    this.points.frustumCulled = false;
  }

  /** Share of the points that have come in. */
  show(k: number) {
    this.points.material.uniforms.shown.value = k * 1.06;
  }

  /** Height up to which the model is solid. */
  solid(z: number) {
    this.points.material.uniforms.solid.value = z;
  }

  dispose() {
    this.points.removeFromParent();
    this.points.geometry.dispose();
    this.points.material.dispose();
  }
}
