import { Group, Mesh, MeshBasicMaterial, MeshStandardMaterial, RingGeometry } from "three";
import { kilos, metres, watts } from "../format";
import { linkPoses, movingJoints, restPose } from "../kinematics";
import type { RobotConcept } from "../types";
import { ConceptModel, personGeometry } from "./bodies";
import type { Label } from "./labels";
import { Mat } from "./mat";
import { PAINT as C } from "./palette";
import type { Stage } from "./stage";
import { Tape } from "./tape";

/** The made-to-measure robot alone on the mat, large, with joints that move. */
export class RobotStudio {
  readonly root = new Group();
  private readonly mat = new Mat();
  private readonly model: ConceptModel;
  private readonly shell = new MeshStandardMaterial({ vertexColors: true, transparent: true, opacity: 0.32, depthWrite: false, roughness: 0.4 });
  private readonly tape: Tape;
  private readonly labels: Label[] = [];
  private readonly motors: { label: Label; link: string }[] = [];
  private readonly trash: { dispose(): void }[] = [];
  private q: number[];

  constructor(
    private readonly stage: Stage,
    readonly concept: RobotConcept,
    dark: boolean,
  ) {
    this.mat.paint(dark ? "#0f3b30" : "#1f6d57", dark ? "#6fb899" : "#bfeeda", 1);
    this.mat.focus(4, [0, 0]);
    this.root.add(this.mat);
    this.model = new ConceptModel(concept, stage.materials.matte, this.shell);
    this.root.add(this.model);
    this.q = restPose(concept);
    this.trash.push(this.shell, this.model);

    const tall = concept.envelope_m[2];
    const person = new Mesh(personGeometry(), stage.materials.matte);
    person.castShadow = true;
    const beside = concept.mobile ? concept.envelope_m[1] / 2 + 0.7 : 1.15;
    person.position.set(concept.mobile ? -0.2 : -1.25, beside, 0);
    person.rotation.z = -Math.PI / 2;
    this.root.add(person);
    this.trash.push(person.geometry);
    this.say("A person, 1.77 m", [person.position.x, person.position.y, 1.8], 12);

    this.tape = new Tape(stage.materials.matte);
    this.root.add(this.tape);
    const [low, high] = concept.height_range_m;
    const [l, w] = concept.envelope_m;
    if (concept.mobile) {
      this.tape.set([[-l / 2, -w / 2 - 0.18, 0.01], [l / 2, -w / 2 - 0.18, 0.01]], 5);
      this.say(`${metres(l)} long, ${metres(w)} wide`, [0, -w / 2 - 0.42, 0], 40, "tw-size");
      this.say(`Lifts from ${metres(low)} to ${metres(high)}`, [l / 2, 0, tall], 38, "tw-size");
    } else {
      this.tape.set([[-0.42, -0.35, low], [-0.42, -0.35, high]], 6);
      this.say(`Works from ${metres(low)} to ${metres(high)}`, [-0.95, -0.35, low + (high - low) * 0.3], 40, "tw-size");
      const shoulder = concept.joints.find((j) => j.name === "lift")?.origin[0] ?? 0;
      const ring = new RingGeometry(concept.reach_m - 0.018, concept.reach_m + 0.018, 96);
      const paint = new MeshBasicMaterial({ color: C.tape, transparent: true, depthWrite: false, toneMapped: false });
      const reach = new Mesh(ring, paint);
      reach.position.set(shoulder, 0, 0.004);
      this.root.add(reach);
      this.trash.push(ring, paint);
      this.say(`Reaches ${metres(concept.reach_m)}`, [shoulder + concept.reach_m, 0, 0], 39, "tw-size");
    }
    this.say(`Weighs ${kilos(concept.total_mass_kg)}`, concept.mobile ? [-l / 2, -w / 2, 0.05] : [0.1, -0.5, 0], 30);
    this.say(
      `Safe from tipping ${Math.floor(concept.tip_over_factor)} times over`,
      concept.mobile ? [l / 2, w / 2, 0] : [-0.6, -1.2, 0],
      28,
    );
    // On a phone the plates would hide the robot. There the motors stand beside the sliders.
    for (const j of stage.width < 760 ? [] : movingJoints(concept)) {
      const label = this.say(`${watts(j.motor_w)} motor`, [0, 0, 0], 26);
      this.motors.push({ label, link: j.child });
    }
    stage.root.add(this.root);
    this.pose(this.q);
    const reach = concept.mobile ? Math.max(l, 1.2) * 0.75 : Math.max(1.1, concept.reach_m * 0.72);
    stage.light([-reach, -reach], [reach, reach], tall);
    const r = concept.reach_m;
    stage.look(
      concept.mobile
        ? { min: [-reach, -reach * 0.9, 0], max: [reach, beside, Math.max(tall, 1.5)], from: 32, down: 66, room: 1 }
        : { min: [-r * 0.75, -r * 0.95, 0], max: [r * 1.05, r * 0.7, tall * 0.85], from: 32, down: 66, room: 0.98 },
    );
  }

  get values(): readonly number[] {
    return this.q;
  }

  joint(i: number, value: number) {
    this.q[i] = value;
    this.pose(this.q);
  }

  private pose(q: readonly number[]) {
    this.model.pose(q);
    const poses = linkPoses(this.concept, q);
    for (const { label, link } of this.motors) {
      const p = poses.get(link);
      if (p) label.at = [p.xyz[0], p.xyz[1], p.xyz[2] + 0.06];
    }
    this.stage.shadows();
  }

  private say(text: string, at: [number, number, number], rank: number, kind = "tw-note"): Label {
    const el = document.createElement("div");
    el.className = kind;
    el.textContent = text;
    const label = this.stage.labels.add({ el, at, rank, lift: 8 });
    this.labels.push(label);
    return label;
  }

  dispose() {
    for (const l of this.labels) this.stage.labels.remove(l);
    this.tape.dispose();
    this.root.removeFromParent();
    for (const t of this.trash) t.dispose();
  }
}
