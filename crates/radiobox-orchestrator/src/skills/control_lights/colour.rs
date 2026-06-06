//! Deterministic colour/white/scene resolution for the lights skill.
//!
//! A spoken `<description>` ("sea green", "candlelight", "dim evening",
//! "really bright warm white") is resolved here into a concrete
//! [`LightCommand::Set`] — **never** by the language model. The model (or
//! the regex path) only hands this module the raw text; every colour value
//! comes from a fixed table or a fixed conversion.
//!
//! Three resolution categories (see the light-control spec):
//! - **Named colours** — a W3C/CSS named-colour subset → fixed sRGB hex →
//!   Hue CIE `xy`. Default brightness 50 %, with a per-colour
//!   perceived-intensity adjustment for the few perceptually-dim colours.
//! - **White spectrum** — quality-of-white words → `color_temperature`
//!   mirek + a default brightness.
//! - **Scene / atmosphere** — abstract presets combining brightness with a
//!   colour or colour-temperature, optionally a dynamic effect.
//!
//! Verbosity + conflict (the parser, [`resolve`]):
//! - conversational filler is ignored (we scan for known tokens, not parse
//!   grammar);
//! - the most *specific* phrase wins (more words first), so "warm white"
//!   (white-tone) beats the bare named colour "white", and on a tie a
//!   colour **noun** beats a contradicting **adjective** ("cold amber" →
//!   amber);
//! - a brightness modifier ("bright", "dim", "N percent") layers on top.

use super::zone::{ColorTarget, LightCommand, LightState};

/// The resolved outcome of a `<description>`: the backend command plus the
/// canonical description string spoken back in the confirmation.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLight {
    pub command: LightCommand,
    /// Canonical, trimmed description for the spoken confirmation
    /// (`"sea green"`, `"bright warm white"`, `"dim evening"`).
    pub canonical: String,
}

/// Default brightness (%) for a named colour with no explicit modifier.
const DEFAULT_COLOUR_BRIGHTNESS: u8 = 50;

// ---------------------------------------------------------------------------
// Category A — named colours (W3C/CSS subset). Spoken-friendly key (lower,
// spaces collapsed at lookup time) → sRGB hex. This is the common subset of
// the W3C named-colour list plus a couple of widely-spoken aliases (e.g.
// "amber"); resolution still only ever matches a named entry, never an
// invented value. Extend freely — adding a row is the only step.
// ---------------------------------------------------------------------------
const NAMED_COLOURS: &[(&str, &str)] = &[
    ("red", "#FF0000"),
    ("green", "#008000"),
    ("lime", "#00FF00"),
    ("blue", "#0000FF"),
    ("yellow", "#FFFF00"),
    ("cyan", "#00FFFF"),
    ("aqua", "#00FFFF"),
    ("magenta", "#FF00FF"),
    ("fuchsia", "#FF00FF"),
    ("orange", "#FFA500"),
    ("amber", "#FFBF00"),
    ("gold", "#FFD700"),
    ("pink", "#FFC0CB"),
    ("hot pink", "#FF69B4"),
    ("deep pink", "#FF1493"),
    ("purple", "#800080"),
    ("violet", "#EE82EE"),
    ("indigo", "#4B0082"),
    ("turquoise", "#40E0D0"),
    ("teal", "#008080"),
    ("sea green", "#2E8B57"),
    ("see green", "#2E8B57"), // ASR homophone of "sea green" (/siː/)
    ("forest green", "#228B22"),
    ("spring green", "#00FF7F"),
    ("olive", "#808000"),
    ("lime green", "#32CD32"),
    ("sky blue", "#87CEEB"),
    ("light blue", "#ADD8E6"),
    ("royal blue", "#4169E1"),
    ("navy", "#000080"),
    ("steel blue", "#4682B4"),
    ("dodger blue", "#1E90FF"),
    ("coral", "#FF7F50"),
    ("salmon", "#FA8072"),
    ("tomato", "#FF6347"),
    ("crimson", "#DC143C"),
    ("maroon", "#800000"),
    ("brown", "#A52A2A"),
    ("chocolate", "#D2691E"),
    ("tan", "#D2B48C"),
    ("beige", "#F5F5DC"),
    ("khaki", "#F0E68C"),
    ("lavender", "#E6E6FA"),
    ("plum", "#DDA0DD"),
    ("orchid", "#DA70D6"),
    ("peach", "#FFDAB9"),
    ("mint", "#98FF98"),
    ("ivory", "#FFFFF0"),
    ("silver", "#C0C0C0"),
    ("gray", "#808080"),
    ("grey", "#808080"),
];

/// Named colours that read perceptually dim at the flat default and so get
/// a bumped brightness so they appear comparable. Key matches `NAMED_COLOURS`.
const DIM_COLOUR_BRIGHTNESS: &[(&str, u8)] = &[
    ("violet", 40),
    ("purple", 40),
    ("indigo", 40),
    ("navy", 40),
    ("blue", 45),
    ("maroon", 45),
];

// ---------------------------------------------------------------------------
// Category B — white spectrum. word/phrase → (mirek, default brightness %).
// Lower mirek = cooler/bluer, higher mirek = warmer. These double as the
// adjectives ("warm"/"cool"/"cold") that the conflict rule defers to a
// colour noun.
// ---------------------------------------------------------------------------
const WHITE_TONES: &[(&str, u16, u8)] = &[
    ("candlelight", 500, 20),
    ("moonlight", 250, 35),
    ("warm white", 370, 60),
    ("soft white", 400, 50),
    ("neutral white", 300, 60),
    ("cool white", 250, 60),
    ("daylight", 200, 70),
    ("warm", 370, 60),
    ("cool", 250, 60),
    ("cold", 250, 60),
];

// ---------------------------------------------------------------------------
// Category C — scene / atmosphere presets. phrase → (colour target,
// brightness %, dynamic). A `None` colour leaves the bulb's current colour
// and only sets brightness/effect.
// ---------------------------------------------------------------------------
struct ScenePreset {
    phrase: &'static str,
    color: Option<ColorTarget>,
    brightness: u8,
    dynamic: bool,
}

const SCENES: &[ScenePreset] = &[
    ScenePreset {
        phrase: "dim evening",
        color: Some(ColorTarget::Mirek(400)),
        brightness: 10,
        dynamic: false,
    },
    ScenePreset {
        phrase: "party mode",
        // A vivid magenta as the static fallback colour under the dynamic
        // loop, so a bridge that ignores the effect still looks "party".
        color: Some(ColorTarget::Xy { x: 0.385, y: 0.190 }),
        brightness: 80,
        dynamic: true,
    },
    ScenePreset {
        phrase: "party",
        color: Some(ColorTarget::Xy { x: 0.385, y: 0.190 }),
        brightness: 80,
        dynamic: true,
    },
];

/// A brightness modifier word → (brightness %, canonical adjective). The
/// canonical adjective is prefixed onto the spoken confirmation.
const BRIGHTNESS_WORDS: &[(&str, u8, &str)] = &[
    ("really bright", 85, "bright"),
    ("very bright", 85, "bright"),
    ("super bright", 90, "bright"),
    ("full brightness", 100, "full"),
    ("max brightness", 100, "full"),
    ("brightest", 100, "full"),
    ("brighter", 80, "bright"),
    ("bright", 85, "bright"),
    ("really dim", 15, "dim"),
    ("very dim", 15, "dim"),
    ("dimmer", 25, "dim"),
    ("dim", 20, "dim"),
    ("low", 25, "low"),
];

/// Convert a `#rrggbb` hex string to a Hue CIE `xy` chromaticity using the
/// gamma + matrix conversion the Hue developer docs document (sRGB → linear
/// → "Wide RGB D65" XYZ → xy). Returns `None` for an unparseable hex or a
/// colour with zero luminance (pure black) where `xy` is undefined.
pub fn hex_to_xy(hex: &str) -> Option<(f64, f64)> {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()? as f64 / 255.0;
    let g = u8::from_str_radix(&h[2..4], 16).ok()? as f64 / 255.0;
    let b = u8::from_str_radix(&h[4..6], 16).ok()? as f64 / 255.0;

    let expand = |c: f64| {
        if c > 0.04045 {
            ((c + 0.055) / 1.055).powf(2.4)
        } else {
            c / 12.92
        }
    };
    let (r, g, b) = (expand(r), expand(g), expand(b));

    let x = r * 0.649_926 + g * 0.103_455 + b * 0.197_109;
    let y = r * 0.234_327 + g * 0.743_075 + b * 0.022_598;
    let z = r * 0.000_000 + g * 0.053_077 + b * 1.035_763;
    let sum = x + y + z;
    if sum <= f64::EPSILON {
        return None;
    }
    Some((x / sum, y / sum))
}

/// Per-colour default brightness — the flat 50 % unless the colour is in
/// the perceptually-dim adjustment table.
fn default_brightness_for(colour_key: &str) -> u8 {
    DIM_COLOUR_BRIGHTNESS
        .iter()
        .find(|(k, _)| *k == colour_key)
        .map(|(_, b)| *b)
        .unwrap_or(DEFAULT_COLOUR_BRIGHTNESS)
}

/// Normalise: lowercase; keep letters, digits, spaces and `%` (for "50%");
/// map every other character to a space; then collapse runs of whitespace.
/// This lets "green." / "warm-white" / "to: amber" match cleanly.
fn normalise(text: &str) -> String {
    let cleaned: String = text
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '%' {
                c
            } else {
                ' '
            }
        })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// True when `phrase` appears in `haystack` on word boundaries. Both are
/// expected already normalised (lowercase, single-spaced).
fn contains_phrase(haystack: &str, phrase: &str) -> bool {
    let mut from = 0usize;
    let hbytes = haystack.as_bytes();
    while let Some(rel) = haystack[from..].find(phrase) {
        let pos = from + rel;
        let before_ok = pos == 0 || hbytes[pos - 1] == b' ';
        let after = pos + phrase.len();
        let after_ok = after == hbytes.len() || hbytes[after] == b' ';
        if before_ok && after_ok {
            return true;
        }
        from = pos + 1;
    }
    false
}

fn word_count(phrase: &str) -> usize {
    phrase.split(' ').count()
}

/// The category a matched phrase belongs to, used for tie-breaking when two
/// phrases match with the same word-count (colour noun beats white-tone
/// adjective). Higher wins.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Category {
    White = 0,
    Named = 1,
    Scene = 2,
}

/// Parse an explicit brightness from the text: a `BRIGHTNESS_WORDS` modifier
/// or an "N percent" / "N%" form. Returns `(brightness, canonical_adjective)`.
fn parse_brightness(text: &str) -> Option<(u8, Option<&'static str>)> {
    // "N percent" / "N%" wins if present — it's the most explicit.
    if let Some(pct) = parse_percent(text) {
        return Some((pct, None));
    }
    // Modifiers are checked longest-first (the table is ordered so multi-word
    // forms precede their single-word prefixes).
    for (word, pct, canonical) in BRIGHTNESS_WORDS {
        if contains_phrase(text, word) {
            return Some((*pct, Some(*canonical)));
        }
    }
    None
}

/// Extract an "N percent" / "N%" brightness, clamped to 0..=100.
fn parse_percent(text: &str) -> Option<u8> {
    let tokens: Vec<&str> = text.split(' ').collect();
    for (i, tok) in tokens.iter().enumerate() {
        // "50%" inline
        if let Some(num) = tok.strip_suffix('%') {
            if let Ok(v) = num.parse::<u32>() {
                return Some(v.min(100) as u8);
            }
        }
        // "50 percent"
        if i + 1 < tokens.len() && (tokens[i + 1] == "percent" || tokens[i + 1] == "%") {
            if let Ok(v) = tok.parse::<u32>() {
                return Some(v.min(100) as u8);
            }
        }
    }
    None
}

/// Resolve a raw spoken `<description>` to a [`ResolvedLight`], or `None`
/// when it matches no named colour, white tone, or scene (the skill then
/// does not claim and routing falls through to the aggregator).
pub fn resolve(description: &str) -> Option<ResolvedLight> {
    let text = normalise(description);
    if text.is_empty() {
        return None;
    }

    // Collect every matching phrase across the three tables, then pick the
    // most specific: more words first, then category (scene > named > white)
    // so a colour noun beats a contradicting white adjective on a tie.
    let mut best: Option<(usize, Category, MatchKind)> = None;
    let mut consider = |words: usize, cat: Category, kind: MatchKind| {
        let key = (words, cat);
        let better = match &best {
            None => true,
            Some((w, c, _)) => key > (*w, *c),
        };
        if better {
            best = Some((words, cat, kind));
        }
    };

    for s in SCENES {
        if contains_phrase(&text, s.phrase) {
            consider(word_count(s.phrase), Category::Scene, MatchKind::Scene(s));
        }
    }
    for (name, hex) in NAMED_COLOURS {
        if contains_phrase(&text, name) {
            consider(
                word_count(name),
                Category::Named,
                MatchKind::Named { name, hex },
            );
        }
    }
    for (word, mirek, default_b) in WHITE_TONES {
        if contains_phrase(&text, word) {
            consider(
                word_count(word),
                Category::White,
                MatchKind::White {
                    word,
                    mirek: *mirek,
                    default_b: *default_b,
                },
            );
        }
    }

    let (_, _, kind) = best?;
    let brightness = parse_brightness(&text);

    match kind {
        MatchKind::Scene(s) => {
            // A scene carries its own brightness mood; only an explicit
            // percent overrides it (an adjective like "dim" is often part of
            // the scene phrase itself, e.g. "dim evening"). The canonical is
            // the scene phrase.
            let bright = parse_percent(&text).unwrap_or(s.brightness);
            Some(ResolvedLight {
                command: LightCommand::Set(LightState {
                    color: s.color,
                    brightness: Some(bright),
                    dynamic: s.dynamic,
                }),
                canonical: s.phrase.to_string(),
            })
        }
        MatchKind::Named { name, hex } => {
            let (x, y) = hex_to_xy(hex)?;
            let bright = brightness
                .map(|(b, _)| b)
                .unwrap_or_else(|| default_brightness_for(name));
            let canonical = with_modifier(brightness.and_then(|(_, m)| m), name);
            Some(ResolvedLight {
                command: LightCommand::Set(LightState {
                    color: Some(ColorTarget::Xy { x, y }),
                    brightness: Some(bright),
                    dynamic: false,
                }),
                canonical,
            })
        }
        MatchKind::White {
            word,
            mirek,
            default_b,
        } => {
            let bright = brightness.map(|(b, _)| b).unwrap_or(default_b);
            let canonical = with_modifier(brightness.and_then(|(_, m)| m), word);
            Some(ResolvedLight {
                command: LightCommand::Set(LightState {
                    color: Some(ColorTarget::Mirek(mirek)),
                    brightness: Some(bright),
                    dynamic: false,
                }),
                canonical,
            })
        }
    }
}

enum MatchKind {
    Scene(&'static ScenePreset),
    Named {
        name: &'static str,
        hex: &'static str,
    },
    White {
        word: &'static str,
        mirek: u16,
        default_b: u8,
    },
}

/// Build the canonical description, prefixing a brightness adjective when one
/// was supplied ("bright" + "warm white" → "bright warm white").
fn with_modifier(modifier: Option<&str>, base: &str) -> String {
    match modifier {
        Some(m) => format!("{m} {base}"),
        None => base.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 0.01, "expected {b}, got {a}");
    }

    #[test]
    fn sea_green_converts_to_expected_xy() {
        let (x, y) = hex_to_xy("#2E8B57").unwrap();
        approx(x, 0.168);
        approx(y, 0.533);
    }

    #[test]
    fn violet_converts_to_expected_xy() {
        let (x, y) = hex_to_xy("#EE82EE").unwrap();
        approx(x, 0.368);
        approx(y, 0.190);
    }

    #[test]
    fn pure_black_has_no_xy() {
        assert!(hex_to_xy("#000000").is_none());
    }

    #[test]
    fn sea_green_resolves_to_xy_default_brightness() {
        let r = resolve("sea green").unwrap();
        assert_eq!(r.canonical, "sea green");
        match r.command {
            LightCommand::Set(LightState {
                color: Some(ColorTarget::Xy { x, y }),
                brightness: Some(50),
                dynamic: false,
            }) => {
                approx(x, 0.168);
                approx(y, 0.533);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn violet_gets_dim_adjustment() {
        let r = resolve("violet").unwrap();
        match r.command {
            LightCommand::Set(LightState {
                brightness: Some(40),
                ..
            }) => {}
            other => panic!("expected violet at 40%, got {other:?}"),
        }
    }

    #[test]
    fn candlelight_resolves_to_warm_mirek() {
        let r = resolve("candlelight").unwrap();
        assert_eq!(
            r.command,
            LightCommand::Set(LightState {
                color: Some(ColorTarget::Mirek(500)),
                brightness: Some(20),
                dynamic: false,
            })
        );
    }

    #[test]
    fn moonlight_resolves_to_cooler_mirek() {
        let r = resolve("moonlight").unwrap();
        assert_eq!(
            r.command,
            LightCommand::Set(LightState {
                color: Some(ColorTarget::Mirek(250)),
                brightness: Some(35),
                dynamic: false,
            })
        );
    }

    #[test]
    fn dim_evening_resolves_to_low_warm_scene() {
        let r = resolve("dim evening").unwrap();
        assert_eq!(r.canonical, "dim evening");
        assert_eq!(
            r.command,
            LightCommand::Set(LightState {
                color: Some(ColorTarget::Mirek(400)),
                brightness: Some(10),
                dynamic: false,
            })
        );
    }

    #[test]
    fn party_mode_resolves_to_dynamic_loop() {
        let r = resolve("party mode").unwrap();
        assert_eq!(r.canonical, "party mode");
        match r.command {
            LightCommand::Set(LightState {
                brightness: Some(80),
                dynamic: true,
                ..
            }) => {}
            other => panic!("expected dynamic party at 80%, got {other:?}"),
        }
    }

    #[test]
    fn verbose_input_trims_to_bright_warm_white() {
        let r = resolve("really bright warm white because we are eating").unwrap();
        assert_eq!(r.canonical, "bright warm white");
        assert_eq!(
            r.command,
            LightCommand::Set(LightState {
                color: Some(ColorTarget::Mirek(370)),
                brightness: Some(85),
                dynamic: false,
            })
        );
    }

    #[test]
    fn cold_amber_resolves_in_favour_of_the_colour_noun() {
        // "cold" (white-tone adjective) vs "amber" (colour noun) — same
        // word-count, colour noun wins.
        let r = resolve("cold amber").unwrap();
        assert_eq!(r.canonical, "amber");
        match r.command {
            LightCommand::Set(LightState {
                color: Some(ColorTarget::Xy { .. }),
                ..
            }) => {}
            other => panic!("expected amber xy, got {other:?}"),
        }
    }

    #[test]
    fn warm_white_beats_bare_named_white() {
        // "warm white" (2-word white-tone) must beat the 1-word named "white"
        // — though "white" isn't even in our table, this pins specificity.
        let r = resolve("warm white").unwrap();
        assert_eq!(
            r.command,
            LightCommand::Set(LightState {
                color: Some(ColorTarget::Mirek(370)),
                brightness: Some(60),
                dynamic: false,
            })
        );
    }

    #[test]
    fn explicit_percent_overrides_default() {
        let r = resolve("set the lights to red at 30 percent").unwrap();
        match r.command {
            LightCommand::Set(LightState {
                brightness: Some(30),
                ..
            }) => {}
            other => panic!("expected 30%, got {other:?}"),
        }
    }

    #[test]
    fn unresolvable_description_is_none() {
        assert!(resolve("banana milkshake").is_none());
        assert!(resolve("").is_none());
    }

    #[test]
    fn see_green_homophone_resolves_to_sea_green() {
        // ASR commonly hears "sea green" as "see green" (homophones).
        let see = resolve("see green").unwrap();
        let sea = resolve("sea green").unwrap();
        assert_eq!(see.command, sea.command, "same xy as sea green");
    }

    #[test]
    fn trailing_punctuation_does_not_break_matching() {
        // ASR/LLM text may carry punctuation — it must not defeat the
        // word-boundary scan.
        assert_eq!(resolve("set it to sea green.").unwrap().canonical, "sea green");
        assert_eq!(resolve("amber!").unwrap().canonical, "amber");
    }
}
