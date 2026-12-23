//! Stores the floor grid as runs. A hall has up to a million cells, and most
//! neighbours are alike.

use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::types::{Cell, FloorGrid};

/// Largest grid that is read back, cells. A 200 x 200 m hall at 5 cm.
const MAX_CELLS: usize = 16_000_000;

#[derive(Serialize, Deserialize)]
struct Packed {
    cell_m: f64,
    origin: [f64; 2],
    nx: usize,
    ny: usize,
    /// `[code, count]` with 0 = unknown, 1 = free, 2 = occupied.
    cells: Vec<[usize; 2]>,
    /// `[top in whole centimetres, count]`.
    top_cm: Vec<[usize; 2]>,
}

fn pack(values: impl Iterator<Item = usize>) -> Vec<[usize; 2]> {
    let mut runs: Vec<[usize; 2]> = Vec::new();
    for v in values {
        match runs.last_mut() {
            Some(run) if run[0] == v => run[1] += 1,
            _ => runs.push([v, 1]),
        }
    }
    runs
}

/// `None` when the runs do not add up to exactly `len` values.
fn unpack(runs: &[[usize; 2]], len: usize) -> Option<Vec<usize>> {
    let total = runs.iter().try_fold(0usize, |n, r| n.checked_add(r[1]))?;
    (total == len).then(|| {
        runs.iter()
            .flat_map(|r| std::iter::repeat_n(r[0], r[1]))
            .collect()
    })
}

impl Serialize for FloorGrid {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Packed {
            cell_m: self.cell_m,
            origin: self.origin,
            nx: self.nx,
            ny: self.ny,
            cells: pack(self.cells.iter().map(|c| match c {
                Cell::Unknown => 0,
                Cell::Free => 1,
                Cell::Occupied => 2,
            })),
            top_cm: pack(self.top_m.iter().map(|t| (t * 100.0).round() as usize)),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for FloorGrid {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let p = Packed::deserialize(d)?;
        let len =
            p.nx.checked_mul(p.ny)
                .filter(|n| *n <= MAX_CELLS)
                .ok_or_else(|| D::Error::custom("the floor grid is too large"))?;
        let short = || D::Error::custom("the floor grid does not have width x height cells");
        let cells = unpack(&p.cells, len)
            .ok_or_else(short)?
            .into_iter()
            .map(|c| match c {
                0 => Ok(Cell::Unknown),
                1 => Ok(Cell::Free),
                2 => Ok(Cell::Occupied),
                _ => Err(D::Error::custom("unknown kind of floor cell")),
            })
            .collect::<Result<_, _>>()?;
        let top_m = unpack(&p.top_cm, len)
            .ok_or_else(short)?
            .into_iter()
            .map(|t| t as f32 / 100.0)
            .collect();
        Ok(Self {
            cell_m: p.cell_m,
            origin: p.origin,
            nx: p.nx,
            ny: p.ny,
            cells,
            top_m,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_real_map_comes_back_and_takes_little_room() {
        let grid = crate::scene::truth_layout(&crate::scene::bottling_plant()).grid;
        let json = serde_json::to_string(&grid).unwrap();
        assert!(json.len() < grid.cells.len() / 4, "{} bytes", json.len());
        let back: FloorGrid = serde_json::from_str(&json).unwrap();
        assert_eq!(back.cells, grid.cells);
        assert!(
            back.top_m
                .iter()
                .zip(&grid.top_m)
                .all(|(a, b)| (a - b).abs() <= 0.0051)
        );
    }

    #[test]
    fn a_grid_that_does_not_add_up_is_refused() {
        let head = r#""cell_m":0.05,"origin":[0,0]"#;
        for body in [
            r#""nx":2,"ny":2,"cells":[[1,3]],"top_cm":[[0,4]]"#,
            r#""nx":2,"ny":2,"cells":[[7,4]],"top_cm":[[0,4]]"#,
            r#""nx":9999999999,"ny":9999999999,"cells":[],"top_cm":[]"#,
            r#""nx":1,"ny":1,"cells":[[1,18446744073709551615],[1,2]],"top_cm":[[0,1]]"#,
        ] {
            assert!(serde_json::from_str::<FloorGrid>(&format!("{{{head},{body}}}")).is_err());
        }
    }
}
