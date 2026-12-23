//! The robot catalogue, read from `data/robot-catalogue.json`.

use serde::Deserialize;

use crate::types::RobotSpec;

/// The part of a catalogue entry that is not in [`RobotSpec`] and that we use.
/// All other extra fields are ignored.
#[derive(Deserialize)]
struct Entry {
    #[serde(flatten)]
    spec: RobotSpec,
    #[serde(default)]
    sources: Vec<Source>,
}

#[derive(Deserialize)]
struct Source {
    url: String,
}

/// All robots we know of. Missing figures stay `None`.
///
/// # Errors
/// When the bundled file is not valid JSON of the expected shape.
pub fn catalogue() -> Result<Vec<RobotSpec>, serde_json::Error> {
    let entries: Vec<Entry> = serde_json::from_str(include_str!("../data/robot-catalogue.json"))?;
    Ok(entries
        .into_iter()
        .map(|e| RobotSpec {
            source_url: e.sources.into_iter().next().map(|s| s.url),
            ..e.spec
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::unwrap_used)]
    fn the_file_parses_and_agrees_with_the_hand_copied_robots() {
        let all = catalogue().unwrap();
        assert_eq!(all.len(), 22);
        for copy in crate::testdata::robots() {
            assert_eq!(all.iter().find(|r| r.id == copy.id), Some(&copy));
        }
    }
}
