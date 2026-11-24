//! The This-week template renders the uniform sentence shape, with the
//! rain clause, when at least one of five days reaches 1.0 mm.

use super::format::template_summary;
use super::tests_common::day;
use crate::weather_client::Forecast;

// spec: weather-forecast/this-week-template-uses-the-uniform-shape
#[test]
fn this_week_template_with_one_rainy_day_uses_uniform_rain_shape() {
    let f = Forecast {
        horizon: "this_week",
        location_name: "Zürich".to_string(),
        days: vec![
            day("2026-05-12", 18.4, 9.1, 0.0, 1),
            day("2026-05-13", 19.2, 10.3, 1.0, 61),
            day("2026-05-14", 16.0, 8.7, 0.2, 3),
            day("2026-05-15", 14.4, 7.2, 0.9, 2),
            day("2026-05-16", 17.1, 9.8, 0.0, 0),
        ],
        current: None,
        hourly: None,
    };

    let prose = template_summary(&f);

    assert_eq!(
        prose,
        "In Zürich this week, highs around 19 degrees, lows around 7, with rain on some days."
    );
    assert!(!prose.contains("mostly dry"), "got: {prose}");
}
