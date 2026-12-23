//! The contract between the scan, the planner, the programs and the viewer.
//!
//! World frame: right-handed, metres, `z` up, floor at `z = 0`. `x`/`y` start
//! at the low corner of the mapped floor.

/// Where a number came from. It travels with every measurement so nothing
/// simulated or guessed can be shown as if it had been measured on site.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case", tag = "kind"))]
pub enum Provenance {
    /// Rendered from a made-up scene. No camera was involved.
    Simulated { scene: String },
    /// Depth estimated from real camera frames by the named model.
    CameraModel { model: String },
    /// Depth from a ranging sensor (LiDAR, RGB-D).
    RangeSensor { sensor: String },
    /// Typed in or imported by a person.
    Imported { source: String },
}

/// Axis-aligned rectangle on the floor.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Rect {
    pub min: [f64; 2],
    pub max: [f64; 2],
}

/// Oriented rectangle on the floor. `half` is half of (length, width), and
/// `yaw` turns the length axis from +x, in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Obb {
    pub center: [f64; 2],
    pub half: [f64; 2],
    pub yaw: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum StationKind {
    Machine,
    /// Machine with water or wash-down around it.
    WetMachine,
    Conveyor,
    Tank,
    /// Racking or stacked goods. Counts as combustible for charger siting.
    Storage,
    /// Floor area where a pallet is built or stands.
    PalletSpot,
    Office,
    /// Seen by the scan and not named by a person yet.
    Unlabelled,
}

/// One thing standing on the floor: a machine, a tank, a rack.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Station {
    pub id: String,
    pub label: String,
    pub kind: StationKind,
    pub footprint: Obb,
    /// Highest point above the floor.
    pub height_m: f64,
    /// Height at which goods enter or leave, when known.
    pub work_height_m: Option<f64>,
    /// Position in the production flow, 1 = first.
    pub stage: Option<u32>,
}

/// An opening in the outer wall.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Door {
    pub id: String,
    pub a: [f64; 2],
    pub b: [f64; 2],
    pub height_m: Option<f64>,
    /// People leave the building through it in an emergency.
    pub is_exit: bool,
}

/// The narrowest free passage between two things, or a thing and a wall.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Gap {
    pub id: String,
    /// Station id, or `"wall:north" | "wall:south" | "wall:east" | "wall:west"`.
    pub between: [String; 2],
    /// Narrowest points on either side.
    pub a: [f64; 2],
    pub b: [f64; 2],
    pub width_m: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Cell {
    /// No camera saw this patch. Never treated as free.
    Unknown,
    Free,
    Occupied,
}

/// Floor grid, row-major from the low corner: index = `iy * nx + ix`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FloorGrid {
    pub cell_m: f64,
    pub origin: [f64; 2],
    pub nx: usize,
    pub ny: usize,
    pub cells: Vec<Cell>,
    /// Top of whatever stands in the cell, metres. 0 where free or unknown.
    pub top_m: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Layout {
    pub site: String,
    pub provenance: Provenance,
    pub bounds: Rect,
    /// Lowest clear height seen under the roof, beams or lights.
    pub ceiling_m: Option<f64>,
    pub stations: Vec<Station>,
    pub doors: Vec<Door>,
    pub gaps: Vec<Gap>,
    pub grid: FloorGrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum MeasureKind {
    RoomLength,
    RoomWidth,
    CeilingHeight,
    StationLength,
    StationWidth,
    StationHeight,
    GapWidth,
    DoorWidth,
    /// A length taped on the floor before a photo was marked. The scale comes from it.
    Reference,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case", tag = "state"))]
pub enum MeasureStatus {
    /// Worked out by the scan, nobody has checked it.
    Proposed,
    /// The owner looked at it and said it is right.
    Confirmed,
    /// The owner measured it and gave this value instead.
    Corrected { scan_value_m: f64 },
    /// Not touched by the owner, rescaled from lengths they did give.
    Rescaled { scan_value_m: f64 },
}

/// One size the scan worked out, with its uncertainty.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Measurement {
    /// Stable id such as `gap:g3:width` or `station:filler:height`.
    pub id: String,
    pub kind: MeasureKind,
    /// Id of the station, gap or door this belongs to; `"room"` for the hall.
    pub subject: String,
    /// Plain words for the owner, e.g. "Gap between Filler and Labeller".
    pub label: String,
    pub value_m: f64,
    /// One standard deviation.
    pub sigma_m: f64,
    /// End points in the world, so a viewer can draw the dimension line.
    pub line: [[f64; 3]; 2],
    pub status: MeasureStatus,
}
