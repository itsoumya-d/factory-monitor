use std::collections::BTreeMap;
use std::fmt;

use robot_planner::catalogue::catalogue;
use robot_planner::demo::brief_for;
use robot_planner::fit::lane_need;
use robot_planner::types::{JobKind, Load, Proposal, RobotSpec, SiteBrief};
use robot_planner::{propose, urdf};
use robot_programs::author::{
    AuthorError, AuthorOutcome, Prefer, author_loop, template_plan, template_plans,
};
use robot_programs::sim::{SimOptions, simulate};
use robot_programs::types::{Finding, Plan};
use robot_programs::{World, author::PlanAuthor, briefing, emit, json::plan_from_json};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use site_scan::extract::{ScanOptions, reconstruct};
use site_scan::marks::PhotoScan;
use site_scan::scene::{self, NoiseModel, Scene};
use site_scan::session::{Answer, ConfirmedLayout, ScanSession};

use crate::view;

/// What the made-up depth cameras of a demo get wrong: noise, holes, and everything
/// 13 % too large, which is what the owner's tape has to put right.
const DEMO_NOISE: NoiseModel = NoiseModel {
    rel_sigma: 0.015,
    scale_bias: 1.13,
    hole_rate: 0.03,
    seed: 7,
};
/// How far off the scale of a depth scan may be before anyone checks it, relative.
const SCALE_SIGMA: f64 = 0.15;
/// Points of the demo scan handed to the viewer.
const CLOUD_POINTS: usize = 24_000;
/// Longest simulated time in one call, hours.
const MAX_HOURS: f64 = 24.0;
/// Longest recorded track in one call, seconds.
const MAX_TRACK_S: f64 = 3600.0;

/// Plain words for the person who has to do something about it.
#[derive(Debug, Clone, PartialEq)]
pub enum TwinError {
    /// Nothing has been scanned yet.
    NoSite,
    /// The owner still has to do these things before robots may be planned.
    NotConfirmed(Vec<String>),
    /// What was sent does not make sense, with the reason.
    Refused(String),
}

impl fmt::Display for TwinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSite => write!(f, "There is no scan yet. Start with a demo or with photos."),
            Self::NotConfirmed(todo) => {
                write!(f, "The sizes are not confirmed yet. {}", todo.join(" "))
            }
            Self::Refused(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for TwinError {}

fn refuse(e: impl fmt::Display) -> TwinError {
    TwinError::Refused(e.to_string())
}

/// Everything known about one site. It can be stored as JSON and picked up later.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Twin {
    session: ScanSession,
    brief: SiteBrief,
    /// True sizes of a made-up site, standing in for the owner's tape.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    demo_tape: BTreeMap<String, f64>,
    /// Programs that passed the checks and a simulated shift, one per job.
    #[serde(default)]
    programs: Vec<Plan>,
    /// Worked out again when needed, never stored.
    #[serde(skip)]
    planned: Option<Planned>,
}

#[derive(Debug, Clone)]
struct Planned {
    layout: ConfirmedLayout,
    proposal: Proposal,
    robots: Vec<RobotSpec>,
}

impl Twin {
    /// Scans a made-up factory with made-up depth cameras, and returns points of the
    /// scan for show: x, y, z in the scan's own, uncorrected size.
    pub fn demo(name: &str) -> Result<(Self, Vec<[f32; 3]>), TwinError> {
        let unknown = || refuse(format!("There is no demo called {name:?}."));
        let made_up = scene::preset(name).ok_or_else(unknown)?;
        let brief = brief_for(name).ok_or_else(unknown)?;
        let views: Vec<_> = made_up
            .cameras
            .iter()
            .map(|c| scene::render_depth(&made_up, c, &DEMO_NOISE))
            .collect();
        let options = ScanOptions {
            site: made_up.name.clone(),
            ..ScanOptions::default()
        };
        let mut layout = reconstruct(&views, &options).map_err(refuse)?;
        scene::apply_labels(&mut layout, &made_up);
        let cloud = cloud(&views);
        let twin = Self {
            session: ScanSession::new(layout, SCALE_SIGMA),
            brief,
            demo_tape: true_sizes(&made_up),
            programs: Vec::new(),
            planned: None,
        };
        Ok((twin, cloud))
    }

    /// Starts from photos the owner has marked. The jobs come later, see
    /// [`Self::set_brief`].
    pub fn from_photos(scan: &PhotoScan) -> Result<Self, TwinError> {
        let read = scan.read().map_err(refuse)?;
        Ok(Self {
            session: read.session(),
            brief: SiteBrief {
                site: scan.site.clone(),
                shift_h: 8.0,
                shifts_per_day: 1.0,
                people_share_aisles: true,
                floor_slope_pct: 0.0,
                access_points: Vec::new(),
                jobs: Vec::new(),
            },
            demo_tape: BTreeMap::new(),
            programs: Vec::new(),
            planned: None,
        })
    }

    /// Says what work is done on the site.
    pub fn set_brief(&mut self, brief: SiteBrief) -> Result<(), TwinError> {
        check_brief(&brief, &self.session)?;
        self.brief = brief;
        self.forget_plans();
        Ok(())
    }

    pub fn answer(&mut self, id: &str, answer: Answer) -> Result<(), TwinError> {
        self.session.answer(id, answer).map_err(refuse)?;
        self.forget_plans();
        Ok(())
    }

    /// Programs are checked against the sizes and the jobs, so a change to either
    /// makes them worthless.
    fn forget_plans(&mut self) {
        self.planned = None;
        self.programs.clear();
    }

    /// Widths at which a robot's answer changes from yes to no, for this site's loads.
    fn robot_limits(&self) -> Result<Vec<f64>, TwinError> {
        let robots = catalogue().map_err(refuse)?;
        let mut limits: Vec<f64> = Vec::new();
        for job in &self.brief.jobs {
            if let JobKind::Move { load, .. } = &job.kind {
                for need in robots
                    .iter()
                    .filter_map(|r| lane_need(r, load, self.brief.people_share_aisles))
                {
                    limits.push(need.open_m);
                    limits.extend(need.slow_m);
                }
            }
        }
        limits.sort_by(f64::total_cmp);
        limits.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        Ok(limits)
    }

    fn planned(&mut self) -> Result<&Planned, TwinError> {
        if self.planned.is_none() {
            let layout = self.session.finalise().map_err(|blockers| {
                TwinError::NotConfirmed(blockers.iter().map(ToString::to_string).collect())
            })?;
            if self.brief.jobs.is_empty() {
                return Err(refuse(
                    "Say what work is done here first: at least one job, such as carrying boxes from one machine to another.",
                ));
            }
            let robots = catalogue().map_err(refuse)?;
            self.planned = Some(Planned {
                proposal: propose(&layout, &self.brief, &robots),
                layout,
                robots,
            });
        }
        self.planned.as_ref().ok_or(TwinError::NoSite)
    }

    fn with_world<T>(
        &mut self,
        f: impl FnOnce(&World, &[Plan]) -> Result<T, TwinError>,
    ) -> Result<T, TwinError> {
        self.planned()?;
        let p = self.planned.as_ref().ok_or(TwinError::NoSite)?;
        let world = World::new(&p.layout, &self.brief, &p.proposal, &p.robots);
        f(&world, &self.programs)
    }

    /// The state of the site for a screen.
    pub fn state(&mut self) -> Result<Value, TwinError> {
        // Not being confirmed yet is a normal state here, not an error.
        let ready = self.planned().map(|_| ()).err();
        let limits = self.robot_limits()?;
        let blockers: Vec<String> = match &ready {
            None => Vec::new(),
            Some(TwinError::NotConfirmed(todo)) => todo.clone(),
            Some(other) => vec![other.to_string()],
        };
        let sizes_ok = !matches!(ready, Some(TwinError::NotConfirmed(_)));
        Ok(json!({
            "site": self.brief.site,
            "layout": view::layout(&self.session.layout()),
            "measurements": self.session.measurements(),
            "questions": self.session.questions(&limits),
            "blockers": blockers,
            "sizes_confirmed": sizes_ok,
            "typical_miss": self.session.holdout_error(),
            "demo_tape": self.demo_tape,
            "brief": self.brief,
            "proposal": self.planned.as_ref().map(|p| &p.proposal),
            "robots": self.planned.as_ref().map(|p| &p.robots),
            "programs": self.programs,
        }))
    }

    /// Runs one program through the checks and a simulated shift beside the programs
    /// of the other jobs. It is kept only if it passes.
    pub fn try_program(
        &mut self,
        mut plan: Plan,
        hours: Option<f64>,
    ) -> Result<AuthorOutcome, TwinError> {
        // Ids like this one mark the standard programs. A copy that somebody changed
        // is theirs.
        if plan.id.ends_with("-template") {
            plan.id = format!("{}-own", plan.job_id);
        }
        let outcome = self.with_world(|world, kept| {
            let job = plan.job_id.clone();
            let mut options = SimOptions::for_world(world);
            options.hours = hours.map_or(options.hours, within_a_day);
            options.track_s = [0.0, 0.0];
            let beside = beside(world, kept);
            Ok(author_loop(
                &mut Once(Some(plan)),
                world,
                &job,
                &beside,
                &options,
                1,
            ))
        })?;
        if let (true, Some(plan)) = (outcome.accepted, &outcome.plan) {
            self.programs.retain(|p| p.job_id != plan.job_id);
            self.programs.push(plan.clone());
        }
        Ok(outcome)
    }

    /// Plays all programs together and records the tracks for the viewer.
    fn play(&mut self, hours: f64, seed: u64, track_s: [f64; 2]) -> Result<Value, TwinError> {
        self.with_world(|world, kept| {
            let options = SimOptions {
                hours: within_a_day(hours),
                seed,
                track_s: [
                    track_s[0].max(0.0),
                    track_s[1].min(track_s[0].max(0.0) + MAX_TRACK_S),
                ],
                ..SimOptions::for_world(world)
            };
            let plans = beside(world, kept);
            let run = simulate(&plans, world, &options).map_err(refuse)?;
            Ok(json!({ "run": run, "plans": plans, "limits": robot_programs::sim::LIMITS }))
        })
    }

    fn export(&mut self, job_id: &str, format: &str) -> Result<String, TwinError> {
        self.with_world(|world, kept| {
            let plan = kept
                .iter()
                .find(|p| p.job_id == job_id)
                .cloned()
                .or_else(|| template(world, job_id))
                .ok_or_else(|| refuse(format!("There is no program for the job {job_id:?}.")))?;
            match format {
                "vda5050" => emit::vda5050_order(&plan, world),
                "nav2" => emit::nav2_tree(&plan, world),
                "urscript" => emit::urscript(&plan, world),
                other => {
                    return Err(refuse(format!(
                        "Unknown format {other:?}. Use vda5050, nav2 or urscript."
                    )));
                }
            }
            .map_err(refuse)
        })
    }

    fn design_file(&mut self, job_id: &str) -> Result<String, TwinError> {
        self.planned()?
            .proposal
            .assignments
            .iter()
            .find(|a| a.job_id == job_id)
            .and_then(|a| a.concept.as_ref())
            .map(urdf::to_urdf)
            .ok_or_else(|| {
                refuse(format!(
                    "There is no made-to-measure robot for the job {job_id:?}."
                ))
            })
    }

    /// The one door for the web app, the browser demo and Claude. `site` is replaced
    /// by the calls that start a new scan.
    pub fn call(site: &mut Option<Self>, method: &str, params: Value) -> Result<Value, TwinError> {
        match method {
            "start_demo" => {
                let p: StartDemo = read(params)?;
                let (mut twin, cloud) = Self::demo(&p.scene)?;
                let state = twin.state()?;
                *site = Some(twin);
                return Ok(json!({ "state": state, "cloud": cloud }));
            }
            "start_photos" => {
                let p: StartPhotos = read(params)?;
                let mut twin = Self::from_photos(&p.scan)?;
                let read = p.scan.read().map_err(refuse)?;
                let state = twin.state()?;
                *site = Some(twin);
                return Ok(json!({ "state": state, "photos": read.photos, "things": read.things }));
            }
            _ => {}
        }
        let twin = site.as_mut().ok_or(TwinError::NoSite)?;
        match method {
            "state" => twin.state(),
            "set_brief" => {
                let p: SetBrief = read(params)?;
                twin.set_brief(p.brief)?;
                twin.state()
            }
            "answer" => {
                let p: AnswerSize = read(params)?;
                let answer = match (p.measured_m, p.looks_right) {
                    (Some(m), false) => Answer::Measured(m),
                    (None, true) => Answer::LooksRight,
                    _ => {
                        return Err(refuse(
                            "Give either the taped length in metres or say that it looks right.",
                        ));
                    }
                };
                twin.answer(&p.id, answer)?;
                twin.state()
            }
            "clear_answer" => {
                let p: SizeId = read(params)?;
                twin.session.clear_answer(&p.id);
                twin.forget_plans();
                twin.state()
            }
            "briefing" => {
                let p: JobId = read(params)?;
                twin.with_world(|world, _| Ok(Value::from(briefing(world, &p.job_id))))
            }
            "try_program" => {
                let p: TryProgram = read(params)?;
                // Through the strict reader, so that its plain-English reasons are used.
                let plan = plan_from_json(&p.plan.to_string()).map_err(refuse)?;
                let outcome = twin.try_program(plan, p.hours)?;
                Ok(json!(outcome))
            }
            "forget_program" => {
                let p: JobId = read(params)?;
                twin.programs.retain(|q| q.job_id != p.job_id);
                Ok(json!(twin.programs))
            }
            "simulate" => {
                let p: Play = read(params)?;
                twin.play(p.hours, p.seed, p.track_s)
            }
            "export" => {
                let p: Export = read(params)?;
                twin.export(&p.job_id, &p.format).map(Value::from)
            }
            "design_file" => {
                let p: JobId = read(params)?;
                twin.design_file(&p.job_id).map(Value::from)
            }
            other => Err(refuse(format!("Unknown request {other:?}."))),
        }
    }
}

/// Kept programs, and the standard one for every job that has none yet.
fn beside(world: &World, kept: &[Plan]) -> Vec<Plan> {
    let mut plans = kept.to_vec();
    let standard = template_plans(world, Prefer::Bought)
        .into_iter()
        .chain(template_plans(world, Prefer::MadeToMeasure));
    for plan in standard {
        if !plans.iter().any(|p| p.job_id == plan.job_id) {
            plans.push(plan);
        }
    }
    plans
}

fn template(world: &World, job_id: &str) -> Option<Plan> {
    template_plan(world, job_id, Prefer::Bought)
        .or_else(|| template_plan(world, job_id, Prefer::MadeToMeasure))
}

fn within_a_day(hours: f64) -> f64 {
    if hours.is_finite() {
        hours.clamp(0.0, MAX_HOURS)
    } else {
        0.0
    }
}

/// Hands over one finished plan.
struct Once(Option<Plan>);

impl PlanAuthor for Once {
    fn draft(&mut self, _: &str, _: &[Finding]) -> Result<Plan, AuthorError> {
        self.0
            .take()
            .ok_or_else(|| AuthorError::NoAnswer("There was only one draft.".into()))
    }
}

fn true_sizes(scene: &Scene) -> BTreeMap<String, f64> {
    ScanSession::new(scene::truth_layout(scene), SCALE_SIGMA)
        .measurements()
        .into_iter()
        .map(|m| (m.id, m.value_m))
        .collect()
}

fn cloud(views: &[site_scan::depth::DepthView]) -> Vec<[f32; 3]> {
    let pixels: usize = views.iter().map(|v| v.depth_m.len()).sum();
    let step = (pixels / CLOUD_POINTS).max(1);
    let mut out = Vec::with_capacity(CLOUD_POINTS);
    for v in views {
        let w = v.intrinsics.width;
        for i in (0..v.depth_m.len()).step_by(step) {
            if let Some(d) = v.depth(i % w, i / w) {
                let px = [(i % w) as f64 + 0.5, (i / w) as f64 + 0.5];
                let p = v.pose.to_world(v.intrinsics.unproject(px, d));
                out.push(p.map(|x| x as f32));
            }
        }
    }
    out
}

fn check_brief(brief: &SiteBrief, session: &ScanSession) -> Result<(), TwinError> {
    let layout = session.layout();
    let known = |id: &str| layout.station(id).is_some() || layout.door(id).is_some();
    let good = |l: &Load| {
        l.mass_kg.is_finite()
            && l.mass_kg > 0.0
            && l.size_m.iter().all(|s| s.is_finite() && *s > 0.0)
    };
    if !(brief.shift_h > 0.0 && brief.shift_h <= 24.0) {
        return Err(refuse("A shift lasts between 0 and 24 hours."));
    }
    let mut ids: Vec<&str> = Vec::new();
    for job in &brief.jobs {
        if ids.contains(&job.id.as_str()) {
            return Err(refuse(format!("Two jobs are called {:?}.", job.id)));
        }
        ids.push(&job.id);
        let (places, load, rate): (Vec<&str>, Option<&Load>, f64) = match &job.kind {
            JobKind::Move {
                from,
                to,
                load,
                trips_per_h,
            } => (vec![from, to], Some(load), *trips_per_h),
            JobKind::Palletise {
                pick_station,
                pallet_station,
                item,
                items_per_min,
                ..
            } => (
                vec![pick_station, pallet_station],
                Some(item),
                *items_per_min,
            ),
            JobKind::Tend {
                station,
                item,
                cycles_per_h,
            } => (vec![station], Some(item), *cycles_per_h),
            JobKind::Inspect {
                station,
                checks_per_h,
            } => (vec![station], None, *checks_per_h),
            JobKind::CleanFloor { times_per_day, .. } => (Vec::new(), None, *times_per_day),
            JobKind::HumanOnly { .. } => (Vec::new(), None, 1.0),
        };
        if let Some(place) = places.into_iter().find(|p| !known(p)) {
            return Err(refuse(format!(
                "The job {:?} names {place:?}, which is not on the map.",
                job.id
            )));
        }
        if load.is_some_and(|l| !good(l)) || !(rate.is_finite() && rate > 0.0) {
            return Err(refuse(format!(
                "The job {:?} needs a weight, a size and a rate above zero.",
                job.id
            )));
        }
    }
    Ok(())
}

fn read<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, TwinError> {
    serde_json::from_value(params)
        .map_err(|e| refuse(format!("That request is not complete: {e}.")))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartDemo {
    scene: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartPhotos {
    scan: PhotoScan,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetBrief {
    brief: SiteBrief,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerSize {
    id: String,
    #[serde(default)]
    measured_m: Option<f64>,
    #[serde(default)]
    looks_right: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SizeId {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobId {
    job_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TryProgram {
    plan: Value,
    #[serde(default)]
    hours: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Play {
    hours: f64,
    #[serde(default = "first_seed")]
    seed: u64,
    track_s: [f64; 2],
}

fn first_seed() -> u64 {
    1
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    job_id: String,
    format: String,
}
