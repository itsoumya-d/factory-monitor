//! How many robots, how big a battery, how many chargers.

use crate::physics::{
    CHARGER_USE, DRIVE_EFFICIENCY, END_OF_LIFE, G, MOBILE_AUX_W, TRAFFIC_FACTOR, USABLE_DEPTH,
};

/// Time to cover a distance from standstill to standstill, seconds.
pub fn trapezoid_time_s(distance: f64, speed: f64, accel: f64) -> f64 {
    let d = distance.abs();
    if d <= speed * speed / accel {
        2.0 * (d / accel).sqrt()
    } else {
        d / speed + speed / accel
    }
}

/// One delivery: load, drive there, unload, drive back empty.
pub fn delivery_cycle_s(one_way_m: f64, average_m_s: f64, load_s: f64, unload_s: f64) -> f64 {
    load_s + unload_s + 2.0 * one_way_m / average_m_s
}

/// Work to do divided by what one robot can do. Above 1, one is not enough.
pub fn fleet_load(rate_per_h: f64, cycle_s: f64, availability: f64, traffic: f64) -> f64 {
    rate_per_h * cycle_s / (3600.0 * availability * traffic)
}

/// Whole robots needed. Waiting for each other only counts from two robots up.
pub fn units_needed(rate_per_h: f64, cycle_s: f64, availability: f64) -> u32 {
    if fleet_load(rate_per_h, cycle_s, availability, 1.0) <= 1.0 {
        return 1;
    }
    ceil_u32(fleet_load(
        rate_per_h,
        cycle_s,
        availability,
        TRAFFIC_FACTOR.value,
    ))
}

/// Whole robots needed when they share the floor with robots on other jobs and
/// charge from a modest charger. Both take time off the work.
pub fn units_among_others(
    rate_per_h: f64,
    cycle_s: f64,
    availability: f64,
    average_w: f64,
    charger_w: f64,
) -> u32 {
    let work = fleet_load(rate_per_h, cycle_s, 1.0, TRAFFIC_FACTOR.value);
    // What a robot draws all the time has to go back in while it stands there.
    let free = availability - average_w / charger_w;
    ceil_u32(work / free.max(0.1)).max(1)
}

/// Chargers for a fleet at an average draw, allowing for queues. At least one.
pub fn chargers_needed(robots: u32, average_w: f64, charger_w: f64) -> u32 {
    ceil_u32(f64::from(robots) * average_w / (charger_w * CHARGER_USE.value)).max(1)
}

/// Battery that still covers a shift when it is worn out.
pub fn battery_for_shift_wh(average_w: f64, shift_h: f64) -> f64 {
    average_w * shift_h / (USABLE_DEPTH.value * END_OF_LIFE.value)
}

/// Times a robot speeds up in one round trip: at both ends, turning in and out,
/// and twice on the way.
pub const STARTS_PER_TRIP: f64 = 6.0;

/// Average electrical draw of a driving robot, watts: rolling, speeding up
/// `starts` times per cycle, and electronics that never switch off.
pub fn average_drive_w(
    loaded_kg: f64,
    empty_kg: f64,
    one_way_m: f64,
    speed_m_s: f64,
    starts: f64,
    crr: f64,
    trips_per_h: f64,
) -> f64 {
    let rolling_j = crr * G * (loaded_kg + empty_kg) * one_way_m;
    let speeding_j = starts * 0.5 * (loaded_kg + empty_kg) / 2.0 * speed_m_s * speed_m_s;
    let per_trip_j = (rolling_j + speeding_j) / DRIVE_EFFICIENCY.value;
    MOBILE_AUX_W.value + per_trip_j * trips_per_h / 3600.0
}

/// Rounds up, ignoring a hair of floating-point noise. Saturates.
pub(crate) fn ceil_u32(x: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        (x - 1e-9).ceil() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worked_fleet_example_needs_two_robots() {
        // 60 m each way at 1 m/s, 30 s at each end, 20 trips an hour.
        let cycle = delivery_cycle_s(60.0, 1.0, 30.0, 30.0);
        assert_eq!(cycle, 180.0);
        assert!((fleet_load(20.0, cycle, 0.9, 0.85) - 1.307).abs() < 0.001);
        assert_eq!(units_needed(20.0, cycle, 0.9), 2);
        assert_eq!(units_needed(18.0, cycle, 0.9), 1);
    }

    #[test]
    fn traffic_and_charging_cost_a_busy_cart_its_spare_time() {
        // 15 trips of 170 s an hour are 0.708 robots, and 0.833 with traffic. 165 W
        // from a 1500 W charger leave 0.9 - 0.11 = 0.79 of its time.
        assert_eq!(units_needed(15.0, 170.0, 0.9), 1);
        assert_eq!(units_among_others(15.0, 170.0, 0.9, 165.0, 1500.0), 2);
        // 15 trips of 120 s: 0.588 against the same 0.79.
        assert_eq!(units_among_others(15.0, 120.0, 0.9, 165.0, 1500.0), 1);
    }

    #[test]
    fn five_small_robots_share_one_charger() {
        assert_eq!(chargers_needed(5, 125.0, 1500.0), 1);
        assert_eq!(chargers_needed(7, 125.0, 1500.0), 2);
        assert_eq!(chargers_needed(1, 10.0, 1500.0), 1);
    }

    #[test]
    fn mir250_battery_covers_a_shift_even_when_worn() {
        // 125 W for 8 h is 1,000 Wh; a worn, 80 % usable pack must hold 1,563 Wh.
        let need = battery_for_shift_wh(125.0, 8.0);
        assert!((need - 1562.5).abs() < 0.1);
        assert!(need < 1630.0);
    }

    #[test]
    fn short_moves_never_reach_top_speed() {
        assert!((trapezoid_time_s(1.0, 2.0, 1.0) - 2.0).abs() < 1e-12);
        assert!((trapezoid_time_s(8.0, 2.0, 1.0) - 6.0).abs() < 1e-12);
        assert_eq!(trapezoid_time_s(0.0, 2.0, 1.0), 0.0);
    }

    #[test]
    fn computed_draw_is_close_to_what_the_mir250_sheet_implies() {
        // By hand: rolling 0.02·9.81·444·30 = 2,613 J, four starts 537 J, both
        // over 0.75, 65 trips an hour = 76 W, plus 90 W of electronics. The
        // sheet implies 125 W with a full load.
        let w = average_drive_w(347.0, 97.0, 30.0, 1.1, 4.0, 0.02, 65.0);
        assert!((w - 165.8).abs() < 0.5, "{w}");
    }
}
