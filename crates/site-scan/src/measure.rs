//! Turns a layout into a list of sizes, and puts corrected sizes back.

use crate::types::{Cell, Layout, MeasureKind, MeasureStatus, Measurement, Obb, Rect};

/// Error of a single edge or height in the map: about one grid cell.
fn local_sigma_m(layout: &Layout) -> f64 {
    layout.grid.cell_m
}

/// Turns `goods_door` into `Goods door`.
pub(crate) fn words(id: &str) -> String {
    let text = id.replace('_', " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => text,
    }
}

fn thing_name(layout: &Layout, id: &str) -> String {
    match id.strip_prefix("wall:") {
        Some(side) => format!("the {side} wall"),
        None => layout
            .station(id)
            .map_or_else(|| id.to_owned(), |s| s.label.clone()),
    }
}

/// Every size in the layout with its uncertainty: a shared scale error of
/// `scale_sigma` (relative) plus about one cell of its own.
pub fn measure(layout: &Layout, scale_sigma: f64) -> Vec<Measurement> {
    let local = local_sigma_m(layout);
    let mut out = Vec::new();
    let mut push = |id: String, kind, subject: &str, label: String, value_m: f64, line| {
        out.push(Measurement {
            id,
            kind,
            subject: subject.to_owned(),
            label,
            value_m,
            sigma_m: (scale_sigma * value_m).hypot(local),
            line,
            status: MeasureStatus::Proposed,
        });
    };
    let (lo, hi) = (layout.bounds.min, layout.bounds.max);
    for (side, ends) in hall_sides(&layout.bounds)
        .into_iter()
        .zip([["wall:west", "wall:east"], ["wall:south", "wall:north"]])
    {
        // Only a hall side that ends in walls on both ends can be checked with a tape.
        if ends.iter().all(|w| layout.wall_seen(w)) {
            push(
                side.id,
                side.kind,
                "room",
                side.label,
                side.value_m,
                side.line,
            );
        }
    }
    if let Some(h) = layout.ceiling_m {
        let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        push(
            "room:ceiling".into(),
            MeasureKind::CeilingHeight,
            "room",
            "Clear height under the roof".into(),
            h,
            [[c[0], c[1], 0.0], [c[0], c[1], h]],
        );
    }
    for s in &layout.stations {
        let f = &s.footprint;
        let up = |p: [f64; 2], z: f64| [p[0], p[1], z];
        let [l, w] = f.half;
        push(
            format!("station:{}:length", s.id),
            MeasureKind::StationLength,
            &s.id,
            format!("Length of {}", s.label),
            2.0 * l,
            [up(f.at(-l, -w), s.height_m), up(f.at(l, -w), s.height_m)],
        );
        push(
            format!("station:{}:width", s.id),
            MeasureKind::StationWidth,
            &s.id,
            format!("Width of {}", s.label),
            2.0 * w,
            [up(f.at(l, -w), s.height_m), up(f.at(l, w), s.height_m)],
        );
        // A marked floor area has no height to measure.
        if s.height_m > 0.0 {
            push(
                format!("station:{}:height", s.id),
                MeasureKind::StationHeight,
                &s.id,
                format!("Height of {}", s.label),
                s.height_m,
                [up(f.at(l, -w), 0.0), up(f.at(l, -w), s.height_m)],
            );
        }
    }
    for g in &layout.gaps {
        let [a, b] = [&g.between[0], &g.between[1]].map(|id| thing_name(layout, id));
        push(
            format!("gap:{}:width", g.id),
            MeasureKind::GapWidth,
            &g.id,
            format!("Gap between {a} and {b}"),
            g.width_m,
            [[g.a[0], g.a[1], 0.0], [g.b[0], g.b[1], 0.0]],
        );
    }
    for d in &layout.doors {
        push(
            format!("door:{}:width", d.id),
            MeasureKind::DoorWidth,
            &d.id,
            format!("Width of {}", words(&d.id)),
            d.width_m(),
            [[d.a[0], d.a[1], 0.0], [d.b[0], d.b[1], 0.0]],
        );
    }
    out
}

/// One side of the hall as a size.
pub(crate) struct HallSide {
    pub id: String,
    pub kind: MeasureKind,
    pub label: String,
    pub value_m: f64,
    pub line: [[f64; 3]; 2],
}

/// The hall's sides along `x` and along `y`. The longer one is called the length.
pub(crate) fn hall_sides(bounds: &Rect) -> [HallSide; 2] {
    let (lo, hi, size) = (bounds.min, bounds.max, bounds.size());
    let x_is_longer = size[0] >= size[1];
    let side = |longer: bool, value_m: f64, end: [f64; 2]| {
        let (id, kind, label) = if longer {
            ("room:length", MeasureKind::RoomLength, "Length of the hall")
        } else {
            ("room:width", MeasureKind::RoomWidth, "Width of the hall")
        };
        HallSide {
            id: id.into(),
            kind,
            label: label.into(),
            value_m,
            line: [[lo[0], lo[1], 0.0], [end[0], end[1], 0.0]],
        }
    };
    [
        side(x_is_longer, size[0], [hi[0], lo[1]]),
        side(!x_is_longer, size[1], [lo[0], hi[1]]),
    ]
}

fn stretch(p: &mut [f64; 2], s: f64) {
    p[0] *= s;
    p[1] *= s;
}

/// The same layout with every length multiplied by `s`.
pub(crate) fn rescale(layout: &Layout, s: f64) -> Layout {
    let mut out = layout.clone();
    stretch(&mut out.bounds.min, s);
    stretch(&mut out.bounds.max, s);
    out.ceiling_m = out.ceiling_m.map(|h| h * s);
    for st in &mut out.stations {
        let Obb { center, half, .. } = &mut st.footprint;
        stretch(center, s);
        stretch(half, s);
        st.height_m *= s;
        st.work_height_m = st.work_height_m.map(|h| h * s);
    }
    for d in &mut out.doors {
        stretch(&mut d.a, s);
        stretch(&mut d.b, s);
        d.height_m = d.height_m.map(|h| h * s);
    }
    for g in &mut out.gaps {
        stretch(&mut g.a, s);
        stretch(&mut g.b, s);
        g.width_m *= s;
    }
    out.grid.cell_m *= s;
    stretch(&mut out.grid.origin, s);
    for (top, cell) in out.grid.top_m.iter_mut().zip(&out.grid.cells) {
        if *cell == Cell::Occupied {
            *top *= s as f32;
        }
    }
    out
}

/// Moves two end points about their middle until they are `len` apart.
fn respan(a: &mut [f64; 2], b: &mut [f64; 2], len: f64) {
    let now = (b[0] - a[0]).hypot(b[1] - a[1]);
    if now <= 0.0 {
        return;
    }
    let grow = 0.5 * (len / now - 1.0);
    for axis in 0..2 {
        let d = (b[axis] - a[axis]) * grow;
        a[axis] -= d;
        b[axis] += d;
    }
}

/// Writes a size the owner measured into the layout. The hall outline and the
/// grid keep the fitted scale, which already includes that measurement.
pub(crate) fn put_back(layout: &mut Layout, m: &Measurement) {
    let v = m.value_m;
    let station = layout.stations.iter_mut().find(|s| s.id == m.subject);
    match (m.kind, station) {
        (MeasureKind::StationLength, Some(s)) => s.footprint.half[0] = v / 2.0,
        (MeasureKind::StationWidth, Some(s)) => s.footprint.half[1] = v / 2.0,
        (MeasureKind::StationHeight, Some(s)) => s.height_m = v,
        (MeasureKind::CeilingHeight, _) => layout.ceiling_m = Some(v),
        (MeasureKind::GapWidth, _) => {
            if let Some(g) = layout.gaps.iter_mut().find(|g| g.id == m.subject) {
                respan(&mut g.a, &mut g.b, v);
                g.width_m = v;
            }
        }
        (MeasureKind::DoorWidth, _) => {
            if let Some(d) = layout.doors.iter_mut().find(|d| d.id == m.subject) {
                respan(&mut d.a, &mut d.b, v);
            }
        }
        _ => {}
    }
}
