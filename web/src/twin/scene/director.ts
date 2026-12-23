import type { App, AppState } from "../app";
import { findSize, isScale, openQuestions } from "../app";
import { Player } from "../player";
import { FactoryScene } from "./factory";
import { PAINT } from "./palette";
import { Stage } from "./stage";
import { RobotStudio } from "./studio";
import { ConceptModel, shapeOf } from "./bodies";
import { Mesh } from "three";
import type { Assignment, RobotConcept, RobotSpec } from "../types";

/** Keeps the scene in step with the app. */
export class Director {
  readonly stage: Stage;
  readonly factory: FactoryScene;
  studio: RobotStudio | null = null;
  private dark = false;
  private readonly off: (() => void)[] = [];
  private readonly pictures = new Map<string, string>();

  constructor(
    private readonly app: App,
    host: HTMLElement,
    labels: HTMLElement,
  ) {
    this.stage = new Stage(host, labels);
    this.factory = new FactoryScene(this.stage);
    this.factory.onPick = ({ id }) => {
      const s = app.store.getState();
      if (s.step === "sizes" && !s.busy) app.pickThing(id);
    };
    this.factory.onGap = (id) => app.look(id);
    this.factory.onJob = (job) => {
      const s = app.store.getState();
      if (s.step === "robots") app.pickJob(job);
    };
    this.off.push(app.store.subscribe((now, before) => this.follow(now, before)));
    this.off.push(this.stage.animate((dt) => void app.store.getState().player?.tick(dt)));
    this.theme(false);
    this.factory.greet();
    const s = app.store.getState();
    this.follow(s, { ...s, site: null, expect: null, step: "scan", player: null, setup: null, size: null, job: null, studio: null });
  }

  theme(dark: boolean) {
    this.dark = dark;
    this.factory.theme(dark);
  }

  private follow(s: AppState, was: AppState) {
    const f = this.factory;
    if (s.expect && s.expect !== was.expect) {
      f.waitFor(s.expect);
      f.theme(this.dark);
    }
    if (!s.site && !s.expect && (was.site || was.expect)) {
      f.greet();
      f.theme(this.dark);
    }
    const fresh = s.site !== null && s.site !== was.site;
    if (fresh && s.site) {
      const [now, old] = [s.site, was.site];
      // Programs alone don't change the hall.
      if (old?.layout !== now.layout) {
        const same = old && !s.arriving;
        const scaled = same && Math.abs(old.layout.bounds.max[0] - old.layout.bounds.min[0] - (now.layout.bounds.max[0] - now.layout.bounds.min[0])) > 0.02;
        void f
          .show(now, s.arriving ? { cloud: s.cloud ?? undefined } : scaled ? { from: old.layout } : { stay: !!same })
          .then(() => {
            this.app.arrived();
            this.sizes(this.app.store.getState());
          });
        f.theme(this.dark);
      }
    }
    if (s.step !== was.step && was.step === "sizes") {
      f.tape(null);
      f.gaps([]);
      f.select(null);
    }
    if (s.step === "sizes" && (s.size !== was.size || s.thing !== was.thing || s.step !== was.step)) this.sizes(s, s.site?.layout === was.site?.layout);

    if (s.studio !== was.studio) this.swap(s);
    const robots = s.step === "robots" || s.step === "run";
    if (s.site && s.setup && robots && (s.setup !== was.setup || was.step === "scan" || was.step === "sizes")) {
      f.showRobots(s.site, s.setup.run.cast);
      if (s.step === was.step || !s.job) f.home();
      if (s.job) f.focusJob(s.job, s.site);
    } else if (!robots && (was.step === "robots" || was.step === "run")) {
      f.hideRobots();
      f.home();
    } else if (robots && s.job !== was.job && s.site) {
      f.focusJob(s.job, s.site);
      if (!s.job) f.home();
    }
    if (s.step === "run" && s.setup && s.site && !s.player && (s.setup !== was.setup || s.step !== was.step)) this.play(s);
    if (s.step !== "run" && was.step === "run") f.quiet(false);
    // Another program or another robot: the old recording is worthless.
    if (s.step === "run" && s.player && s.setup && s.setup !== was.setup && s.player === was.player) {
      s.player.close();
      this.play(s);
    }
  }

  private sizes(s: AppState, fly = true) {
    if (s.step !== "sizes" || !s.site) return;
    const f = this.factory;
    f.select(s.thing);
    const m = findSize(s.site, s.size);
    f.tape(m, fly || !!s.thing);
    if (!m && fly) f.home();
    const asked = s.site.sizes_confirmed ? openQuestions(s).filter((q) => !isScale(q) && q.measurement_id !== s.size).slice(0, 7) : [];
    f.gaps(asked.flatMap((q) => findSize(s.site, q.measurement_id) ?? []));
  }

  private swap(s: AppState) {
    const concept = s.site?.proposal?.assignments.find((a) => a.job_id === s.studio)?.concept;
    if (this.studio) {
      this.studio.dispose();
      this.studio = null;
      this.factory.wake(true);
      if (!concept) {
        if (s.site) this.factory.relight();
        if (s.job && s.site) this.factory.focusJob(s.job, s.site);
        else this.factory.home();
      }
    }
    if (concept) {
      this.factory.wake(false);
      this.studio = new RobotStudio(this.stage, concept, this.dark);
    }
  }

  private play(s: AppState) {
    if (!s.site) return;
    const player = new Player(this.app.engine, this.factory, s.site.brief.shift_h);
    this.factory.quiet(true);
    this.factory.home();
    const start = () => {
      const state = player.store.getState();
      player.play();
      // A long shift is only worked out when the owner asks for it.
      if (state.msPerHour * player.hours < 25_000) void player.shift();
    };
    const wanted = () => this.app.store.getState().step === "run";
    if (s.player) {
      // Another program: the old screen stays until the new recording is there.
      void player.open().then(() => {
        if (!wanted()) return player.close();
        this.app.attach(player);
        start();
      });
      return;
    }
    // The store must not change while it is telling us about a change.
    queueMicrotask(() => {
      if (!wanted()) return;
      this.app.attach(player);
      void player.open().then(start);
    });
  }

  /** A picture of the robot for a job, bought or made to measure. */
  picture(a: Assignment, robots: RobotSpec[] | null, own: boolean): string | null {
    const spec = robots?.find((r) => r.id === a.chosen);
    const concept: RobotConcept | null = own || !spec ? a.concept : null;
    const key = concept?.id ?? spec?.id;
    if (!key || this.stage.lost) return null;
    const known = this.pictures.get(key);
    if (known) return known;
    const paint = this.stage.materials.matte;
    let url: string;
    if (concept) {
      const model = new ConceptModel(concept, paint);
      url = this.stage.picture(model, PAINT.mat);
      model.dispose();
    } else if (spec && /arm|scara|delta/.test(spec.class) && spec.class !== "mobile_manipulator") {
      const arm = this.factory.arm((spec.reach_mm ?? 1300) / 1000);
      url = this.stage.picture(arm, PAINT.mat);
      arm.dispose();
    } else if (spec) {
      const shape = shapeOf(spec, [(spec.footprint_l_mm ?? 800) / 1000, (spec.footprint_w_mm ?? 580) / 1000], (spec.height_mm ?? 300) / 1000);
      url = this.stage.picture(new Mesh(shape.geometry, paint), PAINT.mat);
      shape.geometry.dispose();
    } else return null;
    this.pictures.set(key, url);
    return url;
  }

  dispose() {
    for (const off of this.off) off();
    this.studio?.dispose();
    this.factory.dispose();
    this.stage.dispose();
  }
}
