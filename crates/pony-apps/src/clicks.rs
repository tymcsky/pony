//! Remembers where clicks by coordinates went, because a model that guesses a point from a picture often
//! misses, and cannot see by how much.

use crate::{Do, Picture, Step, parse_point};

/// After a larger change, the app shows something else, and the marks would be on the wrong things.
const OTHER_VIEW: f64 = 50.0;

#[derive(Default)]
pub struct Clicks {
    points: Vec<(f64, f64)>,
}

impl Clicks {
    /// Notes a step that has been done.
    pub fn add(&mut self, step: &Step) {
        let clicks = matches!(
            step.action,
            Do::Click | Do::DoubleClick | Do::RightClick | Do::Type
        );
        let point = step.target.as_deref().and_then(parse_point);
        self.points.extend(point.filter(|_| clicks));
    }

    /// Marks the clicks since the last look, and says so. `changed` is how much of the picture is
    /// different since then, in percent.
    pub fn show(&mut self, picture: Option<&mut Picture>, changed: Option<f64>) -> Option<String> {
        let points = std::mem::take(&mut self.points);
        let names: Vec<_> = points.iter().map(|(x, y)| format!("{x},{y}")).collect();
        let names = names.join(" and ");
        if points.is_empty() {
            return None;
        }
        let missed = changed == Some(0.0);
        let picture = picture.filter(|_| changed.is_none_or(|changed| changed < OTHER_VIEW));
        let mut text = match picture {
            Some(picture) => {
                points.iter().for_each(|point| picture.mark(*point));
                format!(
                    "Pony drew a pink ring into the picture around each point that you clicked: \
                     {names}. The rings are not part of the app."
                )
            }
            None if missed => format!("You clicked at {names}."),
            None => return None,
        };
        if missed {
            text.push_str(
                " Nothing changed, so the click probably missed. Compare the point with what you \
                 wanted to click, and correct it by the distance.",
            );
        }
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clicked(target: &str) -> Clicks {
        let step = serde_json::json!({"action": "click", "target": target});
        let mut clicks = Clicks::default();
        clicks.add(&serde_json::from_value(step).unwrap());
        clicks
    }

    #[test]
    fn a_click_at_a_point_is_marked_once() {
        let black = Picture {
            width: 40,
            height: 40,
            rgb: vec![0; 40 * 40 * 3],
        };
        let mut picture = black.clone();
        let mut clicks = clicked("20,20");
        let text = clicks.show(Some(&mut picture), Some(0.0)).unwrap();
        assert!(text.contains("20,20") && text.contains("probably missed"));
        assert_ne!(picture, black);
        assert_eq!(clicks.show(Some(&mut picture), None), None);

        // Another view, a model that sees no picture, and a click by name.
        let mut picture = black.clone();
        assert_eq!(clicked("20,20").show(Some(&mut picture), Some(90.0)), None);
        assert_eq!(picture, black);
        let text = clicked("20,20").show(None, Some(0.0)).unwrap();
        assert!(!text.contains("ring") && text.contains("probably missed"));
        assert_eq!(clicked("Start").show(Some(&mut picture), Some(0.0)), None);
    }
}
