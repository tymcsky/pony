//! Remembers where clicks by coordinates went, because a model that guesses a point from a picture often
//! misses, and cannot see by how much.

use crate::{Do, Picture, Step, parse_point, zoom::zoom};

/// After a larger change, the app shows something else, and the marks would be on the wrong things.
const OTHER_VIEW: f64 = 50.0;

#[derive(Default)]
pub struct Clicks {
    points: Vec<(f64, f64)>,
    /// The point whose surroundings the model wants to see.
    wanted: Option<(f64, f64)>,
}

impl Clicks {
    /// Notes a step that has been done.
    pub fn add(&mut self, step: &Step) {
        let clicks = matches!(
            step.action,
            Do::Click | Do::DoubleClick | Do::RightClick | Do::Type
        );
        let point = step.target.as_deref().and_then(parse_point);
        if step.action == Do::Zoom {
            self.wanted = point;
        }
        self.points.extend(point.filter(|_| clicks));
    }

    /// Marks the clicks since the last look, and says so. `changed` is how much of the picture is
    /// different since then, in percent. After a miss, or if the model asked for it, only the
    /// surroundings of the point are left in the picture, larger.
    pub fn show(
        &mut self,
        mut picture: Option<&mut Picture>,
        changed: Option<f64>,
    ) -> Option<String> {
        let sees = picture.is_some();
        let last = self.points.last().copied();
        let missed = last.filter(|_| sees && changed == Some(0.0));
        let wanted = self.wanted.take().or(missed);
        let marked = self.mark(picture.as_deref_mut(), changed);
        let near = wanted.map(|at| match picture {
            Some(picture) => {
                *picture = zoom(picture, at);
                format!(
                    "The picture shows only the surroundings of {},{}, three times as large. The \
                     numbers at the lines are the points to use as a target, so read the point \
                     from them. If what you want is not there, look at the whole app again, without \
                     steps.",
                    at.0, at.1
                )
            }
            None => "Without pictures, nothing can be shown larger.".into(),
        });
        let texts: Vec<_> = marked.into_iter().chain(near).collect();
        (!texts.is_empty()).then(|| texts.join(" "))
    }

    fn mark(&mut self, picture: Option<&mut Picture>, changed: Option<f64>) -> Option<String> {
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
    #[test]
    fn the_surroundings_are_shown_after_a_miss_and_when_asked_for() {
        let whole = Picture {
            width: 800,
            height: 600,
            rgb: vec![0; 800 * 600 * 3],
        };
        let mut picture = whole.clone();
        let text = clicked("400,300").show(Some(&mut picture), Some(0.0));
        assert!(text.unwrap().contains("surroundings of 400,300"));
        assert_ne!((picture.width, picture.height), (800, 600));

        // A click that did something leaves the whole picture.
        let mut picture = whole.clone();
        let text = clicked("400,300").show(Some(&mut picture), Some(20.0));
        assert!(!text.unwrap().contains("surroundings"));
        assert_eq!((picture.width, picture.height), (800, 600));

        let step = serde_json::json!({"action": "zoom", "target": "10,20"});
        let step: Step = serde_json::from_value(step).unwrap();
        let mut clicks = Clicks::default();
        clicks.add(&step);
        let mut picture = whole.clone();
        let text = clicks.show(Some(&mut picture), Some(3.0)).unwrap();
        assert!(text.contains("surroundings of 10,20") && !text.contains("ring"));
        assert_eq!(clicks.show(Some(&mut picture), None), None);
        clicks.add(&step);
        assert!(
            clicks
                .show(None, None)
                .unwrap()
                .contains("Without pictures")
        );
    }
}
