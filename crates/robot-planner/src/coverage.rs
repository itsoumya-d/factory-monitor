//! Predicted Wi-Fi along a route. A prediction, not a measurement: in one real
//! hall this kind of model was off by about 8 dB, so walk the route and measure.

use site_scan::session::ConfirmedLayout;
use site_scan::types::Cell;

use crate::physics::{ASSUMED, Constant};
use crate::route::dist;

const TR_38901: &str = "https://www.3gpp.org/ftp/specs/PDF/2026-09/Rel-19/38_series/38901-j50.pdf";

/// Weakest signal a mobile robot may meet.
pub const NEEDED_DBM: Constant = Constant {
    name: "Weakest Wi-Fi signal a mobile robot may meet, as MiR asks for",
    value: -67.0,
    unit: "dBm",
    source: "https://jk.solemedia.de/fileadmin/user_upload/MiR_Network_and_Wi-Fi_Guide_2.8_en.pdf",
};
const EIRP_DBM: Constant = Constant {
    name: "Radiated power of a Wi-Fi access point",
    value: 20.0,
    unit: "dBm",
    source: ASSUMED,
};
const FREQUENCY_GHZ: Constant = Constant {
    name: "Wi-Fi frequency",
    value: 5.2,
    unit: "GHz",
    source: ASSUMED,
};
const ANTENNA_M: Constant = Constant {
    name: "Height of the antenna on a mobile robot",
    value: 0.3,
    unit: "m",
    source: ASSUMED,
};
const FORMULA: Constant = Constant {
    name: "Wi-Fi loss formulas for factory halls (3GPP TR 38.901, indoor factory), spread for dense clutter",
    value: 7.2,
    unit: "dB",
    source: TR_38901,
};
/// Margin that nine points out of ten stay above, in standard deviations.
const NINE_IN_TEN: f64 = 1.28;

pub const WIFI_CONSTANTS: &[Constant] = &[NEEDED_DBM, EIRP_DBM, FREQUENCY_GHZ, ANTENNA_M, FORMULA];

/// How full the hall is, and whether the access point looks over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Clutter {
    SparseLow,
    DenseLow,
    SparseHigh,
    DenseHigh,
}

/// Path loss in dB and its standard deviation when machines block the view.
pub fn path_loss_db(clutter: Clutter, distance_m: f64, f_ghz: f64) -> [f64; 2] {
    let (d, f) = (distance_m.max(1.0).log10(), f_ghz.log10());
    let open = 31.84 + 21.5 * d + 19.0 * f;
    let sparse_low = 33.0 + 25.5 * d + 20.0 * f;
    let (blocked, sigma) = match clutter {
        Clutter::SparseLow => (sparse_low, 5.7),
        Clutter::DenseLow => (sparse_low.max(18.6 + 35.7 * d + 20.0 * f), 7.2),
        Clutter::SparseHigh => (32.4 + 23.0 * d + 20.0 * f, 5.9),
        Clutter::DenseHigh => (33.63 + 21.9 * d + 20.0 * f, 4.0),
    };
    [open.max(blocked), sigma]
}

/// Weakest predicted signal along a route and its standard deviation, dBm.
/// `None` when no access point was given.
pub fn weakest_rssi_dbm(
    layout: &ConfirmedLayout,
    access_points: &[[f64; 3]],
    points: &[[f64; 2]],
) -> Option<[f64; 2]> {
    let l = layout.layout();
    let taken = l
        .grid
        .cells
        .iter()
        .filter(|c| **c == Cell::Occupied)
        .count();
    let dense = taken as f64 >= 0.4 * l.grid.cells.len() as f64;
    let mean_height =
        l.stations.iter().map(|s| s.height_m).sum::<f64>() / l.stations.len().max(1) as f64;
    let signal_at = |p: [f64; 2]| {
        access_points
            .iter()
            .map(|ap| {
                let clutter = match (dense, ap[2] > mean_height) {
                    (false, false) => Clutter::SparseLow,
                    (true, false) => Clutter::DenseLow,
                    (false, true) => Clutter::SparseHigh,
                    (true, true) => Clutter::DenseHigh,
                };
                let d = dist([ap[0], ap[1]], p).hypot(ap[2] - ANTENNA_M.value);
                let [loss, sigma] = path_loss_db(clutter, d, FREQUENCY_GHZ.value);
                [EIRP_DBM.value - loss, sigma]
            })
            .max_by(|a, b| a[0].total_cmp(&b[0]))
    };
    points
        .windows(2)
        .flat_map(|w| {
            let n = dist(w[0], w[1]).ceil().max(1.0) as usize;
            (0..=n).map(move |i| crate::route::lerp(w[0], w[1], i as f64 / n as f64))
        })
        .filter_map(signal_at)
        .min_by(|a, b| a[0].total_cmp(&b[0]))
}

/// Whether nine points out of ten are strong enough.
pub fn is_strong_enough([median, sigma]: [f64; 2]) -> bool {
    median - NINE_IN_TEN * sigma >= NEEDED_DBM.value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_to_the_limit_match_the_research_table() {
        // Metres at which the signal falls to -67 dBm: median, then nine in ten.
        let table = [
            (Clutter::SparseLow, 36.0, 19.0),
            (Clutter::DenseLow, 33.0, 16.0),
            (Clutter::SparseHigh, 57.0, 27.0),
            (Clutter::DenseHigh, 61.0, 35.0),
        ];
        for (clutter, median_m, nine_m) in table {
            let signal = |d: f64| {
                let [loss, sigma] = path_loss_db(clutter, d, 5.2);
                [20.0 - loss, sigma]
            };
            assert!(signal(median_m - 1.0)[0] >= -67.0, "{clutter:?}");
            assert!(signal(median_m + 1.0)[0] < -67.0, "{clutter:?}");
            assert!(is_strong_enough(signal(nine_m - 1.0)), "{clutter:?}");
            assert!(!is_strong_enough(signal(nine_m + 1.0)), "{clutter:?}");
        }
    }
}
