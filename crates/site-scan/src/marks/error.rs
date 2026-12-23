//! What can be wrong with a marked photo, in words for the person who marked it.

/// Why a marked photo can't be measured. Every message says what to do about it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case", tag = "kind"))]
pub enum MarkError {
    NoPhotos,
    /// Two photos, things or doors share an id, or the id is empty.
    SameName {
        id: String,
    },
    /// The picture has no size, or the lens angle can't be right.
    BadPhoto {
        photo: String,
    },
    /// The hall is turned inside out, or too small or too large.
    BadHall,
    /// A mark lies outside its picture.
    OutsidePicture {
        photo: String,
        what: String,
    },
    TooFewFloorMarks {
        photo: String,
        got: usize,
    },
    MarksOnOneLine {
        photo: String,
    },
    /// The marks run the wrong way round.
    MirroredMarks {
        photo: String,
    },
    /// No camera could have seen the marks like this.
    MarksDontFit {
        photo: String,
        miss_px: f64,
    },
    /// The view says too little about the lens, as when it looks straight down.
    LensUnclear {
        photo: String,
    },
    /// A mark meant for the floor points at the sky, or the far distance.
    AboveHorizon {
        photo: String,
        what: String,
    },
    /// Not 3 or 4 corners.
    CornerCount {
        thing: String,
        got: usize,
    },
    NoSuchCorner {
        thing: String,
        top_over: usize,
    },
    TopBelowBase {
        what: String,
    },
    /// The top was tapped over another corner than the one named.
    TopNotAbove {
        what: String,
    },
    NotSquare {
        thing: String,
        off_deg: f64,
    },
    TooSmall {
        what: String,
    },
    /// The work height that was typed in is no height.
    BadWorkHeight {
        thing: String,
    },
    OutsideHall {
        what: String,
    },
    DoorOffWall {
        door: String,
        off_m: f64,
    },
    /// A photo adds clear floor but no size, so no tape could ever show it is wrong.
    NothingToCheck {
        photo: String,
    },
    /// Nobody marked any floor as clear.
    NoFreeFloor,
    /// Even the best size is too rough for a tape to check anything.
    TooVague {
        share: f64,
    },
}

impl std::fmt::Display for MarkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPhotos => write!(f, "There is no photo yet. Please add one."),
            Self::SameName { id } if id.is_empty() => {
                write!(f, "Something has no name. Please give everything a name.")
            }
            Self::SameName { id } => {
                write!(
                    f,
                    "The name {id} is used twice. Please mark each thing once."
                )
            }
            Self::BadPhoto { photo } => write!(
                f,
                "The size or the lens angle of photo {photo} can't be right. Please check them."
            ),
            Self::BadHall => write!(
                f,
                "The hall must be between 1 and 200 metres long and wide. Please check its sizes."
            ),
            Self::OutsidePicture { photo, what } => {
                write!(f, "In photo {photo}, {what} lies outside the picture.")
            }
            Self::TooFewFloorMarks { photo, got } => write!(
                f,
                "Photo {photo} needs at least 4 marks on the floor, but it has {got}. Tape a rectangle on the floor and mark its corners."
            ),
            Self::MarksOnOneLine { photo } => write!(
                f,
                "The floor marks in photo {photo} lie on one line. Spread them out like the corners of a rectangle."
            ),
            Self::MirroredMarks { photo } => write!(
                f,
                "The floor marks in photo {photo} run the wrong way round. Check which corner is which."
            ),
            Self::MarksDontFit { photo, miss_px } => write!(
                f,
                "The floor marks in photo {photo} don't fit together. They miss by about {miss_px:.0} pixels. Check the taped lengths and the corners. A very wide lens that bends straight lines does this too."
            ),
            Self::LensUnclear { photo } => write!(
                f,
                "The marks in photo {photo} don't show how wide the lens is. Either a corner is wrong, the floor is seen too much from straight above, or the marked piece is too small. Check the corners. Then type in the lens angle, or take the photo at a slant with a bigger rectangle."
            ),
            Self::AboveHorizon { photo, what } => write!(
                f,
                "In photo {photo}, {what} is too high up in the picture to be on the floor."
            ),
            Self::CornerCount { thing, got } => write!(
                f,
                "Mark 3 or 4 corners of {thing} where it meets the floor. There are {got} now."
            ),
            Self::NoSuchCorner { thing, .. } => {
                write!(f, "Say which marked corner of {thing} its top is above.")
            }
            Self::TopBelowBase { what } => write!(
                f,
                "The top of {what} is marked below its foot. Mark the top straight above the foot."
            ),
            Self::TopNotAbove { what } => write!(
                f,
                "The top of {what} is not straight above its foot. Mark the top over the same corner."
            ),
            Self::NotSquare { thing, off_deg } => write!(
                f,
                "The corners of {thing} are {off_deg:.0} degrees away from a right angle. Mark them again, in order round it."
            ),
            Self::TooSmall { what } => write!(
                f,
                "The marks of {what} are too close together to measure. Take a photo from closer or higher up."
            ),
            Self::BadWorkHeight { thing } => write!(
                f,
                "The work height of {thing} can't be right. Please type it in metres above the floor."
            ),
            Self::OutsideHall { what } => write!(
                f,
                "By these marks {what} stands outside the hall. Check the sizes of the hall and the floor marks."
            ),
            Self::DoorOffWall { door, off_m } => write!(
                f,
                "Door {door} is marked {off_m:.1} metres away from the nearest wall. Mark it where the wall meets the floor."
            ),
            Self::NothingToCheck { photo } => write!(
                f,
                "Photo {photo} shows clear floor, but no thing or door is marked in it. Mark one there, so that a tape can check the photo."
            ),
            Self::NoFreeFloor => write!(
                f,
                "No clear floor is marked. Draw round the floor that people can walk on."
            ),
            Self::TooVague { share } => write!(
                f,
                "Even the best size is only good to {:.0} percent, which is too rough to use. Take the photo from higher up or closer, or mark a bigger rectangle on the floor.",
                share * 100.0
            ),
        }
    }
}

impl std::error::Error for MarkError {}
