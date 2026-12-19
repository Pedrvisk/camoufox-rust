//! DOM helpers: element geometry, node description and adoption.
//!
//! Typed surface over `Page.getContentQuads`, `Page.describeNode`,
//! `Page.scrollIntoViewIfNeeded` and `Page.adoptNode`. Element object ids
//! come from [`crate::page::JugglerPage::query_object_id`]
//! (`document.querySelector` with `returnByValue: false`).

/// A 2D point.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Point {
    /// X coordinate (CSS pixels).
    pub x: f64,
    /// Y coordinate (CSS pixels).
    pub y: f64,
}

/// A content quad: four points describing an element's layout box
/// (possibly transformed/rotated).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Quad {
    /// First corner.
    pub p1: Point,
    /// Second corner.
    pub p2: Point,
    /// Third corner.
    pub p3: Point,
    /// Fourth corner.
    pub p4: Point,
}

impl Quad {
    /// Axis-aligned bounding box as `(x, y, width, height)`.
    pub fn bounding_box(&self) -> (f64, f64, f64, f64) {
        let xs = [self.p1.x, self.p2.x, self.p3.x, self.p4.x];
        let ys = [self.p1.y, self.p2.y, self.p3.y, self.p4.y];
        let min_x = xs.iter().cloned().fold(f64::INFINITY, f64::min);
        let max_x = xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let min_y = ys.iter().cloned().fold(f64::INFINITY, f64::min);
        let max_y = ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        (min_x, min_y, max_x - min_x, max_y - min_y)
    }

    /// The element's center point (useful for click targeting).
    pub fn center(&self) -> Point {
        let (x, y, width, height) = self.bounding_box();
        Point {
            x: x + width / 2.0,
            y: y + height / 2.0,
        }
    }
}

/// `Page.describeNode` result.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDescription {
    /// Frame id when the node is an iframe document.
    #[serde(default, deserialize_with = "non_empty")]
    pub content_frame_id: Option<String>,
    /// Frame the node belongs to.
    #[serde(default, deserialize_with = "non_empty")]
    pub owner_frame_id: Option<String>,
}

/// Treats `""` like an absent id.
fn non_empty<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error> {
    let value: Option<String> = serde::Deserialize::deserialize(deserializer)?;
    Ok(value.filter(|id| !id.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_quads() {
        let quads: Vec<Quad> = serde_json::from_value(json!([
            {"p1": {"x": 0.0, "y": 0.0}, "p2": {"x": 10.0, "y": 0.0},
             "p3": {"x": 10.0, "y": 20.0}, "p4": {"x": 0.0, "y": 20.0}},
        ]))
        .unwrap();
        let (x, y, width, height) = quads[0].bounding_box();
        assert_eq!((x, y, width, height), (0.0, 0.0, 10.0, 20.0));
        let center = quads[0].center();
        assert_eq!((center.x, center.y), (5.0, 10.0));
        assert!(serde_json::from_value::<Quad>(json!({"p1": {"x": 1.0}})).is_err());
    }

    #[test]
    fn decodes_node_descriptions() {
        let description: NodeDescription = serde_json::from_value(json!({
            "contentFrameId": "frame-2",
            "ownerFrameId": "frame-1",
        }))
        .unwrap();
        assert_eq!(description.content_frame_id.as_deref(), Some("frame-2"));
        assert_eq!(description.owner_frame_id.as_deref(), Some("frame-1"));

        // Absent/empty fields stay None.
        let description: NodeDescription =
            serde_json::from_value(json!({"ownerFrameId": ""})).unwrap();
        assert!(description.content_frame_id.is_none());
        assert!(description.owner_frame_id.is_none());
    }
}
