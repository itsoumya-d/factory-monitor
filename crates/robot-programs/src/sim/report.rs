//! What the simulated shift showed, in figures and in plain sentences.

use super::{DT, Doing, Errand, Feed, Hold, RobotState, Rover, SIDE_FIELD_M, Sim, TOO_SHORT};
use crate::arms::{Pallet, guard};
use crate::author::template_id;
use crate::types::{Finding, RobotReport, Severity, SimReport};

/// Nobody may come this close to a moving robot, metres. It is the field that a
/// MiR600 keeps free on its sides even while it stands.
const TOO_CLOSE_M: f64 = 0.25;
/// People who keep a robot standing longer than this are worth a word, seconds.
const LONG_HOLD_S: f64 = 120.0;

impl Sim<'_> {
    pub(super) fn report(&mut self) -> SimReport {
        let mut kept_up = true;
        self.judge_carrying(&mut kept_up);
        self.judge_arms(&mut kept_up);
        if self.collisions > 0 {
            let first = self.first_collision.clone().unwrap_or_default();
            self.report_once(
                Severity::Error,
                "collision",
                format!(
                    "Robots touched something {}. That must never happen. {first}",
                    times(self.collisions)
                ),
            );
        }
        if let Some(near) = self.closest[0].filter(|n| n.gap_m < TOO_CLOSE_M) {
            self.report_once(
                Severity::Error,
                "person_very_close",
                format!(
                    "Somebody came within {:.0} cm of {} while it moved, {}, after {}. The least is {:.0} cm. Mark the lane on the floor and keep people out of it, or let the robot take another way.",
                    100.0 * near.gap_m,
                    self.name(near.robot),
                    self.place(near.at),
                    minutes(near.t),
                    100.0 * TOO_CLOSE_M
                ),
            );
        }
        let held = (0..self.rovers.len())
            .filter_map(|r| Some((r, self.rovers[r].longest_hold?)))
            .max_by(|a, b| a.1.seconds.total_cmp(&b.1.seconds))
            .filter(|(_, h)| h.seconds > LONG_HOLD_S);
        if let Some((r, h)) = held {
            self.report_once(
                Severity::Warning,
                "people_in_the_way",
                format!(
                    "People kept {} standing for {} {}, after {}. A robot does not set off while somebody is within {:.0} cm of its sides. Mark the lane and the places where it waits, away from where people work.",
                    self.name(r),
                    minutes(h.seconds),
                    self.place(h.at),
                    minutes(h.t - h.seconds),
                    100.0 * SIDE_FIELD_M
                ),
            );
        }
        let unknown: Vec<String> = (0..self.rovers.len())
            .filter(|r| self.rovers[*r].battery.is_none())
            .map(|r| self.name(r))
            .collect();
        if !unknown.is_empty() {
            self.report_once(
                Severity::Warning,
                "battery_unknown",
                format!(
                    "The maker gives no battery size for {}, so the battery was not simulated. Ask before you buy.",
                    unknown.join(" and ")
                ),
            );
        }
        self.judge_batteries();
        self.judge_programs();
        self.findings.sort_by_key(|f| std::cmp::Reverse(f.severity));
        let robots = self.robots();
        let batteries = robots.iter().filter_map(|r| r.lowest_battery);
        SimReport {
            simulated_s: self.t,
            simulated: true,
            collisions: self.collisions,
            protective_stops: self.stops,
            closest_person_m: self.closest[0].map(|n| n.gap_m),
            closest_person_standing_m: self.closest[1].map(|n| n.gap_m),
            trips_done: self.errands.iter().map(|e| e.trips).sum(),
            items_produced: self
                .arms
                .iter()
                .filter(|a| a.pallet.is_some())
                .map(|a| a.arrived)
                .sum(),
            items_stacked: self
                .arms
                .iter()
                .filter(|a| a.pallet.is_some())
                .map(|a| a.done)
                .sum(),
            pallets_finished: self.pallets.iter().map(|p| p.finished).sum(),
            worst_backlog: self.arms.iter().map(|a| a.worst).max().unwrap_or(0),
            lowest_battery: batteries.min_by(f64::total_cmp),
            charge_visits: robots.iter().map(|r| r.charge_visits).sum(),
            utilisation: robots.iter().map(|r| r.busy).collect(),
            robots,
            kept_up,
            findings: std::mem::take(&mut self.findings),
        }
    }

    /// What each robot did with its time.
    fn robots(&self) -> Vec<RobotReport> {
        let share = |s: f64| if self.t > 0.0 { s / self.t } else { 0.0 };
        let mobiles = self.rovers.iter().enumerate().map(|(i, r)| {
            let spent = |s: RobotState| share(r.spent_s[s as usize]);
            let held_by_people = spent(RobotState::StoppedForPerson);
            RobotReport {
                name: self.name(i),
                robot_id: self.errands[r.fitted].plan.robot_id.clone(),
                job_ids: r
                    .errands
                    .iter()
                    .map(|e| self.errands[*e].job.id.clone())
                    .collect(),
                busy: spent(RobotState::Driving) + spent(RobotState::Loading) + held_by_people,
                blocked: spent(RobotState::Blocked),
                held_by_people,
                charging: spent(RobotState::Charging),
                waiting: spent(RobotState::Idle) + spent(RobotState::Waiting),
                lowest_battery: r.battery.map(|_| r.lowest_battery),
                battery_lasts_h: self.battery_lasts_h(i),
                charge_visits: r.charge_visits,
            }
        });
        let arms = self.arms.iter().map(|a| {
            let busy = share(a.busy_s);
            RobotReport {
                name: a.arm.name.clone(),
                robot_id: a.arm.robot_id.clone(),
                job_ids: vec![a.job.id.clone()],
                busy,
                waiting: 1.0 - busy,
                ..RobotReport::default()
            }
        });
        mobiles.chain(arms).collect()
    }

    /// Hours that a full battery lasts at the pace of this run.
    fn battery_lasts_h(&self, r: usize) -> Option<f64> {
        let rover = &self.rovers[r];
        let average_w = rover.used_wh * 3600.0 / self.t.max(DT);
        (average_w > 0.0).then_some(rover.battery?.full_wh / average_w)
    }

    /// Why a battery has just run flat, in plain words with the way out.
    pub(super) fn why_flat(&self, r: usize) -> String {
        let rover = &self.rovers[r];
        let plan = self.errands[rover.fitted].plan;
        let stood = (rover.held.why == RobotState::Blocked).then_some(rover.held);
        let why = match (plan.charge_below, self.world.no_charger(&plan.robot_id)) {
            (_, Some(why)) => format!(
                "There is no charging station for it. {why} It needs a charge between two jobs by hand, a bigger battery, or room for a station."
            ),
            (None, None) => {
                "It has a charging station, but the program does not send it there. Set charge_below and charge_until.".to_string()
            }
            (Some(below), None) => match (stood, stood.and_then(|h| h.by)) {
                (Some(h), Some(by)) if h.seconds > 60.0 => format!(
                    "Before that it stood {} for {}, because {} was in its way {}. That is what has to be mended. The charge levels in the program are not the cause.",
                    self.place(h.at),
                    minutes(h.seconds),
                    self.name(by),
                    self.place(self.rovers[by].pose.at)
                ),
                _ if rover.wants_charge_s > 600.0 => format!(
                    "It had wanted to charge for {} and did not get to the station. Look for what is in the way. The charge levels in the program are not the cause.",
                    minutes(rover.wants_charge_s)
                ),
                _ => format!(
                    "It goes to charge only at {:.0} %, which is too late here. Set charge_below higher.",
                    100.0 * below
                ),
            },
        };
        format!(
            "The battery of {} is empty after {:.1} hours, and the robot stands {}. {why}",
            self.name(r),
            self.t / 3600.0,
            self.place(rover.pose.at)
        )
    }

    /// Whether the batteries last for all the hours the site runs, and not only for
    /// this run.
    fn judge_batteries(&mut self) {
        // The first minutes say little about the draw of a whole day.
        if self.t < 900.0 {
            return;
        }
        let day_h = self.world.day_h();
        let ran_h = self.t / 3600.0;
        let mut unseen: Vec<(String, f64)> = Vec::new();
        for r in 0..self.rovers.len() {
            let Some(lasts_h) = self.battery_lasts_h(r).filter(|h| *h < day_h) else {
                continue;
            };
            if matches!(self.rovers[r].doing, Doing::Flat) {
                continue;
            }
            let plan = self.errands[self.rovers[r].fitted].plan;
            let name = self.name(r);
            match (plan.charge_below, self.world.no_charger(&plan.robot_id)) {
                (Some(below), None) => {
                    let first_h = (1.0 - below) * lasts_h;
                    if self.rovers[r].charge_visits == 0 && first_h < day_h && first_h > ran_h {
                        unseen.push((name, first_h));
                    }
                }
                (_, no_charger) => {
                    let why = no_charger.map_or_else(
                        || "It has a charging station, so set charge_below and charge_until.".to_string(),
                        |why| {
                            format!("There is no charging station for it. {why} It needs a charge between two jobs by hand, a bigger battery, or room for a station.")
                        },
                    );
                    self.add(
                        Severity::Error,
                        "battery_too_small",
                        format!(
                            "The battery of {name} lasts about {lasts_h:.1} hours at this pace, and the site runs {day_h:.0} hours a day. {why}"
                        ),
                    );
                }
            }
        }
        let Some(last_h) = unseen.iter().map(|u| u.1).max_by(f64::total_cmp) else {
            return;
        };
        let names: Vec<String> = unseen.into_iter().map(|u| u.0).collect();
        self.add(
            Severity::Warning,
            "charging_not_seen",
            format!(
                "The site runs {day_h:.0} hours a day and this run covers {ran_h:.1}. It is too short to show {} charge, which comes after about {last_h:.0} hours. Simulate the whole day before you trust the later shifts.",
                names.join(" and ")
            ),
        );
    }

    /// Says which programs are not anybody's own work.
    fn judge_programs(&mut self) {
        let programs = || {
            let carried = self.errands.iter().map(|e| (e.plan, e.job));
            carried.chain(self.arms.iter().map(|a| (a.plan, a.job)))
        };
        let standard: Vec<&str> = programs()
            .filter(|(plan, job)| plan.id == template_id(&job.id))
            .map(|(_, job)| job.label.as_str())
            .collect();
        let without: Vec<&str> = self
            .world
            .proposal
            .assignments
            .iter()
            .filter(|a| a.chosen.is_some() || a.concept.is_some())
            .filter(|a| programs().all(|(_, job)| job.id != a.job_id))
            .filter_map(|a| Some(self.world.job(&a.job_id)?.label.as_str()))
            .collect();
        let mut found = Vec::new();
        if !standard.is_empty() {
            found.push((
                "standard_program",
                format!(
                    "These jobs ran with the standard program, because nobody has written and kept one for them: {}.",
                    standard.join("; ")
                ),
            ));
        }
        if !without.is_empty() {
            found.push((
                "job_without_program",
                format!(
                    "These jobs could have a robot and had no program in this run, so their robots were not on the floor: {}.",
                    without.join("; ")
                ),
            ));
        }
        for (code, message) in found {
            self.add(Severity::Warning, code, message);
        }
    }

    /// What the robots of a job did with their time, and the most likely reason why
    /// that was not enough.
    fn why_behind(&self, errand: usize) -> String {
        let all = self.robots();
        let team: Vec<usize> = (0..self.rovers.len())
            .filter(|r| self.rovers[*r].errands.contains(&errand))
            .collect();
        let percent = |v: f64| format!("{:.0} %", 100.0 * v);
        let spent: Vec<String> = team
            .iter()
            .map(|r| {
                let a = &all[*r];
                let more = [
                    (a.held_by_people, "in which people kept it standing"),
                    (a.blocked, "stood behind another robot"),
                    (a.charging, "charged"),
                    (a.waiting, "had nothing to do"),
                ];
                let more: String = more
                    .iter()
                    .filter(|(share, _)| *share >= 0.05)
                    .map(|(share, did)| format!(", {did} for {}", percent(*share)))
                    .collect();
                format!("{} was busy {} of the time{more}", a.name, percent(a.busy))
            })
            .collect();
        let mean = |f: fn(&RobotReport) -> f64| {
            team.iter().map(|r| f(&all[*r])).sum::<f64>() / team.len().max(1) as f64
        };
        let longest = |f: fn(&Rover) -> Option<Hold>| {
            let holds = team.iter().filter_map(|r| Some((*r, f(&self.rovers[*r])?)));
            holds.max_by(|a, b| a.1.seconds.total_cmp(&b.1.seconds))
        };
        let flat = team
            .iter()
            .find(|r| matches!(self.rovers[**r].doing, Doing::Flat));
        let cause = if let Some(r) = flat {
            format!("The battery of {} ran flat.", self.name(*r))
        } else if let Some((r, h)) =
            longest(|r| r.longest_block).filter(|_| mean(|r| r.blocked) > 0.15)
        {
            let by = h.by.map_or("another robot".to_string(), |o| self.name(o));
            format!(
                "The robots are in each other's way. The longest time, {} stood {} for {}, behind {by}. Let them wait somewhere else, or use fewer robots.",
                self.name(r),
                self.place(h.at),
                minutes(h.seconds)
            )
        } else if let Some((r, h)) =
            longest(|r| r.longest_hold).filter(|_| mean(|r| r.held_by_people) > 0.15)
        {
            format!(
                "People keep the robots standing, {} for {} {}. Mark the lane and keep it free.",
                self.name(r),
                minutes(h.seconds),
                self.place(h.at)
            )
        } else if mean(|r| r.waiting) > 0.3 {
            "The robots had time left, so look for a pause or a detour in the program.".to_string()
        } else {
            "The robots have hardly any time left. Use more of them, or a shorter program."
                .to_string()
        };
        format!("{}. {cause}", spent.join(". "))
    }

    fn judge_carrying(&mut self, kept_up: &mut bool) {
        for i in 0..self.errands.len() {
            let e = &self.errands[i];
            let (label, name) = (e.job.label.clone(), e.unit.name.clone());
            let (every_s, arrived, trips) = (e.every_s, e.arrived, e.trips);
            let (empty_loads, timeouts) = (e.empty_loads, e.timeouts);
            let behind_s = self.t - e.caught_up_s;
            let window_s = (3.0 * every_s).max(900.0);
            let hours = self.t / 3600.0;
            if self.t < window_s {
                self.warn_too_short(&label, window_s);
            }
            if behind_s > window_s {
                *kept_up = false;
                self.add(
                    Severity::Error,
                    "cannot_keep_up",
                    format!(
                        "{label}: {:.1} loads an hour are needed and {:.1} were moved. Loads have been waiting for {:.0} minutes. {}",
                        3600.0 / every_s,
                        f64::from(trips) / hours,
                        behind_s / 60.0,
                        self.why_behind(i)
                    ),
                );
            }
            if empty_loads > 0 {
                self.add(
                    Severity::Error,
                    "load_not_ready",
                    format!(
                        "{label}: {name} tried to load {} when no load was ready, and drove off with nothing. Only {arrived} loads were ready in all. Put wait_for with the signal load_ready right before load.",
                        times(empty_loads)
                    ),
                );
            }
            if timeouts > 0 {
                self.add(
                    Severity::Warning,
                    "wait_timed_out",
                    format!(
                        "{label}: {name} waited longer than timeout_s {} and started its round again from step 0. A load comes every {:.0} s on average, often two or three at once. Allow four times that, but at most 7200 s.",
                        times(timeouts),
                        every_s
                    ),
                );
            }
        }
    }

    fn judge_arms(&mut self, kept_up: &mut bool) {
        for i in 0..self.arms.len() {
            let a = &self.arms[i];
            let (label, name) = (a.job.label.clone(), a.arm.name.clone());
            let pallet = a.pallet.map(|p| self.pallets[p].clone());
            let per_pallet = pallet.as_ref().map_or(1, |p| p.full);
            let window_s = (1.25 * f64::from(per_pallet) * a.every_s).max(600.0);
            let behind_s = self.t - a.caught_up_s;
            let hours = self.t / 3600.0;
            let (every_s, waiting, worst, done) = (a.every_s, a.waiting, a.worst, a.done);
            let (busy, no_pallet) = (a.busy_s / self.t.max(DT), a.no_pallet_s / self.t.max(DT));
            let (empty_grips, timeouts, out_of_reach) = (a.empty_grips, a.timeouts, a.out_of_reach);
            let (concept, item) = (a.arm.concept.is_some(), a.arm.item);
            let usual_s = a.arm.usual_cycle_s;
            if self.t < window_s {
                self.warn_too_short(&label, window_s);
            }
            if behind_s > window_s {
                *kept_up = false;
                self.add(
                    Severity::Error,
                    "cannot_keep_up",
                    format!(
                        "{label}: {:.0} items an hour come and {:.0} were handled. {waiting} items were waiting at the end. The arm worked {:.0} % of the time and stood {:.0} % of the time with an item and no pallet to put it on.",
                        3600.0 / every_s,
                        f64::from(done) / hours,
                        100.0 * busy,
                        100.0 * no_pallet
                    ),
                );
            }
            if let Some(p) = &pallet {
                self.judge_pallet(&label, p, [f64::from(worst), item.size_m[0]]);
            }
            if empty_grips > 0 {
                self.add(
                    Severity::Error,
                    "nothing_gripped",
                    format!(
                        "{label}: the gripper closed on nothing {}. Put wait_for with the signal case_ready before pick, and use the grip height from the briefing.",
                        times(empty_grips)
                    ),
                );
            }
            if out_of_reach > 0 {
                self.add(
                    Severity::Error,
                    "out_of_reach",
                    format!(
                        "{label}: {name} could not reach the place to put the item {}.",
                        times(out_of_reach)
                    ),
                );
            }
            if timeouts > 0 {
                self.add(
                    Severity::Warning,
                    "wait_timed_out",
                    format!(
                        "{label}: {name} waited longer than timeout_s {} and started its round again from step 0. An item comes every {every_s:.0} s. Allow four times that, but at most 7200 s.",
                        times(timeouts)
                    ),
                );
            }
            if !concept {
                self.add(
                    Severity::Warning,
                    "no_joint_model",
                    format!(
                        "{name} is simulated only by its usual cycle of {usual_s:.1} s per item. We have no model of its joints, so its moves are not shown and not checked."
                    ),
                );
            }
            let a = &self.arms[i];
            let slow = guard(a.plan, a.job, &a.arm, self.world).map(|(finding, _)| finding);
            // Two lines with the same arm need to hear it once.
            let new = slow.filter(|f| !self.findings.contains(f));
            self.findings.extend(new);
        }
    }

    fn judge_pallet(&mut self, label: &str, p: &Pallet, [worst, item_m]: [f64; 2]) {
        let station = self.world.label(&p.station);
        let standing_s = self.t - p.full_since_s;
        if p.is_full() && standing_s > 600.0 {
            let from_here = |e: &Errand| matches!(e.feed, Feed::Pallet(i) if self.pallets[i].station == p.station);
            let why = self.errands.iter().position(from_here);
            let why = why.map_or(String::new(), |e| format!(" {}", self.why_behind(e)));
            self.add(
                Severity::Error,
                "pallet_not_collected",
                format!(
                    "A full pallet has been standing at {station} for {:.0} minutes and no robot took it. The arm cannot go on until it is gone.{why}",
                    standing_s / 60.0
                ),
            );
        }
        if p.changes == 0 {
            return;
        }
        let mean_s = p.change_total_s / f64::from(p.changes);
        self.add(
            Severity::Warning,
            "one_pallet_place",
            format!(
                "{label}: there is one place for a pallet at {station}. Each change stops the stacking for {:.1} minutes on average, and up to {worst:.0} items waited. They need about {:.1} m of roller table. A second pallet place would avoid the stop.",
                mean_s / 60.0,
                worst * item_m
            ),
        );
        self.add(
            Severity::Warning,
            "empty_pallets",
            format!(
                "Somebody, or a pallet dispenser, has to put down an empty pallet at {station} each time, {} in this run. The simulation counts {:.0} s for it.",
                times(p.changes), self.options.empty_pallet_s
            ),
        );
    }

    fn warn_too_short(&mut self, label: &str, window_s: f64) {
        self.add(
            Severity::Warning,
            TOO_SHORT,
            format!(
                "{label}: {:.0} minutes were simulated. It takes at least {:.0} to see whether the robots keep up.",
                self.t / 60.0,
                window_s / 60.0
            ),
        );
    }

    pub(super) fn add(&mut self, severity: Severity, code: &str, message: String) {
        self.findings.push(Finding {
            severity,
            step: None,
            code: code.to_string(),
            message,
        });
    }
}

/// "3 minutes", and seconds in the first of them.
pub(super) fn minutes(t: f64) -> String {
    match t / 60.0 {
        m if m < 1.0 => format!("{t:.0} seconds"),
        m if m < 1.5 => "1 minute".to_string(),
        m => format!("{m:.0} minutes"),
    }
}

/// "once", "2 times" and so on.
fn times(n: u32) -> String {
    if n == 1 {
        "once".to_string()
    } else {
        format!("{n} times")
    }
}
