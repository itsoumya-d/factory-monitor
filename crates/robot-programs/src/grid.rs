//! Finds a way over open floor round things that move, step by step.
//!
//! The planner's `RouteMap` knows the hall as it was scanned. This is for what
//! stands in the way right now.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::context::{P2, dist, samples};

/// Part of the floor that is searched: so many steps to each side of the start.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Window {
    pub step_m: f64,
    pub half: [i32; 2],
}

/// Shortest way in steps to eight sides, from `at` to `goal`, over floor for which
/// `open` holds. Start and goal themselves may lie on floor that is not open.
pub(crate) fn find_way(
    at: P2,
    goal: P2,
    window: Window,
    open: &impl Fn(P2) -> bool,
) -> Option<Vec<P2>> {
    let cell = |k: usize| ((goal[k] - at[k]) / window.step_m).round() as i32;
    let (gx, gy) = (cell(0), cell(1));
    if gx.abs() > window.half[0] || gy.abs() > window.half[1] {
        return None;
    }
    // Tenths of a step still to go, at the least.
    let guess = |x: i32, y: i32| {
        let (dx, dy) = ((x - gx).unsigned_abs(), (y - gy).unsigned_abs());
        10 * dx.max(dy) + 4 * dx.min(dy)
    };
    let mut way = search(at, window, &guess, &|x, y, _| (x, y) == (gx, gy), open)?;
    if let Some(last) = way.last_mut().filter(|_| (gx, gy) != (0, 0)) {
        *last = goal;
    } else {
        way.push(goal);
    }
    Some(way)
}

/// Shortest way in steps to the nearest point for which `wanted` holds.
pub(crate) fn find_nearest(
    at: P2,
    window: Window,
    wanted: &impl Fn(P2) -> bool,
    open: &impl Fn(P2) -> bool,
) -> Option<Vec<P2>> {
    search(at, window, &|_, _| 0, &|_, _, p| wanted(p), open)
}

/// The search behind both. Steps are counted from the start.
fn search(
    at: P2,
    window: Window,
    guess: &impl Fn(i32, i32) -> u32,
    is_end: &impl Fn(i32, i32, P2) -> bool,
    open: &impl Fn(P2) -> bool,
) -> Option<Vec<P2>> {
    let Window { step_m, half } = window;
    let nx = 2 * half[0] + 1;
    let index = |x: i32, y: i32| ((y + half[1]) * nx + x + half[0]) as usize;
    let steps = |i: usize| (i as i32 % nx - half[0], i as i32 / nx - half[1]);
    let place = |(x, y): (i32, i32)| [at[0] + step_m * f64::from(x), at[1] + step_m * f64::from(y)];
    let start = index(0, 0);
    let mut cost = vec![u32::MAX; (nx * (2 * half[1] + 1)) as usize];
    let mut from = vec![u32::MAX; cost.len()];
    let mut queue = BinaryHeap::from([Reverse((guess(0, 0), start))]);
    cost[start] = 0;
    while let Some(Reverse((sum, i))) = queue.pop() {
        let (x, y) = steps(i);
        if is_end(x, y, place((x, y))) {
            let mut way = vec![place((x, y))];
            let mut k = from[i];
            while k != u32::MAX {
                way.push(place(steps(k as usize)));
                k = from[k as usize];
            }
            way.reverse();
            return Some(way);
        }
        if sum > cost[i] + guess(x, y) {
            continue;
        }
        for (dx, dy) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ] {
            let (px, py) = (x + dx, y + dy);
            if px.abs() > half[0] || py.abs() > half[1] {
                continue;
            }
            let j = index(px, py);
            let next = cost[i] + if dx * dy == 0 { 10 } else { 14 };
            let p = place((px, py));
            if next < cost[j] && (is_end(px, py, p) || open(p)) {
                (cost[j], from[j]) = (next, i as u32);
                queue.push(Reverse((next + guess(px, py), j)));
            }
        }
    }
    None
}

/// Leaves out the points between which a straight line stays on open floor.
pub(crate) fn pull_straight(way: &[P2], open: &impl Fn(P2) -> bool) -> Vec<P2> {
    let clear = |a: P2, b: P2| dist(a, b) < 0.2 || samples(a, b, 0.1).skip(1).all(open);
    let mut out: Vec<P2> = way.iter().take(1).copied().collect();
    let mut at = 0;
    while at + 1 < way.len() {
        let far = (at + 2..way.len()).take_while(|k| clear(way[at], way[*k]));
        at = far.last().unwrap_or(at + 1);
        out.push(way[at]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wall at x = 1 with a door at y = 2 to 3.
    fn wall(p: P2) -> bool {
        !((0.9..1.1).contains(&p[0]) && !(2.0..=3.0).contains(&p[1]))
    }

    const HALL: Window = Window {
        step_m: 0.1,
        half: [50, 50],
    };

    #[test]
    fn it_goes_through_the_door_and_no_longer_than_needed() {
        let way = find_way([0.0, 0.0], [2.0, 0.0], HALL, &wall).unwrap_or_default();
        assert_eq!((way[0], way[way.len() - 1]), ([0.0, 0.0], [2.0, 0.0]));
        assert!(way.iter().all(|p| wall(*p)));
        let straight = pull_straight(&way, &wall);
        let length: f64 = straight.windows(2).map(|w| dist(w[0], w[1])).sum();
        // By hand: up to the corner of the door at (0.9, 2) and (1.1, 2) and down.
        let least = 2.0 * 0.9_f64.hypot(2.0) + 0.2;
        // A corner may be cut a little, because lines are checked every 0.1 m.
        assert!(length > least - 0.1 && length < least * 1.08, "{length}");
        assert!(straight.len() < 8, "{straight:?}");
    }

    #[test]
    fn the_nearest_wanted_point_is_found_round_the_corner() {
        // Everything beyond the wall is wanted. The door is the only way there.
        let way = find_nearest([0.0, 0.0], HALL, &|p| p[0] >= 1.1, &wall).unwrap_or_default();
        let end = way[way.len() - 1];
        assert!((end[0] - 1.1).abs() < 0.11 && end[1] > 1.95, "{end:?}");
        assert!(way.iter().all(|p| wall(*p)));
        assert_eq!(find_nearest([0.0, 0.0], HALL, &|p| p[0] > 9.0, &wall), None);
    }

    #[test]
    fn a_shut_door_means_no_way() {
        let shut = |p: P2| !(0.9..1.1).contains(&p[0]);
        assert_eq!(find_way([0.0, 0.0], [2.0, 0.0], HALL, &shut), None);
        assert_eq!(find_way([0.0, 0.0], [9.0, 0.0], HALL, &wall), None);
    }
}
