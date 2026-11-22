use thiserror::Error;

#[derive(Debug, Error, PartialEq)]
pub enum ConvertError {
    #[error("unsupported unit '{0}'")]
    UnknownUnit(String),
    #[error("unsupported conversion from '{from}' to '{to}'{}", .reason.as_ref().map(|r| format!(" ({r})")).unwrap_or_default())]
    UnsupportedUnit {
        from: String,
        to: String,
        reason: Option<String>,
    },
    #[error("unsupported ingredient '{0}'")]
    UnsupportedIngredient(String),
}

// ---------------------------------------------------------------------------
// 3.1  Canonical unit ids and alias normalisation
// ---------------------------------------------------------------------------

/// Lower-case + trim a raw unit string, then map it to a canonical id.
/// Returns `None` if the alias is unrecognised.
pub fn normalise_unit(raw: &str) -> Option<&'static str> {
    let s = raw.trim().to_ascii_lowercase();
    match s.as_str() {
        // Mass
        "gram" | "grams" | "grammes" | "g" => Some("g"),
        "kilogram" | "kilograms" | "kg" => Some("kg"),
        "milligram" | "milligrams" | "mg" => Some("mg"),
        "ounce" | "ounces" | "oz" => Some("oz"),
        "pound" | "pounds" | "lb" | "lbs" => Some("lb"),
        // Volume
        "millilitre" | "millilitres" | "milliliter" | "milliliters" | "ml" => Some("ml"),
        "litre" | "litres" | "liter" | "liters" | "l" => Some("l"),
        "cup" | "cups" => Some("cup"),
        "tablespoon" | "tablespoons" | "tbsp" => Some("tbsp"),
        "teaspoon" | "teaspoons" | "tsp" => Some("tsp"),
        "fluid ounce" | "fluid ounces" | "fl oz" | "fl_oz" => Some("fl_oz"),
        // Distance
        "centimetre" | "centimetres" | "centimeter" | "centimeters" | "cm" => Some("cm"),
        "metre" | "metres" | "meter" | "meters" | "m" => Some("m"),
        "millimetre" | "millimetres" | "millimeter" | "millimeters" | "mm" => Some("mm"),
        "kilometre" | "kilometres" | "kilometer" | "kilometers" | "km" => Some("km"),
        "inch" | "inches" | "in" => Some("in"),
        "foot" | "feet" | "ft" => Some("ft"),
        // Temperature
        "celsius" | "centigrade" | "c" => Some("celsius"),
        "fahrenheit" | "f" => Some("fahrenheit"),
        // Stick (mass alias: 1 stick = 113 g butter)
        "stick" | "sticks" => Some("stick"),
        // Gas mark
        "gas_mark" | "gas mark" => Some("gas_mark"),
        // Semantic ovens
        "slow oven" | "slow_oven" => Some("slow_oven"),
        "moderate oven" | "moderate_oven" => Some("moderate_oven"),
        "hot oven" | "hot_oven" => Some("hot_oven"),
        "very hot oven" | "very_hot_oven" => Some("very_hot_oven"),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Unit family classifier
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Clone, Copy)]
enum Family {
    Mass,
    Volume,
    Distance,
    Temperature,
    GasMark,
    SemanticOven,
    Stick,
}

fn unit_family(canonical: &str) -> Family {
    match canonical {
        "g" | "kg" | "mg" | "oz" | "lb" => Family::Mass,
        "ml" | "l" | "cup" | "tbsp" | "tsp" | "fl_oz" => Family::Volume,
        "cm" | "m" | "mm" | "km" | "in" | "ft" => Family::Distance,
        "celsius" | "fahrenheit" => Family::Temperature,
        "gas_mark" => Family::GasMark,
        "slow_oven" | "moderate_oven" | "hot_oven" | "very_hot_oven" => Family::SemanticOven,
        "stick" => Family::Stick,
        _ => unreachable!("unit_family called with unknown canonical '{canonical}'"),
    }
}

// ---------------------------------------------------------------------------
// 3.3  Multiplicative factor tables (canonical unit = factor 1.0)
// ---------------------------------------------------------------------------

/// Returns `(canonical_unit, factor)` where `value_in_canonical = value * factor`.
fn factor_to_canonical(unit: &str) -> (f64,) {
    let f = match unit {
        // Mass — canonical: g
        "g" => 1.0,
        "kg" => 1000.0,
        "mg" => 0.001,
        "oz" => 28.3495,
        "lb" => 453.592,
        // Volume — canonical: ml  (cup = 250 ml, metric cup; family is in Küsnacht — see project memory)
        "ml" => 1.0,
        "l" => 1000.0,
        "cup" => 250.0, // metric cup; family is in Küsnacht (see project memory)
        "tbsp" => 15.0,
        "tsp" => 5.0,
        "fl_oz" => 29.5735,
        // Distance — canonical: cm
        "cm" => 1.0,
        "m" => 100.0,
        "mm" => 0.1,
        "km" => 100_000.0,
        "in" => 2.54,
        "ft" => 30.48,
        _ => unreachable!("factor_to_canonical called with '{unit}'"),
    };
    (f,)
}

// ---------------------------------------------------------------------------
// 3.4  Gas-mark table
// ---------------------------------------------------------------------------

const GAS_MARK_TABLE: [(u8, f64); 9] = [
    (1, 140.0),
    (2, 150.0),
    (3, 165.0),
    (4, 180.0),
    (5, 190.0),
    (6, 200.0),
    (7, 220.0),
    (8, 230.0),
    (9, 240.0),
];

fn gas_mark_to_celsius(mark: u8) -> Option<f64> {
    GAS_MARK_TABLE
        .iter()
        .find(|(m, _)| *m == mark)
        .map(|(_, c)| *c)
}

/// Nearest-mark policy. Ties: lower mark wins (iterate ascending, replace with `<`).
fn celsius_to_gas_mark(celsius: f64) -> u8 {
    let mut best_mark = GAS_MARK_TABLE[0].0;
    let mut best_dist = (celsius - GAS_MARK_TABLE[0].1).abs();
    for &(mark, table_c) in &GAS_MARK_TABLE[1..] {
        let dist = (celsius - table_c).abs();
        if dist < best_dist {
            best_dist = dist;
            best_mark = mark;
        }
    }
    best_mark
}

// ---------------------------------------------------------------------------
// 3.5  Semantic-oven map
// ---------------------------------------------------------------------------

fn semantic_oven_to_celsius(name: &str) -> Option<f64> {
    match name {
        "slow_oven" => Some(140.0),
        "moderate_oven" => Some(180.0),
        "hot_oven" => Some(220.0),
        "very_hot_oven" => Some(240.0),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 3.6  Ingredient density map (g/cup)
// ---------------------------------------------------------------------------

fn ingredient_density_g_per_cup(canonical: &str) -> Option<f64> {
    match canonical {
        "flour" => Some(125.0),
        "sugar" => Some(200.0),
        "brown_sugar" => Some(220.0),
        "butter" => Some(227.0),
        "oats" => Some(90.0),
        "rice" => Some(185.0),
        "honey" => Some(340.0),
        "milk" => Some(240.0),
        "water" => Some(240.0),
        "cocoa" => Some(100.0),
        "almonds" => Some(145.0),
        "salt" => Some(290.0),
        _ => None,
    }
}

/// Normalise a raw ingredient string to a canonical key.
pub fn normalise_ingredient(raw: &str) -> Option<&'static str> {
    let s = raw.trim().to_ascii_lowercase();
    match s.as_str() {
        "flour" | "plain flour" | "all purpose flour" | "all-purpose flour" => Some("flour"),
        "sugar" | "caster sugar" | "icing sugar" | "granulated sugar" => Some("sugar"),
        "brown sugar" | "brown_sugar" => Some("brown_sugar"),
        "butter" => Some("butter"),
        "oats" | "rolled oats" | "porridge oats" => Some("oats"),
        "rice" => Some("rice"),
        "honey" => Some("honey"),
        "milk" => Some("milk"),
        "water" => Some("water"),
        "cocoa" | "cocoa powder" => Some("cocoa"),
        "almonds" | "ground almonds" => Some("almonds"),
        "salt" | "table salt" => Some("salt"),
        _ => None,
    }
}

/// Density in g/cup for the given ingredient string (after alias normalisation).
pub fn density_g_per_cup(ingredient: &str) -> Option<f64> {
    normalise_ingredient(ingredient).and_then(ingredient_density_g_per_cup)
}

// ---------------------------------------------------------------------------
// 3.7  Volume↔mass crossing with ingredient
// ---------------------------------------------------------------------------

/// Convert `value` in `from_vol` (a volume unit) to `to_mass` (a mass unit)
/// using the ingredient's g/cup density.
fn vol_to_mass(value: f64, from_vol: &str, to_mass: &str, g_per_cup: f64) -> f64 {
    let (vol_factor,) = factor_to_canonical(from_vol); // ml per unit
    let value_ml = value * vol_factor;
    let value_cups = value_ml / 250.0; // cup = 250 ml
    let value_g = value_cups * g_per_cup;
    let (mass_factor,) = factor_to_canonical(to_mass); // g per unit
    value_g / mass_factor
}

/// Convert `value` in `from_mass` (a mass unit) to `to_vol` (a volume unit)
/// using the ingredient's g/cup density.
fn mass_to_vol(value: f64, from_mass: &str, to_vol: &str, g_per_cup: f64) -> f64 {
    let (mass_factor,) = factor_to_canonical(from_mass); // g per unit
    let value_g = value * mass_factor;
    let value_cups = value_g / g_per_cup;
    let value_ml = value_cups * 250.0; // cup = 250 ml
    let (vol_factor,) = factor_to_canonical(to_vol); // ml per unit
    value_ml / vol_factor
}

// ---------------------------------------------------------------------------
// 3.2  Main convert entry point
// ---------------------------------------------------------------------------

pub fn convert(
    value: f64,
    from: &str,
    to: &str,
    ingredient: Option<&str>,
) -> Result<f64, ConvertError> {
    // Step 1: normalise both sides.
    let from_canon = normalise_unit(from).ok_or_else(|| ConvertError::UnknownUnit(from.into()))?;
    let to_canon = normalise_unit(to).ok_or_else(|| ConvertError::UnknownUnit(to.into()))?;

    let from_family = unit_family(from_canon);
    let to_family = unit_family(to_canon);

    // Step 2: semantic ovens — only valid as from_unit.
    // If to_unit is semantic-oven, always reject.
    if to_family == Family::SemanticOven {
        return Err(ConvertError::UnsupportedUnit {
            from: from.into(),
            to: to.into(),
            reason: Some("semantic oven aliases are only valid as from_unit".into()),
        });
    }
    if from_family == Family::SemanticOven {
        let base_c =
            semantic_oven_to_celsius(from_canon).expect("SemanticOven canonical always resolves");
        let result_c = base_c * value; // value is conventionally 1.0; multiply through for completeness
        return match to_canon {
            "celsius" => Ok(result_c),
            "fahrenheit" => Ok(result_c * 9.0 / 5.0 + 32.0),
            "gas_mark" => Ok(celsius_to_gas_mark(result_c) as f64),
            _ => Err(ConvertError::UnsupportedUnit {
                from: from.into(),
                to: to.into(),
                reason: None,
            }),
        };
    }

    // Step 3: gas_mark branch.
    if from_family == Family::GasMark || to_family == Family::GasMark {
        return convert_gas_mark(value, from_canon, to_canon, from, to);
    }

    // Step 4: stick branch (only as from_unit; stick→mass supported).
    if from_family == Family::Stick {
        if to_family != Family::Mass {
            return Err(ConvertError::UnsupportedUnit {
                from: from.into(),
                to: to.into(),
                reason: None,
            });
        }
        // 1 stick = 113 g
        let value_g = value * 113.0;
        let (to_factor,) = factor_to_canonical(to_canon);
        return Ok(value_g / to_factor);
    }
    // stick as to_unit is not supported
    if to_family == Family::Stick {
        return Err(ConvertError::UnsupportedUnit {
            from: from.into(),
            to: to.into(),
            reason: None,
        });
    }

    // Step 5: temperature↔temperature (affine), or cross-temperature error.
    if from_family == Family::Temperature || to_family == Family::Temperature {
        if from_family != Family::Temperature || to_family != Family::Temperature {
            return Err(ConvertError::UnsupportedUnit {
                from: from.into(),
                to: to.into(),
                reason: None,
            });
        }
        return Ok(match (from_canon, to_canon) {
            ("celsius", "fahrenheit") => value * 9.0 / 5.0 + 32.0,
            ("fahrenheit", "celsius") => (value - 32.0) * 5.0 / 9.0,
            _ => value, // same unit, identity
        });
    }

    // Step 6: same multiplicative family.
    if from_family == to_family {
        let (from_factor,) = factor_to_canonical(from_canon);
        let (to_factor,) = factor_to_canonical(to_canon);
        let canonical_value = value * from_factor;
        return Ok(canonical_value / to_factor);
    }

    // Step 7: volume↔mass crossing with ingredient.
    let cross = matches!(
        (from_family, to_family),
        (Family::Volume, Family::Mass) | (Family::Mass, Family::Volume)
    );
    if cross {
        match ingredient {
            None => {
                return Err(ConvertError::UnsupportedUnit {
                    from: from.into(),
                    to: to.into(),
                    reason: Some("ingredient required for volume↔mass conversion".into()),
                });
            }
            Some(ing) => {
                let g_per_cup = density_g_per_cup(ing)
                    .ok_or_else(|| ConvertError::UnsupportedIngredient(ing.into()))?;
                return match (from_family, to_family) {
                    (Family::Volume, Family::Mass) => {
                        Ok(vol_to_mass(value, from_canon, to_canon, g_per_cup))
                    }
                    (Family::Mass, Family::Volume) => {
                        Ok(mass_to_vol(value, from_canon, to_canon, g_per_cup))
                    }
                    _ => unreachable!(),
                };
            }
        }
    }

    // Step 8: everything else unsupported.
    Err(ConvertError::UnsupportedUnit {
        from: from.into(),
        to: to.into(),
        reason: None,
    })
}

fn convert_gas_mark(
    value: f64,
    from_canon: &str,
    to_canon: &str,
    from_raw: &str,
    to_raw: &str,
) -> Result<f64, ConvertError> {
    // gas_mark integer-only rule: mark must be 1–9 with no fractional part.
    let validate_mark = |v: f64| -> Result<u8, ConvertError> {
        if !(1.0..=9.0).contains(&v) || v.fract() != 0.0 {
            Err(ConvertError::UnsupportedUnit {
                from: from_raw.into(),
                to: to_raw.into(),
                reason: Some("gas mark must be an integer 1–9".into()),
            })
        } else {
            Ok(v as u8)
        }
    };

    match (from_canon, to_canon) {
        ("gas_mark", "celsius") => {
            let mark = validate_mark(value)?;
            gas_mark_to_celsius(mark).ok_or_else(|| ConvertError::UnsupportedUnit {
                from: from_raw.into(),
                to: to_raw.into(),
                reason: Some("gas mark must be an integer 1–9".into()),
            })
        }
        ("gas_mark", "fahrenheit") => {
            let mark = validate_mark(value)?;
            let c = gas_mark_to_celsius(mark).ok_or_else(|| ConvertError::UnsupportedUnit {
                from: from_raw.into(),
                to: to_raw.into(),
                reason: Some("gas mark must be an integer 1–9".into()),
            })?;
            Ok(c * 9.0 / 5.0 + 32.0)
        }
        ("celsius", "gas_mark") => {
            let mark = celsius_to_gas_mark(value);
            Ok(mark as f64)
        }
        ("fahrenheit", "gas_mark") => {
            let c = (value - 32.0) * 5.0 / 9.0;
            let mark = celsius_to_gas_mark(c);
            Ok(mark as f64)
        }
        _ => Err(ConvertError::UnsupportedUnit {
            from: from_raw.into(),
            to: to_raw.into(),
            reason: None,
        }),
    }
}

// ---------------------------------------------------------------------------
// 3.8  Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- Mass --
    #[test]
    fn mass_g_to_oz() {
        let result = convert(200.0, "g", "oz", None).unwrap();
        assert!((result - 7.0548).abs() < 1e-3, "got {result}");
    }

    // -- Volume --
    #[test]
    fn volume_ml_to_cup() {
        let result = convert(500.0, "ml", "cup", None).unwrap();
        assert!((result - 2.0).abs() < 1e-9, "got {result}");
    }

    // -- Temperature --
    // spec: maths-and-conversions/convert-350-fahrenheit-to-celsius-affine
    #[test]
    fn temp_f_to_c_affine() {
        let result = convert(350.0, "fahrenheit", "celsius", None).unwrap();
        assert!((result - 176.667).abs() < 1e-2, "got {result}");
    }

    #[test]
    fn temp_c_to_f_affine() {
        let result = convert(100.0, "celsius", "fahrenheit", None).unwrap();
        assert!((result - 212.0).abs() < 1e-9, "got {result}");
    }

    // -- Distance --
    #[test]
    fn distance_m_to_ft() {
        let result = convert(1.0, "m", "ft", None).unwrap();
        assert!((result - 3.281).abs() < 1e-2, "got {result}");
    }

    // -- Cup = metric 250 ml --
    // spec: maths-and-conversions/cup-defaults-to-metric-250-ml
    #[test]
    fn cup_default_is_metric_250ml() {
        let result = convert(1.0, "cup", "ml", None).unwrap();
        assert!((result - 250.0).abs() < 1e-9, "got {result}");
    }

    // -- Stick --
    #[test]
    fn stick_to_grams() {
        let result = convert(1.0, "stick", "g", None).unwrap();
        assert!((result - 113.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn stick_to_ounces() {
        let result = convert(1.0, "stick", "oz", None).unwrap();
        assert!((result - 3.986).abs() < 1e-2, "got {result}");
    }

    #[test]
    fn stick_as_to_unit_unsupported() {
        let err = convert(113.0, "g", "stick", None).unwrap_err();
        assert!(matches!(err, ConvertError::UnsupportedUnit { .. }));
    }

    // -- Gas mark --
    // spec: maths-and-conversions/gas-mark-4-converts-to-celsius
    #[test]
    fn gas_mark_4_to_celsius() {
        let result = convert(4.0, "gas_mark", "celsius", None).unwrap();
        assert!((result - 180.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn gas_mark_4_to_fahrenheit() {
        let result = convert(4.0, "gas_mark", "fahrenheit", None).unwrap();
        // 180C → 356F
        assert!((result - 356.0).abs() < 1e-3, "got {result}");
    }

    // spec: maths-and-conversions/425-f-converts-to-gas-mark
    #[test]
    fn fahrenheit_425_to_gas_mark_7() {
        // 425F ≈ 218.3C; nearest gas mark is gm7 (220C)
        let result = convert(425.0, "fahrenheit", "gas_mark", None).unwrap();
        assert!((result - 7.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn celsius_180_to_gas_mark_4() {
        let result = convert(180.0, "celsius", "gas_mark", None).unwrap();
        assert!((result - 4.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn gas_mark_out_of_range_rejected() {
        let err = convert(10.0, "gas_mark", "celsius", None).unwrap_err();
        assert!(matches!(err, ConvertError::UnsupportedUnit { .. }));
    }

    #[test]
    fn gas_mark_fractional_rejected() {
        let err = convert(2.5, "gas_mark", "celsius", None).unwrap_err();
        assert!(matches!(err, ConvertError::UnsupportedUnit { .. }));
    }

    // -- Semantic ovens --
    // spec: maths-and-conversions/moderate-oven-converts-to-celsius
    #[test]
    fn moderate_oven_to_celsius() {
        let result = convert(1.0, "moderate_oven", "celsius", None).unwrap();
        assert!((result - 180.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn slow_oven_to_celsius() {
        let result = convert(1.0, "slow_oven", "celsius", None).unwrap();
        assert!((result - 140.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn hot_oven_to_fahrenheit() {
        // hot_oven = 220C → 428F
        let result = convert(1.0, "hot_oven", "fahrenheit", None).unwrap();
        assert!((result - 428.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn semantic_oven_as_to_unit_rejected() {
        let err = convert(180.0, "celsius", "moderate_oven", None).unwrap_err();
        assert!(matches!(err, ConvertError::UnsupportedUnit { .. }));
    }

    // -- Ingredient density --
    #[test]
    fn cup_flour_to_grams() {
        let result = convert(1.0, "cup", "g", Some("flour")).unwrap();
        assert!((result - 125.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn cup_butter_to_grams() {
        let result = convert(1.0, "cup", "g", Some("butter")).unwrap();
        assert!((result - 227.0).abs() < 1e-9, "got {result}");
    }

    // spec: maths-and-conversions/three-quarters-of-a-cup-of-sugar-in-grams
    #[test]
    fn three_quarter_cup_sugar_to_grams() {
        let result = convert(0.75, "cup", "g", Some("sugar")).unwrap();
        assert!((result - 150.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn grams_to_cup_with_ingredient() {
        let result = convert(125.0, "g", "cup", Some("flour")).unwrap();
        assert!((result - 1.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn volume_to_mass_without_ingredient_unsupported() {
        let err = convert(1.0, "cup", "g", None).unwrap_err();
        assert!(matches!(err, ConvertError::UnsupportedUnit { .. }));
    }

    #[test]
    fn mass_to_volume_without_ingredient_unsupported() {
        let err = convert(125.0, "g", "cup", None).unwrap_err();
        assert!(matches!(err, ConvertError::UnsupportedUnit { .. }));
    }

    #[test]
    fn unknown_ingredient_returns_typed_error() {
        let err = convert(1.0, "cup", "g", Some("polenta")).unwrap_err();
        assert!(matches!(err, ConvertError::UnsupportedIngredient(_)));
    }

    #[test]
    fn ingredient_alias_plain_flour() {
        let result = convert(1.0, "cup", "g", Some("plain flour")).unwrap();
        assert!((result - 125.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn ingredient_alias_icing_sugar() {
        let result = convert(1.0, "cup", "g", Some("icing sugar")).unwrap();
        assert!((result - 200.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn ingredient_alias_caster_sugar() {
        let result = convert(1.0, "cup", "g", Some("caster sugar")).unwrap();
        assert!((result - 200.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn ingredient_alias_ground_almonds() {
        let result = convert(1.0, "cup", "g", Some("ground almonds")).unwrap();
        assert!((result - 145.0).abs() < 1e-9, "got {result}");
    }

    // -- Error types --
    #[test]
    fn unknown_unit_returns_typed_error() {
        let err = convert(1.0, "smoots", "ml", None).unwrap_err();
        assert!(matches!(err, ConvertError::UnknownUnit(_)));
    }

    #[test]
    fn celsius_to_grams_is_cross_family_unsupported() {
        let err = convert(100.0, "celsius", "g", None).unwrap_err();
        assert!(matches!(err, ConvertError::UnsupportedUnit { .. }));
    }

    // -- Identity --
    #[test]
    fn same_unit_identity_mass() {
        let result = convert(42.0, "g", "g", None).unwrap();
        assert!((result - 42.0).abs() < 1e-9, "got {result}");
    }

    #[test]
    fn same_unit_identity_temperature() {
        let result = convert(20.0, "celsius", "celsius", None).unwrap();
        assert!((result - 20.0).abs() < 1e-9, "got {result}");
    }
}
