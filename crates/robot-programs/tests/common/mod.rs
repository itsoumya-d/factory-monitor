//! The three simulated sites, planned once for each test program.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::sync::LazyLock;

use robot_planner::types::{Job, JobKind, Proposal, RobotSpec, SiteBrief};
use robot_planner::{demo::brief_for, propose, testdata::robots};
use robot_programs::World;
use robot_programs::author::{Prefer, template_plan};
use robot_programs::sim::{SimOptions, SimRun, simulate};
use robot_programs::types::{Finding, Plan, Severity};
use site_scan::scene::{confirm_simulated, preset, truth_layout};
use site_scan::session::ConfirmedLayout;

pub struct Site {
    pub layout: ConfirmedLayout,
    pub brief: SiteBrief,
    pub robots: Vec<RobotSpec>,
    pub proposal: Proposal,
}

pub static WORKSHOP: LazyLock<Site> = LazyLock::new(|| Site::new("workshop"));
pub static BOTTLING: LazyLock<Site> = LazyLock::new(|| Site::new("bottling_plant"));
pub static LARGE: LazyLock<Site> = LazyLock::new(|| Site::new("large_plant"));

impl Site {
    fn new(name: &str) -> Self {
        let scene = preset(name).unwrap();
        let layout = confirm_simulated(truth_layout(&scene), &scene).unwrap();
        let brief = brief_for(name).unwrap();
        let robots = robots();
        let proposal = propose(&layout, &brief, &robots);
        Self {
            layout,
            brief,
            robots,
            proposal,
        }
    }

    pub fn world(&self) -> World<'_> {
        World::new(&self.layout, &self.brief, &self.proposal, &self.robots)
    }

    pub fn world_with<'a>(&'a self, brief: &'a SiteBrief) -> World<'a> {
        World::new(&self.layout, brief, &self.proposal, &self.robots)
    }

    pub fn job(&self, id: &str) -> &Job {
        self.brief.jobs.iter().find(|j| j.id == id).unwrap()
    }
}

pub fn bought(site: &Site, job: &str) -> Plan {
    template_plan(&site.world(), job, Prefer::Bought).unwrap()
}

pub fn concept(site: &Site, job: &str) -> Plan {
    template_plan(&site.world(), job, Prefer::MadeToMeasure).unwrap()
}

/// The brief with the pace of one job multiplied.
pub fn faster(site: &Site, job: &str, times: f64) -> SiteBrief {
    let mut brief = site.brief.clone();
    let j = brief.jobs.iter_mut().find(|j| j.id == job).unwrap();
    match &mut j.kind {
        JobKind::Move { trips_per_h, .. } => *trips_per_h *= times,
        JobKind::Palletise { items_per_min, .. } => *items_per_min *= times,
        JobKind::Tend { cycles_per_h, .. } => *cycles_per_h *= times,
        _ => panic!("no pace"),
    }
    brief
}

pub fn options(world: &World, hours: f64) -> SimOptions {
    SimOptions {
        hours,
        ..SimOptions::for_world(world)
    }
}

pub fn run(plans: &[Plan], world: &World, options: &SimOptions) -> SimRun {
    simulate(plans, world, options).unwrap()
}

pub fn codes(findings: &[Finding]) -> Vec<&str> {
    findings.iter().map(|f| f.code.as_str()).collect()
}

pub fn errors(findings: &[Finding]) -> Vec<&Finding> {
    let is = |f: &&Finding| f.severity == Severity::Error;
    findings.iter().filter(is).collect()
}
