//! light-control: colour resolution for a non-CSS household extra ("amber")
//! and for a perceptually dim colour ("violet"), each asserted on the full
//! resolved command (xy shade and brightness together).

use radiobox_orchestrator::skills::control_lights::colour::{hex_to_xy, resolve};
use radiobox_orchestrator::skills::control_lights::zone::{ColorTarget, LightCommand, LightState};

fn assert_xy(command: &LightCommand, hex: &str, brightness: u8) {
    let (ex, ey) = hex_to_xy(hex).unwrap();
    match command {
        LightCommand::Set(LightState {
            color: Some(ColorTarget::Xy { x, y }),
            brightness: Some(b),
            dynamic: false,
        }) => {
            assert!((x - ex).abs() < 1e-9 && (y - ey).abs() < 1e-9, "xy ({x},{y}) != {hex} ({ex},{ey})");
            assert_eq!(*b, brightness);
        }
        other => panic!("expected xy colour at {brightness}%, got {other:?}"),
    }
}

// spec: light-control/non-css-household-colour-still-resolves
#[test]
fn amber_household_extra_resolves_deterministically_to_its_configured_shade() {
    let first = resolve("amber").expect("amber is a household extra");
    assert_eq!(first.canonical, "amber");
    // configured shade [255, 191, 0] = #FFBF00, at the default colour brightness
    assert_xy(&first.command, "#FFBF00", 50);
    assert_eq!(resolve("amber"), Some(first), "resolution is deterministic");
}

// spec: light-control/perceptually-dim-colour-gets-an-intensity-adjustment
#[test]
fn violet_resolves_to_its_xy_with_a_dim_brightness_adjustment() {
    let r = resolve("violet").expect("violet is a CSS colour");
    assert_eq!(r.canonical, "violet");
    // CSS violet #EE82EE, bumped to 40% rather than the flat default 50%
    assert_xy(&r.command, "#EE82EE", 40);
}
