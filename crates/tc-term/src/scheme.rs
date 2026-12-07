//! Terminal colour schemes and the xterm 256-colour palette.

use egui::Color32;

#[derive(Clone, Debug, PartialEq)]
pub struct Scheme {
    pub name: &'static str,
    pub dark: bool,
    pub foreground: Color32,
    pub background: Color32,
    pub cursor: Color32,
    pub selection: Color32,
    /// ANSI 0–15: black, red, green, yellow, blue, magenta, cyan, white, then bright variants.
    pub ansi: [Color32; 16],
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

const fn scheme(
    name: &'static str,
    dark: bool,
    fg: u32,
    bg: u32,
    cursor: u32,
    selection: u32,
    ansi: [u32; 16],
) -> Scheme {
    let mut colors = [Color32::BLACK; 16];
    let mut i = 0;
    while i < 16 {
        colors[i] = hex(ansi[i]);
        i += 1;
    }
    Scheme {
        name,
        dark,
        foreground: hex(fg),
        background: hex(bg),
        cursor: hex(cursor),
        selection: hex(selection),
        ansi: colors,
    }
}

/// The schemes used when none is chosen.
pub const DEFAULT_DARK: &str = "TernaryCode Dark";
pub const DEFAULT_LIGHT: &str = "TernaryCode Light";

pub const SCHEMES: &[Scheme] = &[
    // Obsidian dark / Paper light, matching the unified Ternary v4 surface palette.
    scheme(
        "TernaryCode Dark",
        true,
        0xdcdee4,
        0x151517,
        0xededf0,
        0x1e3463,
        [
            0x28282d, 0xf07470, 0x7fd19a, 0xebc06a, 0x7aa7ff, 0xc49bff, 0x62ccd8, 0xc4c6cf,
            0x72737c, 0xf58c88, 0x96dfa9, 0xf2cf85, 0x99bdff, 0xd4b5ff, 0x7edae4, 0xededf0,
        ],
    ),
    scheme(
        "TernaryCode Light",
        false,
        0x1f2024,
        0xf3f2ed,
        0x1f2024,
        0xcad6ea,
        [
            0x1f2024, 0xb82925, 0x156f43, 0x8c5105, 0x1d58b8, 0x6d3ac4, 0x0d6d80, 0x737580,
            0x50525c, 0xcf3a36, 0x1e8451, 0xa36108, 0x2b68d4, 0x804dd6, 0x138296, 0x9a9ca6,
        ],
    ),
    scheme(
        "TernaryShell Dark",
        true,
        0xdcdee4,
        0x151517,
        0xededf0,
        0x2b285c,
        [
            0x28282d, 0xf07470, 0x7fd19a, 0xebc06a, 0x7aa7ff, 0xc49bff, 0x62ccd8, 0xc4c6cf,
            0x72737c, 0xf58c88, 0x96dfa9, 0xf2cf85, 0x99bdff, 0xd4b5ff, 0x7edae4, 0xededf0,
        ],
    ),
    scheme(
        "TernaryShell Light",
        false,
        0x1f2024,
        0xf3f2ed,
        0x1f2024,
        0xd3d1ec,
        [
            0x1f2024, 0xb82925, 0x156f43, 0x8c5105, 0x1d58b8, 0x6d3ac4, 0x0d6d80, 0x737580,
            0x50525c, 0xcf3a36, 0x1e8451, 0xa36108, 0x2b68d4, 0x804dd6, 0x138296, 0x9a9ca6,
        ],
    ),
    scheme(
        "Solarized Dark",
        true,
        0x839496,
        0x002b36,
        0x93a1a1,
        0x073642,
        [
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
            0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ],
    ),
    scheme(
        "Solarized Light",
        false,
        0x657b83,
        0xfdf6e3,
        0x586e75,
        0xeee8d5,
        [
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
            0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ],
    ),
    scheme(
        "Dracula",
        true,
        0xf8f8f2,
        0x282a36,
        0xf8f8f2,
        0x44475a,
        [
            0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
            0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
        ],
    ),
    scheme(
        "Nord",
        true,
        0xd8dee9,
        0x2e3440,
        0xd8dee9,
        0x434c5e,
        [
            0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
            0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
        ],
    ),
    scheme(
        "Gruvbox Dark",
        true,
        0xebdbb2,
        0x282828,
        0xebdbb2,
        0x504945,
        [
            0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
            0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
        ],
    ),
    scheme(
        "Tomorrow Night",
        true,
        0xc5c8c6,
        0x1d1f21,
        0xc5c8c6,
        0x373b41,
        [
            0x1d1f21, 0xcc6666, 0xb5bd68, 0xf0c674, 0x81a2be, 0xb294bb, 0x8abeb7, 0xc5c8c6,
            0x969896, 0xd54e53, 0xb9ca4a, 0xe7c547, 0x7aa6da, 0xc397d8, 0x70c0b1, 0xeaeaea,
        ],
    ),
    scheme(
        "GitHub Light",
        false,
        0x24292f,
        0xffffff,
        0x0969da,
        0xcce5ff,
        [
            0x24292f, 0xcf222e, 0x116329, 0x4d2d00, 0x0969da, 0x8250df, 0x1b7c83, 0x6e7781,
            0x57606a, 0xa40e26, 0x1a7f37, 0x633c01, 0x218bff, 0xa475f9, 0x3192aa, 0x8c959f,
        ],
    ),
    scheme(
        "Tokyo Night",
        true,
        0xc0caf5,
        0x1a1b26,
        0xc0caf5,
        0x283457,
        [
            0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
            0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
        ],
    ),
    scheme(
        "Tokyo Night Light",
        false,
        0x343b58,
        0xe6e7ed,
        0x343b58,
        0xc9d0e8,
        [
            0x343b58, 0x8c4351, 0x485e30, 0x8f5e15, 0x34548a, 0x5a4a78, 0x0f4b6e, 0x6c6e75,
            0x6172b0, 0x8c4351, 0x485e30, 0x8f5e15, 0x34548a, 0x5a4a78, 0x0f4b6e, 0x343b58,
        ],
    ),
    scheme(
        "Catppuccin Mocha",
        true,
        0xcdd6f4,
        0x1e1e2e,
        0xf5e0dc,
        0x313244,
        [
            0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xcba6f7, 0x94e2d5, 0xbac2de,
            0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xcba6f7, 0x94e2d5, 0xa6adc8,
        ],
    ),
    scheme(
        "Catppuccin Latte",
        false,
        0x4c4f69,
        0xeff1f5,
        0xdc8a78,
        0xd5d8e2,
        [
            0x5c5f77, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0x8839ef, 0x179299, 0xacb0be,
            0x6c6f85, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0x8839ef, 0x179299, 0x4c4f69,
        ],
    ),
    scheme(
        "Nord Light",
        false,
        0x2e3440,
        0xeceff4,
        0x2e3440,
        0xd0d9e6,
        [
            0x3b4252, 0xbf616a, 0x4f7a44, 0x9b6d1e, 0x3b6ea5, 0x7e548a, 0x2c788a, 0x677285,
            0x4c566a, 0xbf616a, 0x4f7a44, 0x9b6d1e, 0x3b6ea5, 0x7e548a, 0x2c788a, 0x2e3440,
        ],
    ),
    scheme(
        "Rose Pine",
        true,
        0xe0def4,
        0x191724,
        0xe0def4,
        0x2a273f,
        [
            0x26233a, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
            0x6e6a86, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
        ],
    ),
    scheme(
        "Rose Pine Dawn",
        false,
        0x575279,
        0xfaf4ed,
        0x575279,
        0xdfdad9,
        [
            0x575279, 0xb4637a, 0x286983, 0xea9d34, 0x56949f, 0x907aa9, 0xd7827e, 0x797593,
            0x9893a5, 0xb4637a, 0x286983, 0xea9d34, 0x56949f, 0x907aa9, 0xd7827e, 0x575279,
        ],
    ),
];

/// Looks up a scheme by name, falling back to the built-in dark or light default.
pub fn find(name: &str, dark: bool) -> &'static Scheme {
    SCHEMES
        .iter()
        .find(|s| s.name == name)
        .or_else(|| {
            let default = if dark { DEFAULT_DARK } else { DEFAULT_LIGHT };
            SCHEMES.iter().find(|s| s.name == default)
        })
        .unwrap_or(&SCHEMES[0])
}

/// Colour for an xterm palette index 16–255 (6×6×6 cube, then a 24-step grey ramp).
pub fn xterm_256(index: u8) -> Color32 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match index {
        16..=231 => {
            let i = index - 16;
            Color32::from_rgb(
                LEVELS[(i / 36) as usize],
                LEVELS[((i / 6) % 6) as usize],
                LEVELS[(i % 6) as usize],
            )
        }
        232..=255 => {
            let v = 8 + 10 * (index - 232);
            Color32::from_rgb(v, v, v)
        }
        _ => Color32::BLACK,
    }
}

impl Scheme {
    /// Palette colour 0–255 with this scheme's 16 ANSI colours.
    pub fn indexed(&self, index: u8) -> Color32 {
        if index < 16 {
            self.ansi[index as usize]
        } else {
            xterm_256(index)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette() {
        assert_eq!(xterm_256(16), Color32::from_rgb(0, 0, 0));
        assert_eq!(xterm_256(231), Color32::from_rgb(255, 255, 255));
        assert_eq!(xterm_256(196), Color32::from_rgb(255, 0, 0));
        assert_eq!(xterm_256(232), Color32::from_rgb(8, 8, 8));
        assert_eq!(xterm_256(255), Color32::from_rgb(238, 238, 238));
        assert_eq!(find("nope", false).name, "TernaryCode Light");
        assert_eq!(find("", true).name, "TernaryCode Dark");
        assert_eq!(find("TernaryShell Dark", true).name, "TernaryShell Dark");
        assert!(SCHEMES.iter().filter(|s| s.dark).count() >= 3);
    }
}
