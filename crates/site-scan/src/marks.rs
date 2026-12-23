//! Measuring a hall from photos that the owner marks by hand.
//!
//! This works today with any phone or CCTV picture. The owner tapes a rectangle on
//! the floor, takes a photo at a slant, and taps the four corners. That ties the
//! picture to the floor. Then they tap the corners where each machine meets the
//! floor, one point at its top, the doors, and draw round the clear floor. The
//! geometry gives the sizes. No depth model is involved, and nothing is guessed: floor
//! nobody drew round stays unknown.
//!
//! # How sure the sizes are
//!
//! A tap misses by about 2 pixels in a picture 1280 wide, and a tape mark on the
//! floor by about a centimetre. Both are carried through to every size to first
//! order: each independent error is pushed by one standard deviation, and the moves
//! it causes are added up as squares. Errors of the camera are shared by all things
//! in one photo and are kept apart from errors of single taps, so a gap between two
//! neighbours isn't charged twice. Marks that fit worse than such slips explain make
//! everything read from that photo less sure.
//!
//! In simulated halls 95 of 100 gaps came out within 11 cm where the camera was within
//! 5 m, within 9 to 22 cm up to 10 m, and within 46 cm beyond that. Depth is what goes
//! wrong, not width or height. It gets worse much faster than the distance grows, and from 1.6 m it is
//! about one and a half times as bad as from 3.5 m. No photo showed much more than
//! half of the clear floor, from any height, so a whole hall takes several: three for
//! 10 x 8 m, and eight for 24 x 16 m full of machines.
//!
//! # What still has to be checked
//!
//! The scale comes from the lengths taped on the floor, so those count as one tape
//! reading in the [`ScanSession`], however many marks there are: they can't check
//! themselves. One more taped length, which the photo had to work out, is needed for
//! every photo. If it disagrees, nobody can tell which of the two is wrong, and
//! both are named.
//!
//! # What it can't do
//!
//! Lines that are straight in the hall must be straight in the picture. Phones see to
//! that, and wide CCTV cameras often don't: their marks have to go through
//! [`Intrinsics::undistort_point`] first. A strong bend is refused, but a mild one,
//! where the corners of the picture are off by a twentieth of its width, is not
//! noticed and makes sizes wrong by more than they claim. The picture must not be
//! cropped off centre. The floor must be flat and level. A machine is taken as an
//! upright box, and floor is only as clear as the person who drew round it says.

mod error;
mod view;

use std::collections::{BTreeMap, BTreeSet};

pub use self::error::MarkError;
use self::view::{Doubt, Placed, View};
use crate::camera::Intrinsics;
use crate::footprint::hull;
use crate::layout::find_gaps;
use crate::math;
use crate::measure::{hall_sides, measure, words};
use crate::scene::CELL_M;
use crate::session::{MAX_CHECK_SIGMA, Marked, ScanSession, SizeNote, TAPE_SIGMA_M};
use crate::types::{
    Cell, Door, FloorGrid, Gap, Layout, MeasureKind, MeasureStatus, Measurement, Obb, Provenance,
    Rect, Station, StationKind,
};

type P2 = [f64; 2];

/// Photos of one hall, marked by hand. All floor positions are in one set of
/// coordinates in metres, chosen by the owner, with `y` to the left of `x` as on a map.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct PhotoScan {
    pub site: String,
    pub photos: Vec<Photo>,
    /// The hall from wall to wall, taped by the owner. Without it the map ends where
    /// the marks end, and no distance to a wall is worked out.
    #[cfg_attr(feature = "serde", serde(default))]
    pub hall: Option<Rect>,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct Photo {
    pub id: String,
    /// Size of the picture the pixels below refer to.
    pub width: u32,
    pub height: u32,
    #[cfg_attr(feature = "serde", serde(default))]
    pub lens: Lens,
    /// At least four, best spread over the whole floor that matters. The simplest
    /// are the corners of a rectangle whose two sides were taped.
    pub floor_marks: Vec<FloorMark>,
    /// Outline, in pixels, of floor that is clear to walk and drive on. It is taken
    /// as drawn, so it should stay on the safe side of anything not marked as a
    /// thing. Floor behind a marked thing doesn't count, since the photo can't show it.
    /// A photo with clear floor needs a thing or a door too, for a tape to check it by.
    #[cfg_attr(feature = "serde", serde(default))]
    pub free_floor: Vec<[f64; 2]>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub things: Vec<ThingMark>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub doors: Vec<DoorMark>,
    /// The lowest beam, duct or light under the roof.
    #[cfg_attr(feature = "serde", serde(default))]
    pub ceiling: Option<HeightMark>,
}

/// What is known about the camera's lens.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Lens {
    /// Worked out from the floor marks. Needs a picture taken at a slant.
    #[default]
    Unknown,
    /// Degrees across the picture, from a data sheet. Trusted to 3 percent.
    HorizontalFovDeg(f64),
    /// From a calibration of this camera. Trusted to half a percent. The marks must
    /// be straightened with the same calibration.
    Known(Intrinsics),
}

/// A spot on the floor whose place was taped.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct FloorMark {
    pub pixel: [f64; 2],
    pub floor_m: [f64; 2],
}

/// A machine, rack or tank, taken as an upright box.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct ThingMark {
    pub id: String,
    pub label: String,
    pub kind: StationKind,
    #[cfg_attr(feature = "serde", serde(default))]
    pub stage: Option<u32>,
    /// Height at which goods enter or leave, measured or known by the owner.
    #[cfg_attr(feature = "serde", serde(default))]
    pub work_height_m: Option<f64>,
    /// Three visible corners where it meets the floor, or all four, in order round it.
    pub base: Vec<[f64; 2]>,
    /// The point straight above `base[top_over]`. A pallet spot is flat, so there it
    /// is not looked at.
    pub top: [f64; 2],
    #[cfg_attr(feature = "serde", serde(default))]
    pub top_over: usize,
}

/// A door: its two posts, tapped where the wall meets the floor.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct DoorMark {
    pub id: String,
    pub a: [f64; 2],
    pub b: [f64; 2],
    #[cfg_attr(feature = "serde", serde(default))]
    pub is_exit: bool,
}

/// Something overhead, and the spot on the floor straight below it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
pub struct HeightMark {
    pub base: [f64; 2],
    pub top: [f64; 2],
}

/// How well one photo could be tied to the floor.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PhotoReport {
    pub id: String,
    /// Lens angle across the picture, and its error, one standard deviation.
    pub hfov_deg: f64,
    pub hfov_sigma_deg: f64,
    pub camera_height_m: f64,
    pub camera_height_sigma_m: f64,
    /// How far the floor marks land from where they were tapped. With only four
    /// marks this is always small and proves little.
    pub marks_rms_px: f64,
}

/// How well one thing's marks fit an upright box.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ThingReport {
    pub id: String,
    pub photo: String,
    /// How far the tapped corners were from a right angle, degrees.
    pub off_square_deg: f64,
    /// How far the box had to be moved off the taps, root mean square.
    pub miss_px: f64,
}

/// The map read from marked photos. It is for showing until the owner has checked it:
/// go on with [`MarkedScan::session`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct MarkedScan {
    pub layout: Layout,
    pub photos: Vec<PhotoReport>,
    pub things: Vec<ThingReport>,
    #[cfg_attr(feature = "serde", serde(skip))]
    marked: Marked,
}

impl MarkedScan {
    /// Opens the session in which the owner checks the sizes. It knows the error of
    /// every single size, and that the lengths on the floor were taped already.
    ///
    /// Don't build one with [`ScanSession::new`] from [`Self::layout`]: that would
    /// treat all sizes as equally good.
    pub fn session(&self) -> ScanSession {
        ScanSession::from_marked(self.layout.clone(), self.marked.clone())
    }
}

const MODEL: &str = "sizes marked by hand on a photo";
const MAX_SIDE_M: f64 = 200.0;
/// Corners this far off a right angle need another reason than a shaky tap.
const MAX_OFF_SQUARE_DEG: f64 = 12.0;
/// A top may lean this far off the upright, as a share of the height.
const MAX_LEAN: f64 = 0.25;
const MIN_SIDE_M: f64 = 0.05;
/// The three corners must span at least this many tapping errors across.
const MIN_DEPTH_TAPS: f64 = 4.0;
/// A mark may be this far off or through a wall, besides its own error.
const MAX_OFF_WALL_M: f64 = 0.3;
/// Unknown cells round a map without walls, which mark its edge as no wall.
const OPEN_EDGE_CELLS: usize = 2;

struct Thing {
    station: Station,
    /// Centre `x` and `y`, length, width, yaw, height.
    placed: Placed<6>,
    photo: usize,
}

impl Thing {
    /// Doubt of the distance along `n` of the point `p` on the outline.
    fn edge_doubt(&self, p: P2, n: P2) -> Doubt {
        let f = &self.station.footprint;
        let [u, v] = f.axes();
        let at = f.local(p);
        let along = |a: P2| a[0] * n[0] + a[1] * n[1];
        self.placed.doubt(&[
            n[0],
            n[1],
            along(u) * at[0] / (2.0 * f.half[0]),
            along(v) * at[1] / (2.0 * f.half[1]),
            along([f.center[1] - p[1], p[0] - f.center[0]]),
            0.0,
        ])
    }

    /// How far the ends and the long sides may be off, one standard deviation.
    fn edge_sigmas(&self) -> [f64; 2] {
        let f = &self.station.footprint;
        f.axes().map(|n| {
            let off = f.corners().map(|c| self.edge_doubt(c, n).sigma());
            off.into_iter().fold(0.0, f64::max)
        })
    }

    /// Whether it stands in the hall, give or take its own error. A thing against a
    /// wall often comes out a few centimetres into the wall. It is left there, because
    /// its front was tapped and its back worked out, and only the front matters.
    fn stands_in(&self, hall: &Rect) -> bool {
        let reach = self.station.footprint.bounding_rect();
        (0..2).all(|axis| {
            let n = [[1.0, 0.0], [0.0, 1.0]][axis];
            let corners = self.station.footprint.corners();
            let off = corners.map(|c| self.edge_doubt(c, n).sigma());
            let limit = MAX_OFF_WALL_M + 3.0 * off.into_iter().fold(0.0, f64::max);
            hall.min[axis] - reach.min[axis] < limit && reach.max[axis] - hall.max[axis] < limit
        })
    }
}

struct MarkedDoor {
    door: Door,
    posts: [Placed<2>; 2],
    photo: usize,
}

impl PhotoScan {
    /// Works out the map, or says which mark is wrong.
    pub fn read(&self) -> Result<MarkedScan, MarkError> {
        self.check()?;
        let views: Vec<View> = self
            .photos
            .iter()
            .enumerate()
            .map(|(i, p)| View::new(i, p))
            .collect::<Result<_, _>>()?;
        let blind =
            |p: &&Photo| !p.free_floor.is_empty() && p.things.is_empty() && p.doors.is_empty();
        if let Some(p) = self.photos.iter().find(blind) {
            return Err(MarkError::NothingToCheck {
                photo: p.id.clone(),
            });
        }
        let mut things = Vec::new();
        let mut reports = Vec::new();
        let mut doors = Vec::new();
        let mut ceiling: Option<(f64, Doubt, usize)> = None;
        for (photo, (p, view)) in self.photos.iter().zip(&views).enumerate() {
            for mark in &p.things {
                let (thing, report) = read_thing(view, photo, p, mark)?;
                if self.hall.is_some_and(|h| !thing.stands_in(&h)) {
                    return Err(MarkError::OutsideHall {
                        what: mark.label.clone(),
                    });
                }
                things.push(thing);
                reports.push(report);
            }
            for mark in &p.doors {
                doors.push(read_door(view, photo, p, mark, self.hall.as_ref())?);
            }
            if let Some(mark) = &p.ceiling {
                let (height, doubt) = read_ceiling(view, p, mark)?;
                if ceiling.as_ref().is_none_or(|c| height < c.0) {
                    ceiling = Some((height, doubt, photo));
                }
            }
        }
        let outlines = self.outlines(&views)?;
        let bounds = self.bounds(&outlines, &things, &doors)?;
        let mut grid = self.free_floor(&bounds, &views, &outlines, &things);
        let stations: Vec<Station> = things.iter().map(|t| t.station.clone()).collect();
        for s in &stations {
            grid.fill(&s.footprint, s.height_m);
        }
        if !grid.cells.contains(&Cell::Free) {
            return Err(MarkError::NoFreeFloor);
        }
        let mut gaps = find_gaps(&stations, &bounds, &grid);
        if self.hall.is_none() {
            // The map ends there, but nobody said there is a wall.
            gaps.retain(|g| !g.between[1].starts_with("wall:"));
        }
        for t in &things {
            blur_edge(
                &mut grid,
                &t.station.footprint,
                t.edge_sigmas().map(|s| 2.0 * s),
            );
        }
        let layout = Layout {
            site: self.site.clone(),
            provenance: Provenance::CameraModel {
                model: MODEL.to_owned(),
            },
            bounds,
            ceiling_m: ceiling.as_ref().map(|c| c.0),
            stations,
            doors: doors.iter().map(|d| d.door.clone()).collect(),
            gaps,
            grid,
        };
        let marked = Marked {
            sizes: self.notes(&layout, &things, &doors, ceiling)?,
            taped: self.taped(&views),
        };
        Ok(MarkedScan {
            layout,
            photos: self
                .photos
                .iter()
                .zip(&views)
                .map(|(p, view)| {
                    let (eye, sigma) = view.eye();
                    let hfov_deg = view.hfov_deg();
                    PhotoReport {
                        id: p.id.clone(),
                        hfov_deg,
                        hfov_sigma_deg: (view.lens_sigma() * hfov_deg.to_radians().sin())
                            .to_degrees(),
                        camera_height_m: eye[2],
                        camera_height_sigma_m: sigma,
                        marks_rms_px: view.marks_rms_px(p),
                    }
                })
                .collect(),
            things: reports,
            marked,
        })
    }

    fn check(&self) -> Result<(), MarkError> {
        if self.photos.is_empty() {
            return Err(MarkError::NoPhotos);
        }
        if let Some(h) = &self.hall
            && !h.size().iter().all(|s| (1.0..=MAX_SIDE_M).contains(s))
        {
            return Err(MarkError::BadHall);
        }
        let photos = self.photos.iter().map(|p| &p.id);
        let things = self.photos.iter().flat_map(|p| &p.things).map(|t| &t.id);
        let doors = self.photos.iter().flat_map(|p| &p.doors).map(|d| &d.id);
        unique(photos)?;
        unique(things)?;
        unique(doors)?;
        self.photos.iter().try_for_each(check_photo)
    }

    /// The clear floor of each photo, in metres. Empty where none was drawn.
    fn outlines(&self, views: &[View]) -> Result<Vec<Vec<P2>>, MarkError> {
        let one = |(p, view): (&Photo, &View)| {
            p.free_floor
                .iter()
                .map(|px| on_floor(view, p, *px, "the edge of the clear floor"))
                .collect()
        };
        self.photos.iter().zip(views).map(one).collect()
    }

    fn bounds(
        &self,
        outlines: &[Vec<P2>],
        things: &[Thing],
        doors: &[MarkedDoor],
    ) -> Result<Rect, MarkError> {
        if let Some(hall) = self.hall {
            return Ok(hall);
        }
        let corners = things.iter().flat_map(|t| t.station.footprint.corners());
        let posts = doors.iter().flat_map(|d| [d.door.a, d.door.b]);
        let (mut min, mut max) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in outlines
            .iter()
            .flatten()
            .copied()
            .chain(corners)
            .chain(posts)
        {
            for axis in 0..2 {
                min[axis] = min[axis].min(p[axis]);
                max[axis] = max[axis].max(p[axis]);
            }
        }
        if !min[0].is_finite() {
            return Err(MarkError::NoFreeFloor);
        }
        let pad = OPEN_EDGE_CELLS as f64 * CELL_M;
        let bounds = Rect {
            min: min.map(|v| v - pad),
            max: max.map(|v| v + pad),
        };
        if bounds.size().iter().any(|s| *s > MAX_SIDE_M) {
            // Only a mark close to the horizon reaches this far.
            let far = |o: &Vec<P2>| o.iter().any(|p| p[0].hypot(p[1]) > MAX_SIDE_M / 2.0);
            let photo = outlines.iter().position(far).unwrap_or(0);
            return Err(MarkError::AboveHorizon {
                photo: self.photos[photo].id.clone(),
                what: "the edge of the clear floor".into(),
            });
        }
        Ok(bounds)
    }

    /// Floor that someone drew round and that the photo really shows.
    fn free_floor(
        &self,
        bounds: &Rect,
        views: &[View],
        outlines: &[Vec<P2>],
        things: &[Thing],
    ) -> FloorGrid {
        let size = bounds.size();
        let nx = (size[0] / CELL_M).round().max(1.0) as usize;
        let ny = (size[1] / CELL_M).round().max(1.0) as usize;
        let mut grid = FloorGrid {
            cell_m: CELL_M,
            origin: bounds.min,
            nx,
            ny,
            cells: vec![Cell::Unknown; nx * ny],
            top_m: vec![0.0; nx * ny],
        };
        for (view, outline) in views.iter().zip(outlines) {
            let mut seen = vec![false; nx * ny];
            for_cells_inside(&grid, outline, |i| seen[i] = true);
            for t in things {
                let hidden = hidden_behind(&t.station, view.eye().0);
                for_cells_inside(&grid, &hidden, |i| seen[i] = false);
            }
            for (cell, seen) in grid.cells.iter_mut().zip(seen) {
                if seen {
                    *cell = Cell::Free;
                }
            }
        }
        if self.hall.is_none() {
            for (i, cell) in grid.cells.iter_mut().enumerate() {
                let (x, y) = (i % nx, i / nx);
                if [x, nx - 1 - x, y, ny - 1 - y]
                    .iter()
                    .any(|d| *d < OPEN_EDGE_CELLS)
                {
                    *cell = Cell::Unknown;
                }
            }
        }
        grid
    }

    /// Own error of every size on the map, and the photos it was read from.
    fn notes(
        &self,
        layout: &Layout,
        things: &[Thing],
        doors: &[MarkedDoor],
        ceiling: Option<(f64, Doubt, usize)>,
    ) -> Result<BTreeMap<String, SizeNote>, MarkError> {
        let thing = |id: &str| things.iter().find(|t| t.station.id == id);
        let own = |id: &str, i: usize| {
            let mut slope = [0.0; 6];
            slope[i] = 1.0;
            thing(id).map(|t| (t.placed.doubt(&slope).sigma(), vec![t.photo]))
        };
        let mut notes = BTreeMap::new();
        let mut best = f64::INFINITY;
        for m in measure(layout, 0.0) {
            let found = match m.kind {
                MeasureKind::StationLength => own(&m.subject, 2),
                MeasureKind::StationWidth => own(&m.subject, 3),
                MeasureKind::StationHeight => own(&m.subject, 5),
                MeasureKind::CeilingHeight => ceiling.as_ref().map(|c| (c.1.sigma(), vec![c.2])),
                MeasureKind::GapWidth => {
                    let gap = layout.gap(&m.subject);
                    gap.map(|g| gap_sigma(g, thing))
                }
                MeasureKind::DoorWidth => doors.iter().find(|d| d.door.id == m.subject).map(|d| {
                    let n = [0, 1].map(|i| (d.door.b[i] - d.door.a[i]) / m.value_m);
                    let [a, b] = &d.posts;
                    let doubt = b.doubt(&n).minus(a.doubt(&n));
                    (doubt.sigma(), vec![d.photo])
                }),
                MeasureKind::RoomLength | MeasureKind::RoomWidth | MeasureKind::Reference => None,
            };
            let Some((sigma_m, photos)) = found else {
                continue;
            };
            best = best.min(sigma_m / m.value_m);
            let photos: BTreeSet<usize> = photos.into_iter().collect();
            let photos = photos.iter().map(|i| self.photos[*i].id.clone()).collect();
            notes.insert(m.id, SizeNote { sigma_m, photos });
        }
        if best.is_finite() && best > MAX_CHECK_SIGMA {
            return Err(MarkError::TooVague { share: best });
        }
        Ok(notes)
    }

    /// The lengths the owner taped before marking: two distances between floor marks
    /// in each photo, longest first, and the hall if it was given.
    fn taped(&self, views: &[View]) -> Vec<Measurement> {
        let taped = |id: String, kind, subject: &str, label: String, [a, b]: [P2; 2], scan: f64| {
            Measurement {
                id,
                kind,
                subject: subject.to_owned(),
                label,
                value_m: dist(a, b),
                sigma_m: TAPE_SIGMA_M,
                line: [[a[0], a[1], 0.0], [b[0], b[1], 0.0]],
                status: MeasureStatus::Corrected { scan_value_m: scan },
            }
        };
        let mut out = Vec::new();
        for (p, view) in self.photos.iter().zip(views) {
            let seen = |at: P2| {
                let mark = p.floor_marks.iter().find(|m| m.floor_m == at)?;
                view.floor_point(mark.pixel)
            };
            for (part, side) in ["length", "width"].into_iter().zip(reference_sides(p)) {
                let scan = match side.map(seen) {
                    [Some(a), Some(b)] => dist(a, b),
                    _ => dist(side[0], side[1]),
                };
                out.push(taped(
                    format!("reference:{}:{part}", p.id),
                    MeasureKind::Reference,
                    &p.id,
                    format!("Taped {part} on the floor in photo {}", p.id),
                    side,
                    scan,
                ));
            }
        }
        out.sort_by(|a, b| b.value_m.total_cmp(&a.value_m));
        if let Some(hall) = &self.hall {
            out.extend(hall_sides(hall).map(|s| Measurement {
                id: s.id,
                kind: s.kind,
                subject: "room".into(),
                label: s.label,
                value_m: s.value_m,
                sigma_m: TAPE_SIGMA_M,
                line: s.line,
                status: MeasureStatus::Corrected {
                    scan_value_m: s.value_m,
                },
            }));
        }
        out
    }
}

/// Error of the narrowest passage between two things, or a thing and a wall, and the
/// photos they were seen in.
fn gap_sigma<'a>(g: &Gap, thing: impl Fn(&str) -> Option<&'a Thing>) -> (f64, Vec<usize>) {
    let n = [0, 1].map(|i| (g.b[i] - g.a[i]) / dist(g.a, g.b));
    let things = [0, 1].map(|i| thing(&g.between[i]));
    let [a, b] = [(things[0], g.a), (things[1], g.b)].map(|(t, p)| match t {
        Some(t) => t.edge_doubt(p, n),
        // The owner taped the hall.
        None => Doubt::own(TAPE_SIGMA_M),
    });
    let photos = things.iter().flatten().map(|t| t.photo).collect();
    (b.minus(a).sigma(), photos)
}

fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn unique<'a>(ids: impl Iterator<Item = &'a String>) -> Result<(), MarkError> {
    let mut seen = BTreeSet::new();
    for id in ids {
        if id.trim().is_empty() || !seen.insert(id) {
            return Err(MarkError::SameName {
                id: id.trim().to_owned(),
            });
        }
    }
    Ok(())
}

fn check_photo(p: &Photo) -> Result<(), MarkError> {
    let bad = || MarkError::BadPhoto {
        photo: p.id.clone(),
    };
    let lens = match p.lens {
        Lens::Unknown => true,
        Lens::HorizontalFovDeg(deg) => (5.0..=170.0).contains(&deg),
        Lens::Known(k) => {
            let sizes = [k.fx, k.fy].iter().all(|f| f.is_finite() && *f > 0.0);
            let same = k.width == p.width as usize && k.height == p.height as usize;
            same && sizes && [k.cx, k.cy].iter().all(|c| c.is_finite())
        }
    };
    if p.width < 2 || p.height < 2 || !lens {
        return Err(bad());
    }
    if p.floor_marks
        .iter()
        .any(|m| !m.floor_m.iter().all(|v| v.is_finite()))
    {
        return Err(MarkError::MarksOnOneLine {
            photo: p.id.clone(),
        });
    }
    // Straightening the picture of a bent lens moves pixels past its edge.
    let spare = match p.lens {
        Lens::Known(_) => 0.5,
        _ => 0.0,
    };
    let inside = |px: &[f64; 2], what: &str| {
        let within = px.iter().zip([p.width, p.height]).all(|(at, size)| {
            // NaN is in no range, so it is refused here too.
            let size = f64::from(size);
            (-0.5 - spare * size..=size * (1.0 + spare)).contains(at)
        });
        if within {
            Ok(())
        } else {
            Err(MarkError::OutsidePicture {
                photo: p.id.clone(),
                what: what.to_owned(),
            })
        }
    };
    for (i, m) in p.floor_marks.iter().enumerate() {
        inside(&m.pixel, &format!("floor mark {}", i + 1))?;
    }
    for px in &p.free_floor {
        inside(px, "the edge of the clear floor")?;
    }
    for t in &p.things {
        if t.work_height_m
            .is_some_and(|h| !(0.0..=MAX_SIDE_M).contains(&h))
        {
            return Err(MarkError::BadWorkHeight {
                thing: t.label.clone(),
            });
        }
        for px in &t.base {
            inside(px, &format!("a corner of {}", t.label))?;
        }
        if t.kind != StationKind::PalletSpot {
            inside(&t.top, &format!("the top of {}", t.label))?;
        }
    }
    for d in &p.doors {
        inside(&d.a, &format!("door {}", d.id))?;
        inside(&d.b, &format!("door {}", d.id))?;
    }
    if let Some(c) = &p.ceiling {
        inside(&c.base, "the spot below the ceiling mark")?;
        inside(&c.top, "the ceiling mark")?;
    }
    Ok(())
}

fn on_floor(view: &View, p: &Photo, px: [f64; 2], what: &str) -> Result<P2, MarkError> {
    view.floor_point(px).ok_or_else(|| MarkError::AboveHorizon {
        photo: p.id.clone(),
        what: what.to_owned(),
    })
}

/// Height of a mark straight above a spot on the floor, after checking that it is
/// above it and doesn't lean.
fn upright(
    view: &View,
    foot: [f64; 2],
    at: P2,
    top: [f64; 2],
    what: &str,
) -> Result<f64, MarkError> {
    let below = || MarkError::TopBelowBase {
        what: what.to_owned(),
    };
    let height = view.height_above(foot, top).ok_or_else(below)?;
    if height <= MIN_SIDE_M {
        return Err(below());
    }
    let q = view.see([at[0], at[1], height]).ok_or_else(below)?;
    if dist(q, top) > 6.0 * view.tap_px() + MAX_LEAN * dist(q, foot) {
        return Err(MarkError::TopNotAbove {
            what: what.to_owned(),
        });
    }
    Ok(height)
}

/// Largest distance from a right angle at the corners that have both neighbours.
fn off_square_deg(corners: &[P2]) -> f64 {
    let n = corners.len();
    let middle = if n == 4 { 0..4 } else { 1..2 };
    middle
        .map(|i| {
            let (at, before, after) = (corners[i], corners[(i + n - 1) % n], corners[(i + 1) % n]);
            let [u, v] = [before, after].map(|p| [p[0] - at[0], p[1] - at[1]]);
            let turn = (u[0] * v[1] - u[1] * v[0]).atan2(u[0] * v[0] + u[1] * v[1]);
            (turn.abs().to_degrees() - 90.0).abs()
        })
        .fold(0.0, f64::max)
}

fn read_thing(
    view: &View,
    photo: usize,
    p: &Photo,
    mark: &ThingMark,
) -> Result<(Thing, ThingReport), MarkError> {
    let thing = || mark.label.clone();
    if !(3..=4).contains(&mark.base.len()) {
        return Err(MarkError::CornerCount {
            thing: thing(),
            got: mark.base.len(),
        });
    }
    let foot = *mark
        .base
        .get(mark.top_over)
        .ok_or_else(|| MarkError::NoSuchCorner {
            thing: thing(),
            top_over: mark.top_over,
        })?;
    let what = format!("a corner of {}", mark.label);
    let corners: Vec<P2> = mark
        .base
        .iter()
        .map(|px| on_floor(view, p, *px, &what))
        .collect::<Result<_, _>>()?;
    let too_small = || MarkError::TooSmall { what: thing() };
    if (1..corners.len()).any(|i| dist(corners[i - 1], corners[i]) < MIN_SIDE_M) {
        return Err(too_small());
    }
    // Seen almost edge-on, or tiny in the picture, a shaky hand decides its shape.
    let [a, b, c] = [mark.base[0], mark.base[1], mark.base[2]];
    let twice_area = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
    let longest = dist(a, b).max(dist(b, c)).max(dist(a, c));
    if twice_area < MIN_DEPTH_TAPS * view.tap_px() * longest {
        return Err(too_small());
    }
    let off_deg = off_square_deg(&corners);
    let not_square = || MarkError::NotSquare {
        thing: thing(),
        off_deg,
    };
    // The corner in the middle has the other two on its sides, so those two are the
    // ends of a diagonal.
    let [first, middle, last] = [corners[0], corners[1], corners[2]];
    let long = if dist(first, middle) > dist(middle, last) {
        first
    } else {
        last
    };
    let quarter = std::f64::consts::FRAC_PI_2;
    let angle = (long[1] - middle[1]).atan2(long[0] - middle[0]);
    let frame = Obb {
        center: [0, 1].map(|i| (first[i] + last[i]) / 2.0),
        half: [0.0; 2],
        yaw: angle - (angle / quarter).round() * quarter,
    };
    let signs: Vec<P2> = corners
        .iter()
        .map(|c| frame.local(*c).map(f64::signum))
        .collect();
    let fourth = corners.len() == 3 || signs[3] == signs[1].map(|s| -s);
    let shared = [0, 1].map(|i| signs[0][i] == signs[1][i]);
    if off_deg > 45.0 || shared[0] == shared[1] || !fourth {
        return Err(not_square());
    }
    let half = frame.local(first).map(f64::abs);
    let flat = mark.kind == StationKind::PalletSpot;
    let at = |x: &[f64], corner: usize, z: f64| {
        let [sx, sy] = signs[corner];
        let box_ = Obb {
            center: [x[0], x[1]],
            half: [x[2] / 2.0, x[3] / 2.0],
            yaw: x[4],
        };
        let q = box_.at(sx * box_.half[0], sy * box_.half[1]);
        [q[0], q[1], z]
    };
    let feet = |x: &[f64]| (0..signs.len()).map(|i| at(x, i, 0.0)).collect::<Vec<_>>();
    let [cx, cy] = frame.center;
    let (length, width) = (2.0 * half[0], 2.0 * half[1]);
    let (placed, taps) = if flat {
        let guess = [cx, cy, length, width, frame.yaw];
        let spot = view
            .place(guess, |x| feet(x), &mark.base)
            .ok_or_else(not_square)?;
        let [cx, cy, l, w, yaw] = spot.x;
        let rows: [[f64; 5]; 6] =
            std::array::from_fn(|i| std::array::from_fn(|j| f64::from(u8::from(i == j))));
        (
            spot.turned_into([cx, cy, l, w, yaw, 0.0], &rows),
            mark.base.len(),
        )
    } else {
        let height = upright(view, foot, corners[mark.top_over], mark.top, &mark.label)?;
        let guess = [cx, cy, length, width, frame.yaw, height];
        let mut taps = mark.base.clone();
        taps.push(mark.top);
        let points = |x: &[f64; 6]| {
            let mut all = feet(x);
            all.push(at(x, mark.top_over, x[5]));
            all
        };
        let placed = view.place(guess, points, &taps).ok_or_else(not_square)?;
        (placed, taps.len())
    };
    if off_deg > MAX_OFF_SQUARE_DEG && placed.chi2 > 16.0 {
        return Err(not_square());
    }
    let [cx, cy, length, width, yaw, height_m] = placed.x;
    if length < MIN_SIDE_M || width < MIN_SIDE_M {
        return Err(too_small());
    }
    let station = Station {
        id: mark.id.clone(),
        label: mark.label.clone(),
        kind: mark.kind,
        footprint: Obb {
            center: [cx, cy],
            half: [length / 2.0, width / 2.0],
            yaw,
        },
        height_m,
        work_height_m: mark.work_height_m.or(flat.then_some(0.0)),
        stage: mark.stage,
    };
    let report = ThingReport {
        id: mark.id.clone(),
        photo: p.id.clone(),
        off_square_deg: off_deg,
        miss_px: view.tap_px() * (placed.chi2 / taps as f64).sqrt(),
    };
    Ok((
        Thing {
            station,
            placed,
            photo,
        },
        report,
    ))
}

fn read_door(
    view: &View,
    photo: usize,
    p: &Photo,
    mark: &DoorMark,
    hall: Option<&Rect>,
) -> Result<MarkedDoor, MarkError> {
    let what = words(&mark.id);
    let post = |px: [f64; 2]| -> Result<Placed<2>, MarkError> {
        let at = on_floor(view, p, px, &format!("door {}", mark.id))?;
        view.place(at, |x| vec![[x[0], x[1], 0.0]], &[px])
            .ok_or_else(|| MarkError::TooSmall { what: what.clone() })
    };
    let mut posts = [post(mark.a)?, post(mark.b)?];
    if let Some(hall) = hall {
        // Distance off a wall, and the wall as a corner and a direction.
        let walls = hall.walls().map(|(_, [a, b])| {
            let len = dist(a, b);
            let along = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
            let off = |q: &Placed<2>| {
                let d = [q.x[0] - a[0], q.x[1] - a[1]];
                (d[0] * along[1] - d[1] * along[0]).abs()
            };
            (off(&posts[0]).max(off(&posts[1])), a, along, len)
        });
        let Some((off_m, a, along, len)) = walls.into_iter().min_by(|x, y| x.0.total_cmp(&y.0))
        else {
            return Err(MarkError::BadHall);
        };
        let across = [along[1], -along[0]];
        let own = posts
            .iter()
            .map(|q| q.doubt(&across).sigma())
            .fold(0.0, f64::max);
        if off_m > MAX_OFF_WALL_M + 3.0 * own {
            return Err(MarkError::DoorOffWall {
                door: mark.id.clone(),
                off_m,
            });
        }
        // The post stands somewhere on that wall, which is known better than any tap.
        let on_wall = |t: f64| [a[0] + along[0] * t, a[1] + along[1] * t];
        for (q, px) in posts.iter_mut().zip([mark.a, mark.b]) {
            let t = (q.x[0] - a[0]) * along[0] + (q.x[1] - a[1]) * along[1];
            let points = |x: &[f64; 1]| {
                let at = on_wall(x[0]);
                vec![[at[0], at[1], 0.0]]
            };
            let slid = view
                .place([t], points, &[px])
                .ok_or_else(|| MarkError::TooSmall { what: what.clone() })?;
            let at = on_wall(slid.x[0].clamp(0.0, len));
            *q = slid.turned_into(at, &[[along[0]], [along[1]]]);
        }
    }
    let (a, b) = (posts[0].x, posts[1].x);
    if dist(a, b) < MIN_SIDE_M {
        return Err(MarkError::TooSmall { what });
    }
    Ok(MarkedDoor {
        door: Door {
            id: mark.id.clone(),
            a,
            b,
            height_m: None,
            is_exit: mark.is_exit,
        },
        posts,
        photo,
    })
}

fn read_ceiling(view: &View, p: &Photo, mark: &HeightMark) -> Result<(f64, Doubt), MarkError> {
    let what = "the ceiling mark";
    let at = on_floor(view, p, mark.base, "the spot below the ceiling mark")?;
    let height = upright(view, mark.base, at, mark.top, what)?;
    let points = |x: &[f64; 3]| vec![[x[0], x[1], 0.0], [x[0], x[1], x[2]]];
    let placed = view
        .place([at[0], at[1], height], points, &[mark.base, mark.top])
        .ok_or_else(|| MarkError::TopNotAbove { what: what.into() })?;
    Ok((placed.x[2], placed.doubt(&[0.0, 0.0, 1.0])))
}

/// The longest distance between neighbours round the floor marks, and the longest
/// one that runs clearly another way.
fn reference_sides(p: &Photo) -> Vec<[P2; 2]> {
    let marks: Vec<P2> = p.floor_marks.iter().map(|m| m.floor_m).collect();
    let ring = hull(&marks);
    let mut sides: Vec<[P2; 2]> = (0..ring.len())
        .map(|i| [ring[i], ring[(i + 1) % ring.len()]])
        .collect();
    sides.sort_by(|a, b| dist(b[0], b[1]).total_cmp(&dist(a[0], a[1])));
    let way = |s: &[P2; 2]| [0, 1].map(|i| (s[1][i] - s[0][i]) / dist(s[0], s[1]));
    let Some(first) = sides.first().copied() else {
        return Vec::new();
    };
    let u = way(&first);
    let other = sides.iter().find(|s| {
        let v = way(s);
        (u[0] * v[0] + u[1] * v[1]).abs() < std::f64::consts::FRAC_1_SQRT_2
    });
    std::iter::once(first).chain(other.copied()).collect()
}

/// Floor that a thing covers or hides from a camera at `eye`.
fn hidden_behind(s: &Station, eye: math::V3) -> Vec<P2> {
    const FAR: f64 = 1e3;
    let corners = s.footprint.corners();
    if s.height_m <= 0.0 {
        return corners.to_vec();
    }
    // The shadow the thing would throw if the camera were a lamp.
    let reach = if eye[2] > s.height_m {
        (eye[2] / (eye[2] - s.height_m)).min(FAR)
    } else {
        FAR
    };
    let mut all = corners.to_vec();
    all.extend(corners.map(|c| [0, 1].map(|i| eye[i] + (c[i] - eye[i]) * reach)));
    hull(&all)
}

/// Calls `f` with every cell whose centre lies inside the outline.
fn for_cells_inside(grid: &FloorGrid, outline: &[P2], mut f: impl FnMut(usize)) {
    for iy in 0..grid.ny {
        let y = grid.center(0, iy)[1];
        let mut cuts: Vec<f64> = (0..outline.len())
            .filter_map(|i| {
                let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
                ((a[1] <= y) != (b[1] <= y))
                    .then(|| a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
            })
            .collect();
        cuts.sort_by(f64::total_cmp);
        for pair in cuts.chunks_exact(2) {
            let column = |x: f64| {
                let at = ((x - grid.origin[0]) / grid.cell_m - 0.5).ceil();
                at.clamp(0.0, grid.nx as f64) as usize
            };
            for ix in column(pair[0])..column(pair[1]) {
                f(iy * grid.nx + ix);
            }
        }
    }
}

/// Free cells within reach of a thing's ends and sides become unknown: its edge may
/// be there.
fn blur_edge(grid: &mut FloorGrid, footprint: &Obb, reach: P2) {
    let [l, w] = footprint.half;
    let grown = Obb {
        half: [l + reach[0], w + reach[1]],
        ..*footprint
    };
    let mut near = Vec::new();
    for_cells_inside(grid, &grown.corners(), |i| near.push(i));
    for i in near {
        if grid.cells[i] == Cell::Free {
            grid.cells[i] = Cell::Unknown;
        }
    }
}
