use serde_json::{Value, json};
use site_scan::types::{Cell, Layout};

/// The layout for a screen. The grid is only needed to show what no camera saw, so
/// unknown patches are sent as strips `[x0, y, x1]` in metres, one per grid row.
pub fn layout(l: &Layout) -> Value {
    let g = &l.grid;
    let mut strips: Vec<[f32; 3]> = Vec::new();
    for iy in 0..g.ny {
        let row = &g.cells[iy * g.nx..(iy + 1) * g.nx];
        let y = g.center(0, iy)[1] as f32;
        let mut from = None;
        for ix in 0..=g.nx {
            let unknown = row.get(ix) == Some(&Cell::Unknown);
            match (from, unknown) {
                (None, true) => from = Some(ix),
                (Some(start), false) => {
                    let edge = |i: usize| (g.origin[0] + i as f64 * g.cell_m) as f32;
                    strips.push([edge(start), y, edge(ix)]);
                    from = None;
                }
                _ => {}
            }
        }
    }
    json!({
        "site": l.site,
        "provenance": l.provenance,
        "bounds": l.bounds,
        "ceiling_m": l.ceiling_m,
        "stations": l.stations,
        "doors": l.doors,
        "gaps": l.gaps,
        "cell_m": g.cell_m,
        "unknown_strips": strips,
        "unknown_share": l.unknown_share(),
    })
}
