import {
  CanvasTexture,
  Color,
  Group,
  Mesh,
  MeshBasicMaterial,
  PlaneGeometry,
  ShaderMaterial,
  SRGBColorSpace,
  UniformsLib,
  UniformsUtils,
  Vector3,
} from "three";

/**
 * The cutting mat under the model, with a line for every metre. It never changes size,
 * so when the owner's tape shrinks the model, the lines show it.
 */
export class Mat extends Group {
  private readonly top: Mesh<PlaneGeometry, ShaderMaterial>;
  private ruler: Group | null = null;
  private lineColor = "#9ed8bd";

  constructor() {
    super();
    const material = new ShaderMaterial({
      fog: true,
      lights: true,
      uniforms: UniformsUtils.merge([
        UniformsLib.fog,
        UniformsLib.lights,
        { ground: { value: new Color() }, line: { value: new Color() }, unit: { value: 1 }, focus: { value: new Vector3(10, 10, 20) } },
      ]),
      vertexShader: `
        #include <common>
        #include <fog_pars_vertex>
        #include <shadowmap_pars_vertex>
        varying vec2 at;
        void main() {
          at = position.xy;
          #include <beginnormal_vertex>
          #include <defaultnormal_vertex>
          #include <begin_vertex>
          #include <project_vertex>
          #include <worldpos_vertex>
          #include <shadowmap_vertex>
          #include <fog_vertex>
        }`,
      fragmentShader: `
        #include <common>
        #include <packing>
        #include <fog_pars_fragment>
        #include <bsdfs>
        #include <lights_pars_begin>
        #include <shadowmap_pars_fragment>
        #include <shadowmask_pars_fragment>
        uniform vec3 ground;
        uniform vec3 line;
        uniform float unit;
        uniform vec3 focus;
        varying vec2 at;
        float grid(vec2 p, float every, float wide) {
          vec2 q = p / every;
          vec2 w = fwidth(q);
          vec2 d = abs(fract(q - 0.5) - 0.5);
          vec2 half_ = max(vec2(wide / every) * 0.5, w * 0.6);
          vec2 g = 1.0 - smoothstep(half_ - w * 0.5, half_ + w * 0.5, d);
          // Lines closer than a few pixels would only flicker.
          float fade = 1.0 - smoothstep(0.05, 0.16, max(w.x, w.y));
          return max(g.x, g.y) * fade;
        }
        void main() {
          float a = grid(at, unit, 0.012 * unit) * 0.2;
          a = max(a, grid(at, 5.0 * unit, 0.03 * unit) * 0.42);
          a = max(a, grid(at, 0.1 * unit, 0.004 * unit) * 0.07);
          vec3 c = mix(ground, line, a);
          c *= 1.0 - 0.34 * smoothstep(focus.z * 0.55, focus.z * 2.4, distance(at, focus.xy));
          c *= mix(0.62, 1.0, getShadowMask());
          gl_FragColor = vec4(c, 1.0);
          #include <colorspace_fragment>
          #include <fog_fragment>
        }`,
    });
    this.top = new Mesh(new PlaneGeometry(900, 900), material);
    this.top.position.z = -0.12;
    this.top.receiveShadow = true;
    this.add(this.top);
  }

  paint(ground: string, line: string, unit = 1) {
    const u = this.top.material.uniforms;
    u.ground.value.set(ground);
    u.line.value.set(line);
    u.unit.value = unit;
    this.lineColor = line;
  }

  /** The mat gets darker away from the model, which keeps the eye on it. */
  focus(size: number, middle?: [number, number]) {
    const f = this.top.material.uniforms.focus.value as Vector3;
    f.z = size;
    if (middle) f.set(middle[0], middle[1], size);
  }

  /** Prints a ruler along the two near sides, from the corner at 0, 0. */
  rule(length: number, width: number, big: boolean) {
    if (this.ruler) this.drop(this.ruler);
    const g = (this.ruler = new Group());
    const wide = Math.min(Math.max(Math.max(length, width) * 0.045, 0.55), 2.2);
    const every = big ? 5 : length > 14 ? 2 : 1;
    const [l, w] = [Math.ceil(length), Math.ceil(width)];
    const off = wide * 0.7;
    const south = this.strip(l, wide, every, false);
    south.position.set(l / 2, -off - wide / 2, -0.115);
    const west = this.strip(w, wide, every, true);
    west.rotation.z = Math.PI / 2;
    west.position.set(-off - wide / 2, w / 2, -0.115);
    g.add(south, west);
    this.add(g);
  }

  private strip(length: number, wide: number, every: number, flip: boolean) {
    const px = Math.min(110 / wide, 4000 / (length + 2 * wide));
    const pad = wide;
    const canvas = document.createElement("canvas");
    canvas.width = Math.round((length + 2 * pad) * px);
    canvas.height = Math.round(wide * px);
    const c = canvas.getContext("2d");
    if (c) {
      c.fillStyle = c.strokeStyle = "#fff";
      const h = canvas.height;
      const y = (v: number) => (flip ? h - v : v);
      for (let i = 0; i <= length * (every > 1 ? 1 : 10); i++) {
        const m = every > 1 ? i : i / 10;
        const major = Math.abs(m % every) < 1e-6 || Math.abs((m % every) - every) < 1e-6;
        const mid = every === 1 && Math.abs(m % 0.5) < 1e-6;
        c.globalAlpha = major ? 0.95 : 0.6;
        c.lineWidth = major ? Math.max(2, 0.028 * wide * px) : Math.max(1, 0.012 * wide * px);
        c.beginPath();
        c.moveTo((pad + m) * px, y(0));
        c.lineTo((pad + m) * px, y(h * (major ? 0.36 : mid ? 0.26 : 0.16)));
        c.stroke();
        if (!major) continue;
        c.globalAlpha = 0.95;
        c.font = `600 ${Math.round(h * 0.5)}px "Barlow Condensed", "Arial Narrow", sans-serif`;
        c.textAlign = "center";
        c.textBaseline = "middle";
        c.fillText(m === length ? `${m} m` : String(m), (pad + m) * px, y(h * 0.68));
      }
    }
    const map = new CanvasTexture(canvas);
    map.colorSpace = SRGBColorSpace;
    map.anisotropy = 8;
    const material = new MeshBasicMaterial({ map, color: this.lineColor, transparent: true, depthWrite: false, opacity: 0.9, polygonOffset: true, polygonOffsetFactor: -4, polygonOffsetUnits: -4 });
    return new Mesh(new PlaneGeometry(length + 2 * pad, wide), material);
  }

  private drop(g: Group) {
    g.removeFromParent();
    for (const m of g.children as Mesh<PlaneGeometry, MeshBasicMaterial>[]) {
      m.geometry.dispose();
      m.material.map?.dispose();
      m.material.dispose();
    }
  }
}
