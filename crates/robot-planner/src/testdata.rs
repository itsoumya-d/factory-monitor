//! A hand-picked part of `data/robot-catalogue.json`, for tests and for builds
//! without the `serde` feature. A test compares every figure with the file.

use crate::types::RobotSpec;

fn spec(
    id: &str,
    maker: &str,
    model: &str,
    class: &str,
    availability: &str,
    url: &str,
) -> RobotSpec {
    RobotSpec {
        id: id.to_string(),
        maker: maker.to_string(),
        model: model.to_string(),
        class: class.to_string(),
        availability: Some(availability.to_string()),
        source_url: Some(url.to_string()),
        ..RobotSpec::default()
    }
}

/// Fifteen catalogue robots: arms, mobile robots, a scrubber and a humanoid.
pub fn robots() -> Vec<RobotSpec> {
    vec![
        RobotSpec {
            payload_kg: Some(12.5),
            reach_mm: Some(1300.0),
            repeatability_mm: Some(0.05),
            robot_mass_kg: Some(33.5),
            power_avg_w: Some(350.0),
            power_peak_w: Some(615.0),
            ip_rating: Some("IP54".to_string()),
            ..spec(
                "ur12e",
                "Universal Robots",
                "UR12e (renamed UR10e)",
                "cobot_arm",
                "shipping",
                "https://a.storyblok.com/f/169662/x/7dffa01068/06-2025-universal-robots-datasheet.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(20.0),
            reach_mm: Some(1750.0),
            repeatability_mm: Some(0.1),
            robot_mass_kg: Some(64.0),
            max_speed_m_s: Some(5.0),
            power_avg_w: Some(500.0),
            power_peak_w: Some(750.0),
            ip_rating: Some("IP65".to_string()),
            ..spec(
                "ur20",
                "Universal Robots",
                "UR20",
                "cobot_arm",
                "shipping",
                "https://a.storyblok.com/f/169662/x/7dffa01068/06-2025-universal-robots-datasheet.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(30.0),
            reach_mm: Some(1300.0),
            repeatability_mm: Some(0.1),
            robot_mass_kg: Some(63.5),
            max_speed_m_s: Some(4.0),
            power_avg_w: Some(300.0),
            power_peak_w: Some(750.0),
            ip_rating: Some("IP65".to_string()),
            ..spec(
                "ur30",
                "Universal Robots",
                "UR30",
                "cobot_arm",
                "shipping",
                "https://a.storyblok.com/f/169662/x/7dffa01068/06-2025-universal-robots-datasheet.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(30.0),
            reach_mm: Some(1756.0),
            repeatability_mm: Some(0.05),
            robot_mass_kg: Some(135.0),
            max_speed_m_s: Some(1.0),
            ip_rating: Some("IP67".to_string()),
            ..spec(
                "fanuc-crx-30ia",
                "FANUC",
                "CRX-30iA",
                "cobot_arm",
                "shipping",
                "https://cdn.craft.cloud/6166486b-1eb4-43d5-990c-ea573de4e750/assets/files/data-sheets/crx-30ia-datasheet.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(30.0),
            reach_mm: Some(1900.0),
            repeatability_mm: Some(0.1),
            robot_mass_kg: Some(83.0),
            max_speed_m_s: Some(1.0),
            ip_rating: Some("IP54".to_string()),
            ..spec(
                "doosan-p3020",
                "Doosan Robotics",
                "P3020",
                "cobot_arm",
                "shipping",
                "https://manual.doosanrobotics.com/en/user-manual/3.5.0/4-p-series/robot-specifications",
            )
        },
        RobotSpec {
            payload_kg: Some(110.0),
            reach_mm: Some(2400.0),
            repeatability_mm: Some(0.2),
            robot_mass_kg: Some(925.0),
            footprint_l_mm: Some(1007.0),
            footprint_w_mm: Some(720.0),
            power_avg_w: Some(3670.0),
            ip_rating: Some("IP67".to_string()),
            ..spec(
                "abb-irb-460",
                "ABB",
                "IRB 460",
                "palletising_arm",
                "shipping",
                "https://library.e.abb.com/public/ed4ca7c8f9744f248ebe07af192a2e59/IRB%20460_Datasheet_US%20Letter.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(250.0),
            robot_mass_kg: Some(97.0),
            footprint_l_mm: Some(800.0),
            footprint_w_mm: Some(580.0),
            height_mm: Some(300.0),
            corridor_default_mm: Some(1450.0),
            corridor_reduced_mm: Some(900.0),
            door_default_mm: Some(1500.0),
            door_reduced_mm: Some(950.0),
            max_speed_m_s: Some(2.0),
            battery_wh: Some(1630.0),
            runtime_h: Some(13.0),
            charge_time_h: Some(0.87),
            charge_power_w: Some(1500.0),
            power_avg_w: Some(125.0),
            max_slope_pct: Some(5.0),
            ip_rating: Some("IP21".to_string()),
            derived_fields: ["charge_power_w", "power_avg_w"].map(String::from).to_vec(),
            ..spec(
                "mir250",
                "Mobile Industrial Robots",
                "MiR250",
                "amr",
                "shipping",
                "https://www.hartfiel.com/wp-content/uploads/2024/04/MiR250-Specs.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(600.0),
            robot_mass_kg: Some(243.0),
            footprint_l_mm: Some(1350.0),
            footprint_w_mm: Some(910.0),
            height_mm: Some(322.0),
            corridor_default_mm: Some(2150.0),
            corridor_reduced_mm: Some(1200.0),
            door_default_mm: Some(2050.0),
            door_reduced_mm: Some(1200.0),
            max_speed_m_s: Some(2.0),
            battery_wh: Some(1630.0),
            runtime_h: Some(8.33),
            charge_time_h: Some(0.75),
            charge_power_w: Some(1740.0),
            power_avg_w: Some(196.0),
            max_slope_pct: Some(1.0),
            ip_rating: Some("IP52".to_string()),
            derived_fields: ["charge_power_w", "power_avg_w"].map(String::from).to_vec(),
            ..spec(
                "mir600",
                "Mobile Industrial Robots",
                "MiR600",
                "amr",
                "shipping",
                "https://www.hartfiel.com/wp-content/uploads/2024/04/MiR600-Specs.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(1200.0),
            robot_mass_kg: Some(750.0),
            footprint_l_mm: Some(1934.0),
            footprint_w_mm: Some(820.0),
            height_mm: Some(2120.0),
            corridor_default_mm: Some(2100.0),
            corridor_reduced_mm: Some(1550.0),
            door_default_mm: Some(1400.0),
            max_speed_m_s: Some(1.5),
            battery_wh: Some(4894.0),
            runtime_h: Some(7.67),
            power_avg_w: Some(511.0),
            max_slope_pct: Some(0.0),
            ip_rating: Some("IP52".to_string()),
            derived_fields: ["battery_wh", "power_avg_w"].map(String::from).to_vec(),
            ..spec(
                "mir1200-pallet-jack",
                "Mobile Industrial Robots",
                "MiR1200 Pallet Jack",
                "autonomous_pallet_truck",
                "shipping",
                "https://www.konicaminolta.com.au/wp-content/uploads/2025/06/MiR1200-Pallet-Jack-Specifications-2.101.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(150.0),
            robot_mass_kg: Some(107.0),
            footprint_l_mm: Some(740.0),
            footprint_w_mm: Some(550.0),
            height_mm: Some(308.0),
            corridor_default_mm: Some(1099.0),
            max_speed_m_s: Some(2.0),
            battery_wh: Some(924.0),
            runtime_h: Some(6.0),
            charge_time_h: Some(0.3),
            charge_power_w: Some(2464.0),
            power_avg_w: Some(123.0),
            ip_rating: Some("IP20".to_string()),
            derived_fields: ["battery_wh", "charge_power_w", "power_avg_w"]
                .map(String::from)
                .to_vec(),
            ..spec(
                "otto-100",
                "OTTO Motors (Rockwell Automation)",
                "OTTO 100 v2.5",
                "amr",
                "shipping (2023 sheet)",
                "https://s3.amazonaws.com/assets.ottomotors.com/pdf/OTTO-100-Data-Sheet.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(300.0),
            robot_mass_kg: Some(65.0),
            footprint_l_mm: Some(835.0),
            footprint_w_mm: Some(500.0),
            height_mm: Some(1350.0),
            corridor_reduced_mm: Some(600.0),
            max_speed_m_s: Some(1.2),
            runtime_h: Some(6.0),
            charge_time_h: Some(2.0),
            ..spec(
                "pudu-t300",
                "Pudu Robotics",
                "T300 (standard, no lift)",
                "amr_low_cost",
                "shipping",
                "https://a.storyblok.com/f/306385/x/77d4c8bdd7/pudu-t600-series-pudu-t300-comparison-page-en.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(1000.0),
            max_speed_m_s: Some(1.5),
            runtime_h: Some(8.0),
            charge_time_h: Some(1.5),
            ..spec(
                "addverb-flowt-1000",
                "Addverb (India)",
                "FlowT 1000",
                "autonomous_forklift",
                "shipping (per maker page)",
                "https://addverb.com/automated-warehouse-robots/mobile-robots/autonomous-forklift/",
            )
        },
        RobotSpec {
            payload_kg: Some(1200.0),
            robot_mass_kg: Some(2521.0),
            footprint_l_mm: Some(2841.0),
            footprint_w_mm: Some(1201.0),
            height_mm: Some(2155.0),
            corridor_default_mm: Some(3152.0),
            corridor_reduced_mm: Some(2300.0),
            max_speed_m_s: Some(1.5),
            battery_wh: Some(6912.0),
            charge_time_h: Some(1.0),
            charge_power_w: Some(5530.0),
            max_slope_pct: Some(1.7),
            derived_fields: ["battery_wh", "charge_power_w"].map(String::from).to_vec(),
            ..spec(
                "otto-lifter",
                "OTTO Motors (Rockwell Automation)",
                "OTTO Lifter",
                "autonomous_forklift",
                "shipping (per spec sheet)",
                "https://res.cloudinary.com/wernerelectric/image/upload/f_pdf,q_auto:good/Yaskawa/OTTO-LIFTER-SPEC.pdf",
            )
        },
        RobotSpec {
            robot_mass_kg: Some(183.0),
            footprint_l_mm: Some(960.0),
            footprint_w_mm: Some(560.0),
            height_mm: Some(1120.0),
            battery_wh: Some(2304.0),
            runtime_h: Some(2.5),
            power_avg_w: Some(920.0),
            derived_fields: ["battery_wh", "power_avg_w"].map(String::from).to_vec(),
            ..spec(
                "tennant-x4-rovr",
                "Tennant",
                "X4 ROVR",
                "floor_scrubber",
                "shipping",
                "https://www.tennantco.com/content/dam/tennant/tennantco/products/machines/scrubber%20walk-behinds/x4-rovr/x4-rovr-specifications-en-noam.pdf",
            )
        },
        RobotSpec {
            payload_kg: Some(22.7),
            reach_mm: Some(2200.0),
            robot_mass_kg: Some(129.0),
            height_mm: Some(1810.0),
            runtime_h: Some(1.5),
            charge_time_h: Some(0.15),
            ..spec(
                "agility-digit-5",
                "Agility Robotics",
                "Digit 5",
                "humanoid",
                "NOT SHIPPING: early access H1 2027, general availability end-2027 (maker statement)",
                "https://www.therobotreport.com/agilitys-digit-5-humanoid-has-new-legs-batteries-safety-upgrades/",
            )
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of one robot's entry in the JSON file.
    fn entry<'a>(json: &'a str, id: &str) -> &'a str {
        let marker = format!("\n  \"id\": \"{id}\"");
        let start = json.find(&marker).unwrap_or_else(|| panic!("no {id}"));
        let rest = &json[start + 1..];
        &rest[..rest.find("\n }").unwrap_or(rest.len())]
    }

    fn figure(entry: &str, field: &str) -> Option<f64> {
        let at = entry
            .find(&format!("\n  \"{field}\": "))
            .unwrap_or_else(|| panic!("no {field}"));
        let value = entry[at..].split(": ").nth(1)?.split([',', '\n']).next()?;
        value.trim().parse().ok()
    }

    #[test]
    fn every_copied_figure_matches_the_catalogue_file() {
        let json = include_str!("../data/robot-catalogue.json");
        for r in robots() {
            let e = entry(json, &r.id);
            for (field, value) in [
                ("payload_kg", r.payload_kg),
                ("reach_mm", r.reach_mm),
                ("repeatability_mm", r.repeatability_mm),
                ("robot_mass_kg", r.robot_mass_kg),
                ("footprint_l_mm", r.footprint_l_mm),
                ("footprint_w_mm", r.footprint_w_mm),
                ("height_mm", r.height_mm),
                ("corridor_default_mm", r.corridor_default_mm),
                ("corridor_reduced_mm", r.corridor_reduced_mm),
                ("door_default_mm", r.door_default_mm),
                ("door_reduced_mm", r.door_reduced_mm),
                ("max_speed_m_s", r.max_speed_m_s),
                ("battery_wh", r.battery_wh),
                ("runtime_h", r.runtime_h),
                ("charge_time_h", r.charge_time_h),
                ("charge_power_w", r.charge_power_w),
                ("power_avg_w", r.power_avg_w),
                ("power_peak_w", r.power_peak_w),
                ("max_slope_pct", r.max_slope_pct),
            ] {
                assert_eq!(figure(e, field), value, "{} {field}", r.id);
            }
            assert!(
                e.contains(&format!("\"class\": \"{}\"", r.class)),
                "{}",
                r.id
            );
            match &r.ip_rating {
                Some(ip) => assert!(e.contains(&format!("\"ip_rating\": \"{ip}\"")), "{}", r.id),
                None => assert!(e.contains("\"ip_rating\": null"), "{}", r.id),
            }
        }
    }
}
