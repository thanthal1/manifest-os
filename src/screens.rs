//! How big the installer is drawn on the live ISO. Its kiosk compositor (cage)
//! shows every screen pixel for pixel, which is tiny on a high-density one, so
//! the installer has it scale them before it draws anything.

use serde::Deserialize;
use std::process::Command;

/// Set by the live ISO's `.zlogin`: the compositor is the installer's own.
/// Anywhere else the screens are somebody's desktop, and are left alone.
pub const KIOSK: &str = "MANIFEST_OS_KIOSK";

/// A screen, as `wlr-randr --json` has it.
#[derive(Debug, Deserialize)]
struct Screen {
    name: String,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    physical_size: Size,
    #[serde(default)]
    modes: Vec<Mode>,
}

/// In mm. A virtual screen, and many a projector, says 0.
#[derive(Debug, Default, Deserialize)]
struct Size {
    width: u32,
}

#[derive(Debug, Deserialize)]
struct Mode {
    width: u32,
    height: u32,
    #[serde(default)]
    current: bool,
}

/// Scale the kiosk's screens, each as it needs. Whether that's been seen to, so
/// that nothing else has to make up for it.
pub fn scale() -> bool {
    if std::env::var_os(KIOSK).is_none() {
        return false;
    }
    let listed = Command::new("wlr-randr").arg("--json").output().ok().filter(|o| o.status.success());
    let Some(screens) = listed.and_then(|o| serde_json::from_slice::<Vec<Screen>>(&o.stdout).ok()) else {
        eprintln!("can't tell what screens there are, so only the text is scaled");
        return false;
    };
    let mut all = true;
    for screen in screens.iter().filter(|s| s.enabled) {
        let Some(mode) = screen.modes.iter().find(|m| m.current) else { continue };
        let scale = scale_for(mode.width, mode.height, screen.physical_size.width);
        eprintln!("{}: {}x{}, {} mm wide, at {scale}", screen.name, mode.width, mode.height, screen.physical_size.width);
        if scale > 1.0 {
            let set = Command::new("wlr-randr").args(["--output", &screen.name, "--scale", &scale.to_string()]).status();
            all &= set.is_ok_and(|s| s.success());
        }
    }
    all
}

/// The scale for a screen of this many pixels, `mm` wide: about 140 pixels to an
/// inch, in quarters, as niri picks it. However big it is there are never more
/// than 1440 lines, since a 4K television is looked at from further away, and
/// never so few that a page doesn't fit.
fn scale_for(width: u32, height: u32, mm: u32) -> f64 {
    let (width, height) = (f64::from(width), f64::from(height));
    let by_size = match mm {
        // It doesn't say. That many pixels are most often on a small one.
        0 if width >= 3840.0 => 2.0,
        0 if width >= 2560.0 => 1.5,
        0 => 1.0,
        mm => width * 25.4 / f64::from(mm) / 140.0,
    };
    let quarters = |s: f64| (s * 4.0).round() / 4.0;
    let fits = ((width / 960.0).min(height / 640.0) * 4.0).floor() / 4.0;
    quarters(by_size.max(height / 1440.0)).min(fits).clamp(1.0, 4.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_pixels_are_scaled_and_big_ones_arent() {
        for (what, width, height, mm, scale) in [
            ("a 14-inch 2880x1800 laptop", 2880, 1800, 300, 1.75),
            ("a 13-inch 4K laptop", 3840, 2400, 288, 2.5),
            ("a 14-inch full HD laptop", 1920, 1080, 309, 1.25),
            ("a 15.6-inch 1366x768 laptop", 1366, 768, 344, 1.0),
            ("a 24-inch full HD monitor", 1920, 1080, 531, 1.0),
            ("a 27-inch QHD monitor", 2560, 1440, 597, 1.0),
            ("a 34-inch ultrawide", 3440, 1440, 797, 1.0),
            ("a 27-inch 4K monitor", 3840, 2160, 597, 1.5),
            ("a 55-inch 4K television", 3840, 2160, 1210, 1.5),
            ("a 27-inch 5K monitor", 5120, 2880, 597, 2.0),
            ("a virtual machine", 1280, 800, 0, 1.0),
            ("a 4K screen that doesn't say its size", 3840, 2160, 0, 2.0),
            ("a small one of many pixels", 1920, 1200, 150, 1.75),
        ] {
            assert_eq!(scale_for(width, height, mm), scale, "{what}");
        }
    }

    #[test]
    fn what_wlr_randr_says_is_read() {
        let said = r#"[{"name":"eDP-1","description":"x","make":null,"physical_size":{"width":300,"height":190},"enabled":true,
            "modes":[{"width":2880,"height":1800,"refresh":90.0,"preferred":true,"current":true}],"scale":1.0},
            {"name":"HDMI-A-1","enabled":false,"modes":[]}]"#;
        let screens: Vec<Screen> = serde_json::from_str(said).unwrap();
        assert_eq!((screens.len(), screens[0].physical_size.width, screens[0].modes[0].current), (2, 300, true));
        assert!(!screens[1].enabled);
    }
}
