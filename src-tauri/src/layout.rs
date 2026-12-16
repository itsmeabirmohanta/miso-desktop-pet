//! Port of src/shared/hotkey.ts (validation) and src/shared/pet-layout.ts.

use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

static HOTKEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:Ctrl|Alt|Shift|Super|CommandOrControl)\+)+(?:[A-Z0-9]|F(?:[1-9]|1[0-9]|2[0-4])|Space)$").unwrap()
});

/// `hotkeyPattern`.
pub fn valid_hotkey(value: &str) -> bool {
    HOTKEY.is_match(value)
}

/// An Electron accelerator in the form the global-shortcut plugin parses.
pub fn shortcut_text(accelerator: &str) -> String {
    accelerator.replace("CommandOrControl", "CmdOrCtrl")
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PetLayout {
    pub x: f64,
    pub y: f64,
    pub above: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub centered: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub popup_center: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub popup_max_height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_height: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

pub struct Placement {
    pub anchor: Point,
    pub window: Point,
    pub layout: PetLayout,
}

pub struct Workflow {
    pub window: Point,
    pub height: f64,
    pub layout: PetLayout,
}

/// JavaScript `Math.round` (halves round toward +∞).
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

/// `workflowPlacement`: center the quick-add popup on the work area.
pub fn workflow_placement(area: Area) -> Workflow {
    let height = area.height.min(600.0);
    let y = js_round(
        area.y
            .max((area.y + area.height - height).min(area.y + area.height / 2.0 - 210.0)),
    );
    let popup_center = area.y + area.height / 2.0 - y;
    let cat_y = 440f64.min(height - 125.0);
    Workflow {
        window: Point {
            x: js_round(area.x + (area.width - 380.0) / 2.0),
            y,
        },
        height,
        layout: PetLayout {
            x: 135.0,
            y: cat_y,
            above: true,
            centered: Some(true),
            popup_center: Some(popup_center),
            workflow_height: Some(height),
            popup_max_height: Some(
                400f64
                    .min(2.0 * (cat_y - popup_center - 20.0))
                    .min(2.0 * (popup_center - 8.0)),
            ),
        },
    }
}

/// `petPlacement`: keep the cat inside the work area; the window follows it.
pub fn pet_placement(x: f64, y: f64, area: Area) -> Placement {
    let clamp = |v: f64, min: f64, max: f64| js_round(min.max(v.min(min.max(max))));
    let anchor = Point {
        x: clamp(x, area.x, area.x + area.width - 110.0),
        y: clamp(y, area.y, area.y + area.height - 125.0),
    };
    let window = Point {
        x: clamp(anchor.x - 135.0, area.x, area.x + area.width - 380.0),
        y: clamp(
            anchor.y
                - if anchor.y - area.y >= 290.0 {
                    320.0
                } else {
                    0.0
                },
            area.y,
            area.y + area.height - 440.0,
        ),
    };
    Placement {
        anchor,
        window,
        layout: PetLayout {
            x: anchor.x - window.x,
            y: anchor.y - window.y,
            above: anchor.y - window.y >= 278.0,
            ..Default::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from tests/hotkey.test.ts (validation half; capture runs in the renderer).
    #[test]
    fn hotkey_pattern_matches_electron() {
        for ok in [
            "Ctrl+Alt+B",
            "Ctrl+Alt+Shift+K",
            "Ctrl+Alt+F12",
            "Ctrl+Alt+2",
            "Ctrl+Alt+Space",
            "CommandOrControl+F24",
            "Super+A",
        ] {
            assert!(valid_hotkey(ok), "{ok}");
        }
        for bad in ["Ctrl+Alt+Invalid", "B", "Ctrl+", "Ctrl+F25", "Ctrl+b", ""] {
            assert!(!valid_hotkey(bad), "{bad}");
        }
    }

    /// Every form `hotkeyPattern` allows must parse as a global shortcut.
    #[test]
    fn global_shortcut_parser_accepts_every_allowed_form() {
        use tauri_plugin_global_shortcut::Shortcut;
        let mut forms: Vec<String> = Vec::new();
        for m in [
            "Ctrl",
            "Alt",
            "Shift",
            "Super",
            "CommandOrControl",
            "Ctrl+Alt+Shift",
        ] {
            for k in ('A'..='Z')
                .map(String::from)
                .chain(('0'..='9').map(String::from))
                .chain((1..=24).map(|n| format!("F{n}")))
            {
                forms.push(format!("{m}+{k}"));
            }
            forms.push(format!("{m}+Space"));
        }
        for form in forms {
            assert!(valid_hotkey(&form), "{form}");
            assert!(shortcut_text(&form).parse::<Shortcut>().is_ok(), "{form}");
        }
    }

    // Ported from tests/pet-layout.test.ts.
    #[test]
    fn workflow_is_centered_and_visible_on_every_height() {
        for height in [480.0, 600.0, 728.0, 768.0, 780.0, 1040.0] {
            let area = Area {
                x: -1024.0,
                y: -200.0,
                width: 1024.0,
                height,
            };
            let p = workflow_placement(area);
            let center = p.layout.popup_center.unwrap();
            let max = p.layout.popup_max_height.unwrap();
            assert_eq!(p.window.y + center, area.y + height / 2.0);
            assert!(p.window.y >= area.y);
            assert!(p.window.y + p.height <= area.y + height);
            assert!(center + max / 2.0 <= p.layout.y - 20.0);
            assert!(center - max / 2.0 >= 8.0);
            assert!(p.layout.y + 105.0 <= p.height);
        }
    }

    #[test]
    fn cat_can_sit_at_the_top_with_popup_below() {
        let area = Area {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1040.0,
        };
        let p = pet_placement(0.0, 0.0, area);
        assert_eq!(p.anchor, Point { x: 0.0, y: 0.0 });
        assert!(!p.layout.above);
        assert_eq!(p.window.y + p.layout.y, 0.0);
    }

    #[test]
    fn bottom_right_edge_opens_popup_above() {
        let area = Area {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1040.0,
        };
        let p = pet_placement(1910.0, 1040.0, area);
        assert_eq!(
            p.anchor,
            Point {
                x: 1810.0,
                y: 915.0
            }
        );
        assert!(p.layout.above);
        assert_eq!(p.window.x + p.layout.x, p.anchor.x);
        assert_eq!(p.window.y + p.layout.y, p.anchor.y);
    }

    #[test]
    fn negative_monitor_coordinates() {
        let p = pet_placement(
            -1900.0,
            -200.0,
            Area {
                x: -1920.0,
                y: -200.0,
                width: 1920.0,
                height: 1080.0,
            },
        );
        assert_eq!(
            p.anchor,
            Point {
                x: -1900.0,
                y: -200.0
            }
        );
        assert!(!p.layout.above);
        assert_eq!(p.window.x, -1920.0);
    }

    #[test]
    fn cat_stays_put_while_popup_changes_sides() {
        let area = Area {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1040.0,
        };
        for y in [200.0, 289.0, 290.0, 400.0, 900.0] {
            let p = pet_placement(500.0, y, area);
            assert_eq!(p.window.y + p.layout.y, y);
            assert_eq!(p.window.x + p.layout.x, 500.0);
        }
    }
}
