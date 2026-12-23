//! What the simulated shift showed, in figures and in plain sentences.

use super::{DT, Sim, TOO_SHORT};
use crate::arms::Pallet;
use crate::types::{Finding, Severity, SimReport};

/// A person this close to a moving robot is worth a word, metres.
const TOO_CLOSE_M: f64 = 0.2;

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
        if let Some(near) = self
            .closest_m
            .filter(|m| *m < TOO_CLOSE_M && self.collisions == 0)
        {
            self.report_once(
                Severity::Warning,
                "person_very_close",
                format!(
                    "Somebody came within {:.0} cm of a moving robot. Nobody was touched, but that is too close. Mark the robot lanes on the floor and keep people out of them.",
                    100.0 * near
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
        self.findings.sort_by_key(|f| std::cmp::Reverse(f.severity));
        SimReport {
            simulated_s: self.t,
            simulated: true,
            collisions: self.collisions,
            protective_stops: self.stops,
            closest_person_m: self.closest_m,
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
            lowest_battery: self.lowest_battery,
            charge_visits: self.charge_visits,
            utilisation: self
                .rovers
                .iter()
                .map(|r| r.busy_s)
                .chain(self.arms.iter().map(|a| a.busy_s))
                .map(|b| if self.t > 0.0 { b / self.t } else { 0.0 })
                .collect(),
            kept_up,
            findings: std::mem::take(&mut self.findings),
        }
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
                        "{label}: {:.1} loads an hour are needed and {:.1} were moved. Loads have been waiting for {:.0} minutes. Use more robots, or a shorter program.",
                        3600.0 / every_s,
                        f64::from(trips) / hours,
                        behind_s / 60.0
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
                        "{label}: {name} waited longer than timeout_s {} and started its program again. A load comes every {:.0} s on average, often two or three at once. Allow four times that, but at most 7200 s.",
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
                        "{label}: {name} waited longer than timeout_s {}. An item comes every {every_s:.0} s. Allow four times that, but at most 7200 s.",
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
            if self.world.brief.people_share_aisles {
                self.add(
                    Severity::Warning,
                    "arm_needs_guard",
                    format!(
                        "{label}: the arm runs at full working speed here. Where people can walk up to it, that is only allowed behind a fence or a scanner, after a safety check by a specialist."
                    ),
                );
            }
        }
    }

    fn judge_pallet(&mut self, label: &str, p: &Pallet, [worst, item_m]: [f64; 2]) {
        let station = self.world.label(&p.station);
        let standing_s = self.t - p.full_since_s;
        if p.is_full() && standing_s > 600.0 {
            self.add(
                Severity::Error,
                "pallet_not_collected",
                format!(
                    "A full pallet has been standing at {station} for {:.0} minutes and no robot took it. The arm cannot go on until it is gone.",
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

    fn add(&mut self, severity: Severity, code: &str, message: String) {
        self.findings.push(Finding {
            severity,
            step: None,
            code: code.to_string(),
            message,
        });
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
