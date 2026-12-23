//! Writes a concept as URDF, the robot description format that ROS 2, Gazebo
//! and most simulators read.

use std::fmt::Write as _;

use crate::concept::ENDLESS_RAD;
use crate::types::{JointKind, RobotConcept, Shape, Visual};

/// The concept as a URDF document. Units are metres, kilograms and radians.
pub fn to_urdf(c: &RobotConcept) -> String {
    let mut out = String::from("<?xml version=\"1.0\"?>\n");
    let _ = writeln!(
        out,
        "<!-- Computed concept, not a tested design. Check it before you build it. -->\n<robot name=\"{}\">",
        escape(&c.id)
    );
    for l in &c.links {
        let _ = writeln!(out, "  <link name=\"{}\">", escape(&l.name));
        for v in &l.visuals {
            let _ = writeln!(
                out,
                "    <visual>{}<material name=\"{}\"/></visual>",
                placed(v),
                escape(&v.role)
            );
        }
        for v in &l.visuals {
            let _ = writeln!(out, "    <collision>{}</collision>", placed(v));
        }
        if l.mass_kg > 0.0 {
            let _ = writeln!(
                out,
                "    <inertial><origin xyz=\"{}\"/><mass value=\"{:.4}\"/><inertia ixx=\"{:.6}\" ixy=\"0\" ixz=\"0\" iyy=\"{:.6}\" iyz=\"0\" izz=\"{:.6}\"/></inertial>",
                triple(l.com),
                l.mass_kg,
                l.inertia[0],
                l.inertia[1],
                l.inertia[2]
            );
        }
        out.push_str("  </link>\n");
    }
    for j in &c.joints {
        let endless = j.upper - j.lower >= ENDLESS_RAD;
        let kind = match j.kind {
            JointKind::Fixed => "fixed",
            JointKind::Prismatic => "prismatic",
            JointKind::Revolute if endless => "continuous",
            JointKind::Revolute => "revolute",
        };
        let _ = write!(
            out,
            "  <joint name=\"{}\" type=\"{kind}\"><parent link=\"{}\"/><child link=\"{}\"/><origin xyz=\"{}\"/>",
            escape(&j.name),
            escape(&j.parent),
            escape(&j.child),
            triple(j.origin)
        );
        if j.kind != JointKind::Fixed {
            let range = if endless {
                String::new()
            } else {
                format!("lower=\"{:.5}\" upper=\"{:.5}\" ", j.lower, j.upper)
            };
            let _ = write!(
                out,
                "<axis xyz=\"{}\"/><limit {range}effort=\"{:.2}\" velocity=\"{:.4}\"/>",
                triple(j.axis),
                j.effort,
                j.velocity
            );
        }
        out.push_str("</joint>\n");
    }
    // URDF wants every named material defined once.
    let mut roles: Vec<&str> = c
        .links
        .iter()
        .flat_map(|l| l.visuals.iter().map(|v| v.role.as_str()))
        .collect();
    roles.sort_unstable();
    roles.dedup();
    for role in roles {
        let rgba = match role {
            "drive" => "0.20 0.22 0.25 1",
            "arm" => "0.95 0.55 0.10 1",
            "gripper" => "0.10 0.55 0.65 1",
            "sensor" => "0.85 0.20 0.20 1",
            "battery" => "0.25 0.60 0.30 1",
            _ => "0.60 0.63 0.66 1",
        };
        let _ = writeln!(
            out,
            "  <material name=\"{}\"><color rgba=\"{rgba}\"/></material>",
            escape(role)
        );
    }
    out.push_str("</robot>\n");
    out
}

fn placed(v: &Visual) -> String {
    let shape = match v.shape {
        Shape::Box { size } => format!("<box size=\"{}\"/>", triple(size)),
        Shape::Cylinder { radius, length } => {
            format!("<cylinder radius=\"{radius:.4}\" length=\"{length:.4}\"/>")
        }
    };
    format!(
        "<origin xyz=\"{}\" rpy=\"{}\"/><geometry>{shape}</geometry>",
        triple(v.at),
        triple(v.rpy)
    )
}

fn triple(v: [f64; 3]) -> String {
    format!("{:.4} {:.4} {:.4}", v[0], v[1], v[2])
}

fn escape(s: &str) -> String {
    s.chars().fold(String::new(), |mut out, ch| {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
        out
    })
}
