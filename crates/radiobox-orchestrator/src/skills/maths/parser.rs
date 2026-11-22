use std::sync::LazyLock;

use radiobox_voice::types::{ParsedCommand, ResolvedPlayable};
use regex::Regex;

use super::units::{normalise_ingredient, normalise_unit};

// ---------------------------------------------------------------------------
// Pre-normalisation helpers
// ---------------------------------------------------------------------------

fn normalise_input(utterance: &str) -> String {
    let lower = utterance.to_ascii_lowercase();
    let collapsed: String = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    // ASR transcripts include sentence punctuation (`?`, `.`, `!`) and the
    // wake phrase is often comma-separated ("jarvis, what's..."). Strip both
    // before the matchers run so the regex shapes don't have to be punctuation-
    // tolerant individually.
    let trimmed = collapsed.trim_end_matches(|c: char| matches!(c, '?' | '.' | '!'));
    let s = strip_wake_phrase(trimmed);
    let s = strip_question_prefix(s);
    s.trim().to_string()
}

fn strip_wake_phrase(s: &str) -> &str {
    for prefix in &[
        "hey jarvis, ",
        "hey jarvis ",
        "hi jarvis, ",
        "hi jarvis ",
        "jarvis, ",
        "jarvis ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest;
        }
    }
    if s == "hey jarvis" || s == "hi jarvis" || s == "jarvis" {
        return "";
    }
    s
}

fn strip_question_prefix(s: &str) -> &str {
    for prefix in &["what's ", "whats ", "what is "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest;
        }
    }
    s
}

// ---------------------------------------------------------------------------
// 4.1  Number-word lexer
// ---------------------------------------------------------------------------

/// A recognised fraction: word forms, rational form (numer/denom), and f64 value.
struct Fraction {
    words: &'static [&'static str],
    numer: u64,
    denom: u64,
    value: f64,
}

static FRACTIONS: &[Fraction] = &[
    Fraction {
        words: &["three quarters"],
        numer: 3,
        denom: 4,
        value: 0.75,
    },
    Fraction {
        words: &["two thirds"],
        numer: 2,
        denom: 3,
        value: 2.0 / 3.0,
    },
    Fraction {
        words: &["two fifths"],
        numer: 2,
        denom: 5,
        value: 0.4,
    },
    Fraction {
        words: &["three fifths"],
        numer: 3,
        denom: 5,
        value: 0.6,
    },
    Fraction {
        words: &["four fifths"],
        numer: 4,
        denom: 5,
        value: 0.8,
    },
    Fraction {
        words: &["a half", "half"],
        numer: 1,
        denom: 2,
        value: 0.5,
    },
    Fraction {
        words: &["a third", "one third"],
        numer: 1,
        denom: 3,
        value: 1.0 / 3.0,
    },
    Fraction {
        words: &["a quarter", "one quarter"],
        numer: 1,
        denom: 4,
        value: 0.25,
    },
    Fraction {
        words: &["a fifth", "one fifth"],
        numer: 1,
        denom: 5,
        value: 0.2,
    },
];

/// If `s` starts with a known fraction phrase, return `(value, expr_string, matched_byte_len)`.
/// The expr_string is the rational form `(numer/denom)`.
fn match_fraction_prefix(s: &str) -> Option<(f64, String, usize)> {
    for frac in FRACTIONS {
        for &word in frac.words {
            if s == word
                || s.starts_with(&format!("{word} "))
                || s.starts_with(&format!("{word}\t"))
            {
                let expr = format!("({}/{})", frac.numer, frac.denom);
                return Some((frac.value, expr, word.len()));
            }
        }
    }
    None
}

fn word_to_single_number(s: &str) -> Option<u64> {
    match s {
        "zero" => Some(0),
        "one" | "a" | "an" => Some(1),
        "two" => Some(2),
        "three" => Some(3),
        "four" => Some(4),
        "five" => Some(5),
        "six" => Some(6),
        "seven" => Some(7),
        "eight" => Some(8),
        "nine" => Some(9),
        "ten" => Some(10),
        "eleven" => Some(11),
        "twelve" => Some(12),
        "thirteen" => Some(13),
        "fourteen" => Some(14),
        "fifteen" => Some(15),
        "sixteen" => Some(16),
        "seventeen" => Some(17),
        "eighteen" => Some(18),
        "nineteen" => Some(19),
        "twenty" => Some(20),
        "thirty" => Some(30),
        "forty" => Some(40),
        "fifty" => Some(50),
        "sixty" => Some(60),
        "seventy" => Some(70),
        "eighty" => Some(80),
        "ninety" => Some(90),
        _ => None,
    }
}

fn word_to_units(s: &str) -> Option<u64> {
    match s {
        "one" | "a" | "an" => Some(1),
        "two" => Some(2),
        "three" => Some(3),
        "four" => Some(4),
        "five" => Some(5),
        "six" => Some(6),
        "seven" => Some(7),
        "eight" => Some(8),
        "nine" => Some(9),
        _ => None,
    }
}

fn word_to_tens(s: &str) -> Option<u64> {
    match s {
        "twenty" => Some(20),
        "thirty" => Some(30),
        "forty" => Some(40),
        "fifty" => Some(50),
        "sixty" => Some(60),
        "seventy" => Some(70),
        "eighty" => Some(80),
        "ninety" => Some(90),
        _ => None,
    }
}

fn parse_word_below_hundred(s: &str) -> Option<u64> {
    if let Some(v) = word_to_single_number(s) {
        return Some(v);
    }
    let parts: Vec<&str> = s.splitn(2, ' ').collect();
    if parts.len() == 2 {
        let tens = word_to_tens(parts[0])?;
        let units = word_to_units(parts[1])?;
        if units == 0 {
            return None;
        }
        return Some(tens + units);
    }
    None
}

// Spelled-out integers above 999 fall through to the scoped Gemma fallback
// per spec scenario `Gemma fallback handles a long-tail phrasing the parser misses`.
fn parse_hundreds(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.splitn(3, ' ').collect();
    if parts.len() < 2 || parts[1] != "hundred" {
        return None;
    }
    let hundreds = word_to_units(parts[0])? * 100;
    if parts.len() == 2 {
        return Some(hundreds);
    }
    let remainder_str = parts[2];
    let remainder_stripped = remainder_str.strip_prefix("and ").unwrap_or(remainder_str);
    let below = parse_word_below_hundred(remainder_stripped)?;
    Some(hundreds + below)
}

/// Parse a pure integer from either digit form or word form.
fn parse_integer(s: &str) -> Option<f64> {
    if let Ok(v) = s.parse::<f64>() {
        return Some(v);
    }
    if let Some(v) = parse_hundreds(s) {
        return Some(v as f64);
    }
    parse_word_below_hundred(s).map(|v| v as f64)
}

/// Try to parse a mixed number like "1 and a half" or "two and a quarter".
fn parse_mixed_number(s: &str) -> Option<(f64, String)> {
    static MIXED_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.+?)\s+and\s+(.+)$").unwrap());
    let caps = MIXED_RE.captures(s)?;
    let int_str = caps.get(1)?.as_str();
    let frac_str = caps.get(2)?.as_str();
    let int_val = parse_integer(int_str)?;
    let (frac_val, _, _) = match_fraction_prefix(frac_str)?;
    let total = int_val + frac_val;
    Some((total, fmt_num(total)))
}

/// Format a number for use in an expression string.
fn fmt_num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

/// Parse a number string, returning `(value, expression_token)`.
/// Mixed numbers are tried first, then pure fractions, then digit/word integers.
pub fn parse_number(s: &str) -> Option<(f64, String)> {
    let s = s.trim();
    if let Some((v, expr)) = parse_mixed_number(s) {
        return Some((v, expr));
    }
    if let Some((v, expr, len)) = match_fraction_prefix(s) {
        if len == s.len() {
            return Some((v, expr));
        }
    }
    if let Ok(v) = s.parse::<f64>() {
        return Some((v, fmt_num(v)));
    }
    if let Some(v) = parse_integer(s) {
        return Some((v, fmt_num(v)));
    }
    None
}

// ---------------------------------------------------------------------------
// Helpers for building ParsedCommand values
// ---------------------------------------------------------------------------

fn make_calculate(utterance: &str, expression: String) -> ParsedCommand {
    ParsedCommand {
        playable: ResolvedPlayable::Calculate { expression },
        heard_text: utterance.to_string(),
    }
}

fn make_convert(
    utterance: &str,
    value: f64,
    from_unit: impl Into<String>,
    to_unit: impl Into<String>,
    ingredient: Option<String>,
) -> ParsedCommand {
    ParsedCommand {
        playable: ResolvedPlayable::Convert {
            value,
            from_unit: from_unit.into(),
            to_unit: to_unit.into(),
            ingredient,
        },
        heard_text: utterance.to_string(),
    }
}

// ---------------------------------------------------------------------------
// 4.2  Calculate-shape matchers
// ---------------------------------------------------------------------------

/// Strip one trailing recognised-unit token from a string like "400 ml".
fn strip_trailing_unit(s: &str) -> &str {
    if let Some(pos) = s.rfind(' ') {
        let suffix = &s[pos + 1..];
        if normalise_unit(suffix).is_some() {
            return &s[..pos];
        }
    }
    s
}

fn match_percent(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.+?)\s*(?:percent\s+of|%\s*of)\s+(.+)$").unwrap());
    let caps = RE.captures(norm)?;
    let lhs = caps.get(1)?.as_str().trim();
    let rhs = caps.get(2)?.as_str().trim();
    let rhs_stripped = strip_trailing_unit(rhs);
    let (_, lhs_expr) = parse_number(lhs)?;
    let (_, rhs_expr) = parse_number(rhs_stripped)?;
    Some(make_calculate(
        utterance,
        format!("({lhs_expr}/100)*{rhs_expr}"),
    ))
}

fn match_fraction_of(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    let (_, frac_expr, frac_len) = match_fraction_prefix(norm)?;
    let rest = norm[frac_len..].trim_start();
    let rest = rest.strip_prefix("of ")?;
    // Reject if this looks like an ingredient-density shape ("<vol> of <ing>").
    // (Ingredient matchers have higher priority anyway, so this is belt-and-braces.)
    let rest_stripped = strip_trailing_unit(rest);
    let (_, rhs_expr) = parse_number(rest_stripped)?;
    // frac_expr is already in parenthesised form like "(3/4)", so no extra parens needed.
    Some(make_calculate(utterance, format!("{frac_expr}*{rhs_expr}")))
}

fn match_arithmetic(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(.+?)\s+(plus|minus|times|divided\s+by|\+|-|\*|/)\s+(.+)$").unwrap()
    });
    let caps = RE.captures(norm)?;
    let lhs = caps.get(1)?.as_str().trim();
    let op_word = caps.get(2)?.as_str();
    let rhs = caps.get(3)?.as_str().trim();
    let (_, lhs_expr) = parse_number(lhs)?;
    let (_, rhs_expr) = parse_number(rhs)?;
    let op_sym = match op_word {
        "plus" | "+" => "+",
        "minus" | "-" => "-",
        "times" | "*" => "*",
        s if s.starts_with("divided") => "/",
        "/" => "/",
        _ => return None,
    };
    Some(make_calculate(
        utterance,
        format!("{lhs_expr} {op_sym} {rhs_expr}"),
    ))
}

fn match_multiplier_verb(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(triple|double|halve)\s+(.+)$").unwrap());
    let caps = RE.captures(norm)?;
    let verb = caps.get(1)?.as_str();
    let rest = caps.get(2)?.as_str().trim();
    let rest_num = strip_trailing_unit(rest);
    let (_, num_expr) = parse_number(rest_num)?;
    let expr = match verb {
        "triple" => format!("3*{num_expr}"),
        "double" => format!("2*{num_expr}"),
        "halve" => format!("{num_expr}/2"),
        _ => return None,
    };
    Some(make_calculate(utterance, expr))
}

fn match_recipe_scaling(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    // Only attempt when "scale" prefix OR servings/portions/people/guests anchor.
    let has_scale = norm.starts_with("scale");
    let has_anchor = norm.contains("serving")
        || norm.contains("portion")
        || norm.contains("people")
        || norm.contains("guests");
    if !has_scale && !has_anchor {
        return None;
    }
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:scale\s+(?:this\s+)?(?:recipe\s+)?(?:down\s+)?(?:from\s+))?(\d+(?:\.\d+)?|[a-z]+(?:\s+[a-z]+)*?)\s+to\s+(\d+(?:\.\d+)?|[a-z]+(?:\s+[a-z]+)*?)(?:\s+(?:servings?|portions?|people|guests))?$",
        )
        .unwrap()
    });
    let caps = RE.captures(norm)?;
    let lhs = caps.get(1)?.as_str().trim();
    let rhs_raw = caps.get(2)?.as_str().trim();
    // Clean anchoring words that the regex may have captured.
    let rhs = rhs_raw
        .trim_end_matches("servings")
        .trim_end_matches("serving")
        .trim_end_matches("portions")
        .trim_end_matches("portion")
        .trim_end_matches("people")
        .trim_end_matches("guests")
        .trim();
    let (_, lhs_expr) = parse_number(lhs)?;
    let (_, rhs_expr) = parse_number(rhs)?;
    Some(make_calculate(utterance, format!("{rhs_expr}/{lhs_expr}")))
}

// ---------------------------------------------------------------------------
// 4.3  Convert-shape matchers (no ingredient)
// ---------------------------------------------------------------------------

/// Split "<num> <unit>" string by finding the last space.
fn split_num_unit(s: &str) -> Option<(f64, &'static str)> {
    let pos = s.rfind(' ')?;
    let unit_str = &s[pos + 1..];
    let num_str = &s[..pos];
    let canon = normalise_unit(unit_str)?;
    let (v, _) = parse_number(num_str)?;
    Some((v, canon))
}

/// Returns true if the canonical unit is a volume unit.
fn is_volume_unit(canon: &str) -> bool {
    matches!(canon, "ml" | "l" | "cup" | "tbsp" | "tsp" | "fl_oz")
}

/// Split "<num> <vol-unit>" — same as split_num_unit but only accepts volume units.
fn split_num_vol_unit(s: &str) -> Option<(f64, &'static str)> {
    let (v, canon) = split_num_unit(s)?;
    if is_volume_unit(canon) {
        Some((v, canon))
    } else {
        None
    }
}

fn match_convert_explicit(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    let body = norm.strip_prefix("convert ")?;
    match_bare_convert(utterance, body)
}

fn match_how_many(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^how\s+many\s+(.+?)\s+in\s+(a|an|one|\d+(?:\.\d+)?)\s+(.+)$").unwrap()
    });
    let caps = RE.captures(norm)?;
    let to_unit_raw = caps.get(1)?.as_str().trim();
    let count_str = caps.get(2)?.as_str();
    let from_unit_raw = caps.get(3)?.as_str().trim();
    let to_unit = normalise_unit(to_unit_raw)?;
    let from_unit = normalise_unit(from_unit_raw)?;
    let value = match count_str {
        "a" | "an" | "one" => 1.0,
        s => s.parse::<f64>().ok()?,
    };
    Some(make_convert(utterance, value, from_unit, to_unit, None))
}

fn match_bare_convert(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.+?)\s+(?:in|to)\s+(.+)$").unwrap());
    let caps = RE.captures(norm)?;
    let lhs = caps.get(1)?.as_str().trim();
    let to_unit_raw = caps.get(2)?.as_str().trim();
    let to_unit = normalise_unit(to_unit_raw)?;
    let (value, from_unit) = split_num_unit(lhs)?;
    Some(make_convert(utterance, value, from_unit, to_unit, None))
}

// ---------------------------------------------------------------------------
// 4.4  Ingredient-density matchers
// ---------------------------------------------------------------------------

// "how much does (a|one|<num>) <vol-unit> of <ingredient> weigh"
fn match_how_much_weigh(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:how\s+much\s+does\s+)?(a|an|one|\d+(?:\.\d+)?)\s+(.+?)\s+of\s+(.+?)\s+weigh$",
        )
        .unwrap()
    });
    let caps = RE.captures(norm)?;
    let count_str = caps.get(1)?.as_str().trim();
    let vol_unit_raw = caps.get(2)?.as_str().trim();
    let ingredient_raw = caps.get(3)?.as_str().trim();
    let vol_unit = normalise_unit(vol_unit_raw)?;
    let ingredient_canon = normalise_ingredient(ingredient_raw)?;
    let value = match count_str {
        "a" | "an" | "one" => 1.0,
        s => s.parse::<f64>().ok()?,
    };
    Some(make_convert(
        utterance,
        value,
        vol_unit,
        "g",
        Some(ingredient_canon.to_string()),
    ))
}

// "how many <unit> in (a|an|one|<num>) <vol-unit> of <ingredient>"
fn match_how_many_ingredient(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^how\s+many\s+(.+?)\s+in\s+(a|an|one|\d+(?:\.\d+)?)\s+(.+?)\s+of\s+(.+)$")
            .unwrap()
    });
    let caps = RE.captures(norm)?;
    let to_unit_raw = caps.get(1)?.as_str().trim();
    let count_str = caps.get(2)?.as_str();
    let from_unit_raw = caps.get(3)?.as_str().trim();
    let ingredient_raw = caps.get(4)?.as_str().trim();
    let to_unit = normalise_unit(to_unit_raw)?;
    let from_unit = normalise_unit(from_unit_raw)?;
    let ingredient_canon = normalise_ingredient(ingredient_raw)?;
    let value = match count_str {
        "a" | "an" | "one" => 1.0,
        s => s.parse::<f64>().ok()?,
    };
    Some(make_convert(
        utterance,
        value,
        from_unit,
        to_unit,
        Some(ingredient_canon.to_string()),
    ))
}

// "<frac|num> <vol-unit> of <ingredient> in/to <mass-unit>"
// Also handles: "<frac> of (a|an|one|N) <vol-unit> of <ingredient> in/to <mass-unit>"
fn match_vol_ingredient_in_unit(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.+?)\s+(?:in|to)\s+(.+)$").unwrap());
    let caps = RE.captures(norm)?;
    let lhs = caps.get(1)?.as_str().trim();
    let to_unit_raw = caps.get(2)?.as_str().trim();
    let to_unit = normalise_unit(to_unit_raw)?;

    // Try fractional prefix: "<frac> of (a|an|one|N) <vol-unit> of <ingredient>"
    if let Some((frac_val, _, frac_len)) = match_fraction_prefix(lhs) {
        let rest = lhs[frac_len..].trim_start();
        if let Some(rest2) = rest.strip_prefix("of ") {
            // rest2 is "(a|an|one) <vol-unit> of <ingredient>"
            if let Some(cmd) = parse_frac_count_vol_ingredient(utterance, rest2, frac_val, to_unit)
            {
                return Some(cmd);
            }
        }
    }

    // Try direct form: "<num> <vol-unit> of <ingredient>"
    let of_pos = lhs.find(" of ")?;
    let num_vol_part = &lhs[..of_pos];
    let ingredient_raw = lhs[of_pos + 4..].trim();
    let ingredient_canon = normalise_ingredient(ingredient_raw)?;
    // Only match if from-unit is a volume unit (not stick or mass etc.).
    let (value, vol_unit) = split_num_vol_unit(num_vol_part)?;
    Some(make_convert(
        utterance,
        value,
        vol_unit,
        to_unit,
        Some(ingredient_canon.to_string()),
    ))
}

/// Parse "(a|an|one|<num>) <vol-unit> of <ingredient>" given an already-resolved fraction value.
/// Used for "three quarters of a cup of sugar in grams".
fn parse_frac_count_vol_ingredient(
    utterance: &str,
    s: &str,
    frac_val: f64,
    to_unit: &'static str,
) -> Option<ParsedCommand> {
    // s is e.g. "a cup of sugar"
    let of_pos = s.find(" of ")?;
    let count_vol = &s[..of_pos]; // "a cup"
    let ingredient_raw = s[of_pos + 4..].trim(); // "sugar"
    let ingredient_canon = normalise_ingredient(ingredient_raw)?;

    // Split count_vol: first token is count, rest is vol-unit.
    let (count_str, vol_unit_str) = count_vol.split_once(' ')?;
    let count = match count_str {
        "a" | "an" | "one" => 1.0_f64,
        s => s.parse::<f64>().ok()?,
    };
    let vol_unit = normalise_unit(vol_unit_str)?;
    let value = frac_val * count;
    Some(make_convert(
        utterance,
        value,
        vol_unit,
        to_unit,
        Some(ingredient_canon.to_string()),
    ))
}

// ---------------------------------------------------------------------------
// 4.5  Stick matcher
// ---------------------------------------------------------------------------

fn match_stick(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(a|an|one|\d+(?:\.\d+)?)\s+sticks?\s*(?:of\s+butter\s+)?(?:in|to)\s+(.+)$")
            .unwrap()
    });
    let caps = RE.captures(norm)?;
    let count_str = caps.get(1)?.as_str().trim();
    let to_unit_raw = caps.get(2)?.as_str().trim();
    let to_unit = normalise_unit(to_unit_raw)?;
    let value = match count_str {
        "a" | "an" | "one" => 1.0,
        s => s.parse::<f64>().ok()?,
    };
    Some(make_convert(utterance, value, "stick", to_unit, None))
}

// ---------------------------------------------------------------------------
// 4.6  Semantic-oven matcher
// ---------------------------------------------------------------------------

fn match_semantic_oven(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    // Allow optional leading "a " or "an ".
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:a\s+|an\s+)?(slow|moderate|hot|very\s+hot)\s+oven\s+(?:in|to)\s+(celsius|fahrenheit|c|f)$",
        )
        .unwrap()
    });
    let caps = RE.captures(norm)?;
    let oven_word = caps.get(1)?.as_str().trim();
    let to_unit_raw = caps.get(2)?.as_str().trim();
    let to_unit = normalise_unit(to_unit_raw)?;
    let from_unit = match oven_word {
        "slow" => "slow_oven",
        "moderate" => "moderate_oven",
        "hot" => "hot_oven",
        s if s.starts_with("very") => "very_hot_oven",
        _ => return None,
    };
    Some(make_convert(utterance, 1.0, from_unit, to_unit, None))
}

// ---------------------------------------------------------------------------
// 4.7  Gas-mark matchers
// ---------------------------------------------------------------------------

fn match_temp_to_gas_mark(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(.+?)\s+(f|fahrenheit|c|celsius)\s+(?:in|to)\s+gas\s+mark$").unwrap()
    });
    let caps = RE.captures(norm)?;
    let num_str = caps.get(1)?.as_str().trim();
    let temp_unit_raw = caps.get(2)?.as_str().trim();
    let from_unit = normalise_unit(temp_unit_raw)?;
    let (value, _) = parse_number(num_str)?;
    Some(make_convert(utterance, value, from_unit, "gas_mark", None))
}

fn match_gas_mark_to_temp(utterance: &str, norm: &str) -> Option<ParsedCommand> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^gas\s+mark\s+(.+?)\s+(?:in|to)\s+(celsius|fahrenheit|c|f)$").unwrap()
    });
    let caps = RE.captures(norm)?;
    let num_str = caps.get(1)?.as_str().trim();
    let to_unit_raw = caps.get(2)?.as_str().trim();
    let to_unit = normalise_unit(to_unit_raw)?;
    let (value, _) = parse_number(num_str)?;
    Some(make_convert(utterance, value, "gas_mark", to_unit, None))
}

// ---------------------------------------------------------------------------
// 4.9  Top-level parse_maths — priority order
// ---------------------------------------------------------------------------

/// Parse a natural-language maths or conversion utterance into a `ParsedCommand`.
///
/// Priority order (most-specific first):
///   1. ingredient-density (how much does X weigh, how many units in N vol of ing, frac/num of vol of ing in unit)
///   2. stick
///   3. gas-mark (both directions)
///   4. semantic-oven
///   5. recipe-scaling ratio (requires "scale" prefix or servings/portions/people/guests anchor)
///   6. convert with explicit "convert " prefix
///   7. multiplier-verb (triple/double/halve)
///   8. fraction-of
///   9. percent / %
///  10. simple arithmetic <num> <op> <num>
///  11. bare convert shapes (how many X in N Y, X in/to Y) — most permissive, last
pub fn parse_maths(utterance: &str) -> Option<ParsedCommand> {
    let norm = normalise_input(utterance);
    if norm.is_empty() {
        return None;
    }
    let u = utterance;
    let n = norm.as_str();

    // 1. Ingredient-density
    if let Some(cmd) = match_how_much_weigh(u, n) {
        return Some(cmd);
    }
    if let Some(cmd) = match_how_many_ingredient(u, n) {
        return Some(cmd);
    }
    if let Some(cmd) = match_vol_ingredient_in_unit(u, n) {
        return Some(cmd);
    }

    // 2. Stick
    if let Some(cmd) = match_stick(u, n) {
        return Some(cmd);
    }

    // 3. Gas-mark
    if let Some(cmd) = match_gas_mark_to_temp(u, n) {
        return Some(cmd);
    }
    if let Some(cmd) = match_temp_to_gas_mark(u, n) {
        return Some(cmd);
    }

    // 4. Semantic-oven
    if let Some(cmd) = match_semantic_oven(u, n) {
        return Some(cmd);
    }

    // 5. Recipe-scaling
    if let Some(cmd) = match_recipe_scaling(u, n) {
        return Some(cmd);
    }

    // 6. Explicit "convert" prefix
    if let Some(cmd) = match_convert_explicit(u, n) {
        return Some(cmd);
    }

    // 7. Multiplier verb
    if let Some(cmd) = match_multiplier_verb(u, n) {
        return Some(cmd);
    }

    // 8. Fraction-of
    if let Some(cmd) = match_fraction_of(u, n) {
        return Some(cmd);
    }

    // 9. Percent
    if let Some(cmd) = match_percent(u, n) {
        return Some(cmd);
    }

    // 10. Simple arithmetic
    if let Some(cmd) = match_arithmetic(u, n) {
        return Some(cmd);
    }

    // 11. Bare convert (how many X in N Y, X in/to Y)
    if let Some(cmd) = match_how_many(u, n) {
        return Some(cmd);
    }
    if let Some(cmd) = match_bare_convert(u, n) {
        return Some(cmd);
    }

    None
}

// ---------------------------------------------------------------------------
// 4.10  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn calc_expr(cmd: &ParsedCommand) -> &str {
        match &cmd.playable {
            ResolvedPlayable::Calculate { expression, .. } => expression,
            _ => panic!("expected Calculate, got {cmd:?}"),
        }
    }

    fn conv_fields(cmd: &ParsedCommand) -> (f64, &str, &str, Option<&str>) {
        match &cmd.playable {
            ResolvedPlayable::Convert {
                value,
                from_unit,
                to_unit,
                ingredient,
                ..
            } => (
                *value,
                from_unit.as_str(),
                to_unit.as_str(),
                ingredient.as_deref(),
            ),
            _ => panic!("expected Convert, got {cmd:?}"),
        }
    }

    // --- Spec scenarios ---

    #[test]
    fn twenty_percent_of_eighty_word() {
        let cmd = parse_maths("twenty percent of eighty").unwrap();
        assert_eq!(calc_expr(&cmd), "(20/100)*80");
        assert_eq!(cmd.heard_text, "twenty percent of eighty");
    }

    #[test]
    fn twenty_percent_of_eighty_symbol() {
        let cmd = parse_maths("20% of 80").unwrap();
        assert_eq!(calc_expr(&cmd), "(20/100)*80");
    }

    #[test]
    fn three_quarters_of_200() {
        let cmd = parse_maths("three quarters of 200").unwrap();
        assert_eq!(calc_expr(&cmd), "(3/4)*200");
    }

    #[test]
    fn how_many_cups_in_500_ml() {
        let cmd = parse_maths("how many cups in 500 ml").unwrap();
        let (v, from, to, ing) = conv_fields(&cmd);
        assert!((v - 500.0).abs() < 1e-9);
        assert_eq!(from, "ml");
        assert_eq!(to, "cup");
        assert_eq!(ing, None);
    }

    #[test]
    fn fivehundred_ml_in_cups() {
        let cmd = parse_maths("500 ml in cups").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 500.0).abs() < 1e-9);
        assert_eq!(from, "ml");
        assert_eq!(to, "cup");
    }

    #[test]
    fn convert_two_cups_to_millilitres() {
        let cmd = parse_maths("convert two cups to millilitres").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 2.0).abs() < 1e-9);
        assert_eq!(from, "cup");
        assert_eq!(to, "ml");
    }

    #[test]
    fn halve_350_grams() {
        let cmd = parse_maths("halve 350 grams").unwrap();
        assert_eq!(calc_expr(&cmd), "350/2");
    }

    #[test]
    fn triple_one_and_a_half_cups() {
        let cmd = parse_maths("triple 1 and a half cups").unwrap();
        assert_eq!(calc_expr(&cmd), "3*1.5");
    }

    #[test]
    fn scale_recipe_from_4_to_6_servings() {
        let cmd = parse_maths("scale this recipe from 4 to 6 servings").unwrap();
        assert_eq!(calc_expr(&cmd), "6/4");
    }

    #[test]
    fn how_much_does_a_cup_of_flour_weigh() {
        let cmd = parse_maths("how much does a cup of flour weigh").unwrap();
        let (v, from, to, ing) = conv_fields(&cmd);
        assert!((v - 1.0).abs() < 1e-9);
        assert_eq!(from, "cup");
        assert_eq!(to, "g");
        assert_eq!(ing, Some("flour"));
    }

    #[test]
    fn how_many_grams_in_a_cup_of_butter() {
        let cmd = parse_maths("how many grams in a cup of butter").unwrap();
        let (v, from, to, ing) = conv_fields(&cmd);
        assert!((v - 1.0).abs() < 1e-9);
        assert_eq!(from, "cup");
        assert_eq!(to, "g");
        assert_eq!(ing, Some("butter"));
    }

    // spec: maths-and-conversions/three-quarters-of-a-cup-of-sugar-in-grams
    #[test]
    fn three_quarters_of_a_cup_of_sugar_in_grams() {
        let cmd = parse_maths("three quarters of a cup of sugar in grams").unwrap();
        let (v, from, to, ing) = conv_fields(&cmd);
        assert!((v - 0.75).abs() < 1e-9, "value was {v}");
        assert_eq!(from, "cup");
        assert_eq!(to, "g");
        assert_eq!(ing, Some("sugar"));
    }

    #[test]
    fn a_stick_of_butter_in_grams() {
        let cmd = parse_maths("a stick of butter in grams").unwrap();
        let (v, from, to, ing) = conv_fields(&cmd);
        assert!((v - 1.0).abs() < 1e-9);
        assert_eq!(from, "stick");
        assert_eq!(to, "g");
        assert_eq!(ing, None);
    }

    #[test]
    fn whats_a_moderate_oven_in_celsius() {
        let cmd = parse_maths("what's a moderate oven in celsius").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 1.0).abs() < 1e-9);
        assert_eq!(from, "moderate_oven");
        assert_eq!(to, "celsius");
    }

    #[test]
    fn whats_gas_mark_4_in_celsius() {
        let cmd = parse_maths("what's gas mark 4 in celsius").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 4.0).abs() < 1e-9);
        assert_eq!(from, "gas_mark");
        assert_eq!(to, "celsius");
    }

    #[test]
    fn fahrenheit_425_to_gas_mark() {
        let cmd = parse_maths("425 fahrenheit to gas mark").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 425.0).abs() < 1e-9);
        assert_eq!(from, "fahrenheit");
        assert_eq!(to, "gas_mark");
    }

    // --- 15 picker-corpus phrasings (task 6.1) ---

    #[test]
    fn corpus_1_350_fahrenheit_in_celsius() {
        let cmd = parse_maths("what's 350 fahrenheit in celsius").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 350.0).abs() < 1e-9);
        assert_eq!(from, "fahrenheit");
        assert_eq!(to, "celsius");
    }

    #[test]
    fn corpus_2_180c_to_fahrenheit() {
        let cmd = parse_maths("180 c to fahrenheit").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 180.0).abs() < 1e-9);
        assert_eq!(from, "celsius");
        assert_eq!(to, "fahrenheit");
    }

    // corpus_3: what's gas mark 4 in celsius — covered by whats_gas_mark_4_in_celsius
    // corpus_4: what's a moderate oven in celsius — covered by whats_a_moderate_oven_in_celsius

    #[test]
    fn corpus_5_how_many_ml_in_a_cup() {
        let cmd = parse_maths("how many ml in a cup").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 1.0).abs() < 1e-9);
        assert_eq!(from, "cup");
        assert_eq!(to, "ml");
    }

    // corpus_6: convert two cups to millilitres — covered by convert_two_cups_to_millilitres

    #[test]
    fn corpus_7_how_many_ml_in_a_fluid_ounce() {
        let cmd = parse_maths("how many ml in a fluid ounce").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 1.0).abs() < 1e-9);
        assert_eq!(from, "fl_oz");
        assert_eq!(to, "ml");
    }

    #[test]
    fn corpus_8_whats_a_stick_of_butter_in_grams() {
        let cmd = parse_maths("what's a stick of butter in grams").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 1.0).abs() < 1e-9);
        assert_eq!(from, "stick");
        assert_eq!(to, "g");
    }

    #[test]
    fn corpus_9_how_many_grams_in_an_ounce() {
        let cmd = parse_maths("how many grams in an ounce").unwrap();
        let (v, from, to, _) = conv_fields(&cmd);
        assert!((v - 1.0).abs() < 1e-9);
        assert_eq!(from, "oz");
        assert_eq!(to, "g");
    }

    // corpus_10: how much does a cup of flour weigh — covered by how_much_does_a_cup_of_flour_weigh
    // corpus_11: how many grams in a cup of butter — covered by how_many_grams_in_a_cup_of_butter
    // corpus_12: halve 350 grams — covered by halve_350_grams
    // corpus_13: triple 1 and a half cups — covered by triple_one_and_a_half_cups

    #[test]
    fn corpus_14_whats_a_third_of_500() {
        let cmd = parse_maths("what's a third of 500").unwrap();
        assert_eq!(calc_expr(&cmd), "(1/3)*500");
    }

    #[test]
    fn corpus_15_60_percent_of_400_ml() {
        let cmd = parse_maths("what's 60 percent of 400 ml").unwrap();
        assert_eq!(calc_expr(&cmd), "(60/100)*400");
    }

    // --- Negative cases ---

    #[test]
    fn negative_set_a_10_minute_timer() {
        assert!(parse_maths("set a 10 minute timer").is_none());
    }

    #[test]
    fn negative_set_timer_for_an_hour_and_a_half() {
        assert!(parse_maths("set a timer for an hour and a half").is_none());
    }

    #[test]
    fn negative_pause() {
        assert!(parse_maths("pause").is_none());
    }

    #[test]
    fn negative_stop() {
        assert!(parse_maths("stop").is_none());
    }

    #[test]
    fn negative_play_radio_four() {
        assert!(parse_maths("play radio four").is_none());
    }

    #[test]
    fn negative_play_in_our_time() {
        assert!(parse_maths("play in our time").is_none());
    }

    #[test]
    fn negative_whats_the_weather_today() {
        assert!(parse_maths("what's the weather today").is_none());
    }

    #[test]
    fn negative_play_blur_on_spotify() {
        assert!(parse_maths("play blur on spotify").is_none());
    }

    #[test]
    fn negative_hey_jarvis_only() {
        assert!(parse_maths("hey jarvis").is_none());
    }

    #[test]
    fn negative_square_root_of_144() {
        assert!(parse_maths("what's the square root of 144").is_none());
    }

    #[test]
    fn wake_phrase_and_question_prefix_both_stripped() {
        let cmd = parse_maths("hey jarvis what's gas mark 4 in celsius").unwrap();
        match cmd.playable {
            ResolvedPlayable::Convert {
                value,
                from_unit,
                to_unit,
                ingredient,
                ..
            } => {
                assert_eq!(value, 4.0);
                assert_eq!(from_unit, "gas_mark");
                assert_eq!(to_unit, "celsius");
                assert_eq!(ingredient, None);
            }
            other => panic!("expected Convert, got {other:?}"),
        }
    }

    #[test]
    fn real_asr_transcript_with_comma_wake_and_trailing_question_mark() {
        // Real UTM probe transcript 2026-05-21: ASR includes the comma
        // after the wake phrase and a trailing `?`. Both must be stripped
        // before the ingredient-density matcher runs.
        let cmd = parse_maths("jarvis, what's 9 cups of flour in grams?").unwrap();
        match cmd.playable {
            ResolvedPlayable::Convert {
                value,
                from_unit,
                to_unit,
                ingredient,
                ..
            } => {
                assert_eq!(value, 9.0);
                assert_eq!(from_unit, "cup");
                assert_eq!(to_unit, "g");
                assert_eq!(ingredient.as_deref(), Some("flour"));
            }
            other => panic!("expected Convert, got {other:?}"),
        }
    }

    #[test]
    fn hey_jarvis_with_comma_wake_strips() {
        let cmd = parse_maths("hey jarvis, what's twenty percent of eighty").unwrap();
        match cmd.playable {
            ResolvedPlayable::Calculate { expression, .. } => {
                assert_eq!(expression, "(20/100)*80");
            }
            other => panic!("expected Calculate, got {other:?}"),
        }
    }

    #[test]
    fn trailing_question_mark_alone_strips() {
        let cmd = parse_maths("what's 60 percent of 400?").unwrap();
        match cmd.playable {
            ResolvedPlayable::Calculate { expression, .. } => {
                assert_eq!(expression, "(60/100)*400");
            }
            other => panic!("expected Calculate, got {other:?}"),
        }
    }
}
