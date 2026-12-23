//! Made-up briefs for the three simulated scenes of `site_scan::scene`.
//!
//! Loads and rates follow published figures for bottled-water lines. Minutes of
//! work per shift are our guesses. A real site gives its own.

use crate::cell::items_per_pallet;
use crate::types::{Job, JobKind, Load, SiteBrief};

/// Twelve 1 L bottles in film: 12.3 kg (water, 19 g preforms, caps, film).
pub const CASE_12_X_1_L: Load = Load {
    mass_kg: 12.3,
    size_m: [0.34, 0.255, 0.30],
};
/// Length and width of the usual Indian pallet.
pub const PALLET_M: [f64; 2] = [1.2, 1.0];
/// Five layers of cases on a pallet.
pub const CASE_STACK_M: f64 = 1.66;
const EMPTY_PALLET_KG: f64 = 25.0;

/// A carton of preforms, about one thousand of them.
const PREFORMS: Load = Load {
    mass_kg: 20.0,
    size_m: [0.60, 0.40, 0.40],
};

/// The brief for a simulated scene, or `None` for a name we do not know.
pub fn brief_for(scene_name: &str) -> Option<SiteBrief> {
    match scene_name {
        "workshop" => Some(workshop()),
        "bottling_plant" => Some(bottling_plant()),
        "large_plant" => Some(large_plant()),
        _ => None,
    }
}

fn job(id: &str, label: &str, labour_min_per_shift: f64, kind: JobKind) -> Job {
    Job {
        id: id.to_string(),
        label: label.to_string(),
        kind,
        labour_min_per_shift,
    }
}

fn people(id: &str, label: &str, labour_min_per_shift: f64, reason: &str) -> Job {
    let reason = reason.to_string();
    job(
        id,
        label,
        labour_min_per_shift,
        JobKind::HumanOnly { reason },
    )
}

fn carry(from: &str, to: &str, load: Load, trips_per_h: f64) -> JobKind {
    JobKind::Move {
        from: from.to_string(),
        to: to.to_string(),
        load,
        trips_per_h,
    }
}

fn stack(from: &str, to: &str, item: Load, items_per_min: f64, stack_height_m: f64) -> JobKind {
    JobKind::Palletise {
        pick_station: from.to_string(),
        pallet_station: to.to_string(),
        item,
        items_per_min,
        pallet_m: PALLET_M,
        stack_height_m,
    }
}

/// A finished pallet, and how many of them an hour of items makes.
fn full_pallet(item: Load, stack_m: f64, items_per_min: f64) -> (Load, f64) {
    let n = f64::from(items_per_pallet(PALLET_M, &item, stack_m).max(1));
    let load = Load {
        mass_kg: n * item.mass_kg + EMPTY_PALLET_KG,
        size_m: [PALLET_M[0], PALLET_M[1], stack_m],
    };
    (load, items_per_min * 60.0 / n)
}

/// Twelve boxed purifiers an hour, put together by hand.
fn workshop() -> SiteBrief {
    let purifier = Load {
        mass_kg: 9.0,
        size_m: [0.45, 0.35, 0.40],
    };
    let tote = Load {
        mass_kg: 15.0,
        size_m: [0.60, 0.40, 0.30],
    };
    let stack_m = 1.36;
    let rate = 0.2;
    let (pallet, pallets_per_h) = full_pallet(purifier, stack_m, rate);
    SiteBrief {
        site: "workshop".to_string(),
        shift_h: 8.0,
        shifts_per_day: 1.0,
        people_share_aisles: true,
        floor_slope_pct: 0.5,
        access_points: vec![[5.0, 4.0, 3.0]],
        jobs: vec![
            job(
                "kits",
                "Bring part kits to assembly bench 1",
                90.0,
                carry("parts_rack", "bench_1", tote, 6.0),
            ),
            job(
                "kits_2",
                "Bring part kits to assembly bench 2",
                90.0,
                carry("parts_rack", "bench_2", tote, 6.0),
            ),
            job(
                "leak_test",
                "Put purifiers on the leak test rig and take them off",
                80.0,
                JobKind::Tend {
                    station: "test_rig".to_string(),
                    item: purifier,
                    cycles_per_h: 12.0,
                },
            ),
            job(
                "stack",
                "Stack boxed purifiers on the pallet",
                40.0,
                stack("packing_table", "pallet_spot", purifier, rate, stack_m),
            ),
            job(
                "ship",
                "Take full pallets to the goods door",
                20.0,
                carry("pallet_spot", "goods_door", pallet, pallets_per_h),
            ),
            people(
                "assemble",
                "Put purifiers together",
                1440.0,
                "Hoses, seals and small screws change with every model. Robots are poor at soft parts.",
            ),
            people(
                "leak_check",
                "Connect hoses and judge the leak test",
                120.0,
                "A person has to decide what counts as a leak, and hoses are soft.",
            ),
            people(
                "upkeep",
                "Repairs and upkeep",
                40.0,
                "Every fault is different, and somebody has to look after the robots too.",
            ),
        ],
    }
}

/// One line of 60 one-litre bottles a minute.
fn bottling_plant() -> SiteBrief {
    let cases_per_min = 60.0 / 12.0;
    let (pallet, pallets_per_h) = full_pallet(CASE_12_X_1_L, CASE_STACK_M, cases_per_min);
    SiteBrief {
        site: "bottling_plant".to_string(),
        shift_h: 8.0,
        shifts_per_day: 2.0,
        people_share_aisles: true,
        // Bottling floors slope towards the drains.
        floor_slope_pct: 1.0,
        access_points: vec![[8.0, 9.5, 5.0], [20.0, 9.5, 5.0]],
        jobs: vec![
            job(
                "preforms",
                "Bring preform cartons to the blow moulder",
                60.0,
                carry("preform_store", "blow_moulder", PREFORMS, 3.6),
            ),
            job(
                "stack_cases",
                "Stack cases on the pallet",
                960.0,
                stack(
                    "shrink_wrapper",
                    "pallet_spot",
                    CASE_12_X_1_L,
                    cases_per_min,
                    CASE_STACK_M,
                ),
            ),
            job(
                "store_pallets",
                "Take full pallets to the pallet store",
                120.0,
                carry("pallet_spot", "pallet_store", pallet, pallets_per_h),
            ),
            job(
                "dispatch",
                "Take pallets from the store to the dispatch door",
                120.0,
                carry("pallet_store", "dispatch_door", pallet, pallets_per_h),
            ),
            job(
                "label_check",
                "Look for crooked labels",
                120.0,
                JobKind::Inspect {
                    station: "labeller".to_string(),
                    checks_per_h: 60.0,
                },
            ),
            job(
                "clean",
                "Clean the open floor",
                90.0,
                JobKind::CleanFloor {
                    area_m2: 180.0,
                    times_per_day: 4.0,
                },
            ),
            people(
                "changeover",
                "Change bottle size and settings",
                60.0,
                "Each change needs new parts, fine adjustment and a trial run.",
            ),
            people(
                "reels",
                "Change film and label reels, refill caps",
                60.0,
                "Film and labels are soft and have to be threaded by hand.",
            ),
            people(
                "upkeep",
                "Repairs, jams and upkeep",
                120.0,
                "Every fault is different, and somebody has to look after the robots too.",
            ),
            people(
                "quality",
                "Water tests and quality sign-off",
                60.0,
                "A named person must answer for safe drinking water.",
            ),
        ],
    }
}

/// Two lines of 90 bottles a minute each, racking and two docks.
fn large_plant() -> SiteBrief {
    let cases_per_min = 90.0 / 12.0;
    let (pallet, pallets_per_h) = full_pallet(CASE_12_X_1_L, CASE_STACK_M, cases_per_min);
    let mut jobs = Vec::new();
    for (id, line) in [("a", "line A"), ("b", "line B")] {
        let at = |part: &str| format!("{id}_{part}");
        jobs.push(job(
            &at("preforms"),
            &format!("Bring preform cartons to the blow moulder of {line}"),
            90.0,
            carry(&at("preform"), &at("blower"), PREFORMS, 5.4),
        ));
        jobs.push(job(
            &at("stack"),
            &format!("Stack cases of {line}"),
            1440.0,
            stack(
                &at("conveyor"),
                &at("pallet"),
                CASE_12_X_1_L,
                cases_per_min,
                CASE_STACK_M,
            ),
        ));
        jobs.push(job(
            &at("to_wrapper"),
            &format!("Take pallets of {line} to the pallet wrapper"),
            120.0,
            carry(&at("pallet"), "wrapper", pallet, pallets_per_h),
        ));
    }
    jobs.extend([
        job(
            "to_racks",
            "Take wrapped pallets to the racks",
            300.0,
            carry("wrapper", "rack_2", pallet, 2.0 * pallets_per_h),
        ),
        job(
            "to_staging",
            "Bring pallets from the racks to dispatch",
            300.0,
            carry("rack_2", "staging", pallet, 2.0 * pallets_per_h),
        ),
        job(
            "label_check",
            "Look for crooked labels on both lines",
            480.0,
            JobKind::Inspect {
                station: "a_labeller".to_string(),
                checks_per_h: 120.0,
            },
        ),
        job(
            "clean",
            "Clean the open floor",
            240.0,
            JobKind::CleanFloor {
                area_m2: 1500.0,
                times_per_day: 3.0,
            },
        ),
        people(
            "changeover",
            "Change bottle size and settings",
            180.0,
            "Each change needs new parts, fine adjustment and a trial run.",
        ),
        people(
            "reels",
            "Change film and label reels, refill caps",
            240.0,
            "Film and labels are soft and have to be threaded by hand.",
        ),
        people(
            "upkeep",
            "Repairs, jams and upkeep",
            480.0,
            "Every fault is different, and somebody has to look after the robots too.",
        ),
        people(
            "loading",
            "Load trucks and do the papers",
            360.0,
            "Trucks differ in height and shape, and a person signs for the goods.",
        ),
        people(
            "quality",
            "Water tests and quality sign-off",
            120.0,
            "A named person must answer for safe drinking water.",
        ),
    ]);
    SiteBrief {
        site: "large_plant".to_string(),
        shift_h: 8.0,
        shifts_per_day: 3.0,
        people_share_aisles: true,
        floor_slope_pct: 0.5,
        access_points: vec![
            [12.0, 28.0, 7.5],
            [30.0, 28.0, 7.5],
            [48.0, 28.0, 7.5],
            [12.0, 10.0, 7.5],
            [30.0, 11.0, 7.5],
            [48.0, 10.0, 7.5],
        ],
        jobs,
    }
}
