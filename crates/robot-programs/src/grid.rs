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
    let Window { step_m, half } = window;
    let (nx, ny) = (2 * half[0] + 1, 2 * half[1] + 1);
    let cell = |k: usize| ((goal[k] - at[k]) / step_m).round() as i32;
    let (gx, gy) = (cell(0) + half[0], cell(1) + half[1]);
    if gx < 0 || gy < 0 || gx >= nx || gy >= ny {
        return None;
    }
    let index = |x: i32, y: i32| (y * nx + x) as usize;
    let place = |i: usize| {
        let (x, y) = (i as i32 % nx - half[0], i as i32 / nx - half[1]);
        [at[0] + step_m * f64::from(x), at[1] + step_m * f64::from(y)]
    };
    // Tenths of a step still to go, at the least.
    let guess = |x: i32, y: i32| {
        let (dx, dy) = ((x - gx).unsigned_abs(), (y - gy).unsigned_abs());
        10 * dx.max(dy) + 4 * dx.min(dy)
    };
    let (start, end) = (index(half[0], half[1]), index(gx, gy));
    let mut cost = vec![u32::MAX; (nx * ny) as usize];
    let mut from = vec![u32::MAX; cost.len()];
    let mut queue = BinaryHeap::from([Reverse((guess(half[0], half[1]), start))]);
    cost[start] = 0;
    while let Some(Reverse((sum, i))) = queue.pop() {
        let (x, y) = (i as i32 % nx, i as i32 / nx);
        if i == end {
            let mut way = vec![goal];
            let mut k = from[end];
            while k != u32::MAX && k as usize != start {
                way.push(place(k as usize));
                k = from[k as usize];
            }
            way.push(at);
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
            if px < 0 || py < 0 || px >= nx || py >= ny {
                continue;
            }
            let j = index(px, py);
            let next = cost[i] + if dx * dy == 0 { 10 } else { 14 };
            if next < cost[j] && (j == end || open(place(j))) {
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
    fn a_shut_door_means_no_way() {
        let shut = |p: P2| !(0.9..1.1).contains(&p[0]);
        assert_eq!(find_way([0.0, 0.0], [2.0, 0.0], HALL, &shut), None);
        assert_eq!(find_way([0.0, 0.0], [9.0, 0.0], HALL, &wall), None);
    }
}
