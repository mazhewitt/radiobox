/// Resolve a podcast name or alias to a BBC programme ID.
///
/// Matching is case-insensitive with hyphens and spaces normalised.
pub fn resolve_podcast(name: &str) -> Option<&'static str> {
    // Identity pass-through for canonical programme IDs.
    if is_canonical_id(name) {
        return canonical_static_id(name);
    }
    match normalise(name).as_str() {
        "inourtime" | "iot" => Some("b006qykl"),
        "desertislanddiscs" | "did" | "desertisland" => Some("b006qnmr"),
        "womanshour" | "womenshour" => Some("b006qpgr"),
        "todayprogramme" | "today" => Some("b006qj9z"),
        "theresthour" | "resthour" => Some("b006r4wl"),
        "moreorless" => Some("b006qshd"),
        "fromourowncorrespondent" | "fooc" => Some("b006qjlq"),
        _ => None,
    }
}

fn is_canonical_id(name: &str) -> bool {
    canonical_static_id(name).is_some()
}

fn canonical_static_id(name: &str) -> Option<&'static str> {
    match name {
        "b006qykl" => Some("b006qykl"),
        "b006qnmr" => Some("b006qnmr"),
        "b006qpgr" => Some("b006qpgr"),
        "b006qj9z" => Some("b006qj9z"),
        "b006r4wl" => Some("b006r4wl"),
        "b006qshd" => Some("b006qshd"),
        "b006qjlq" => Some("b006qjlq"),
        _ => None,
    }
}

/// Return all known podcast names and their programme IDs, for help text.
pub fn all_podcasts() -> Vec<(&'static str, &'static str)> {
    vec![
        ("in-our-time / iot", "b006qykl"),
        ("desert-island-discs / did", "b006qnmr"),
        ("womens-hour", "b006qpgr"),
        ("today", "b006qj9z"),
        ("the-rest-hour", "b006r4wl"),
        ("more-or-less", "b006qshd"),
        ("from-our-own-correspondent / fooc", "b006qjlq"),
    ]
}

/// RSS feed URL for a given programme ID.
pub fn rss_url(programme_id: &str) -> String {
    format!("https://podcasts.files.bbci.co.uk/{programme_id}.rss")
}

fn normalise(name: &str) -> String {
    let lower = name.to_lowercase();
    // Strip leading article and trailing " programme" / " show" so callers
    // can say "The Today programme" or "the today show" and still match.
    let trimmed = lower
        .trim()
        .trim_start_matches("the ")
        .trim_end_matches(" programme")
        .trim_end_matches(" show");
    trimmed.replace(['-', ' ', '_', '\'', '’', '.', ','], "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_match() {
        assert_eq!(resolve_podcast("in-our-time"), Some("b006qykl"));
    }

    #[test]
    fn alias_match() {
        assert_eq!(resolve_podcast("iot"), Some("b006qykl"));
        assert_eq!(resolve_podcast("did"), Some("b006qnmr"));
        assert_eq!(resolve_podcast("fooc"), Some("b006qjlq"));
    }

    #[test]
    fn case_insensitive() {
        assert_eq!(resolve_podcast("In-Our-Time"), Some("b006qykl"));
        assert_eq!(resolve_podcast("IOT"), Some("b006qykl"));
    }

    #[test]
    fn with_spaces_or_underscores() {
        assert_eq!(resolve_podcast("in our time"), Some("b006qykl"));
        assert_eq!(resolve_podcast("in_our_time"), Some("b006qykl"));
        assert_eq!(resolve_podcast("desert island discs"), Some("b006qnmr"));
    }

    #[test]
    fn unknown_podcast() {
        assert_eq!(resolve_podcast("unknown-show"), None);
        assert_eq!(resolve_podcast(""), None);
    }

    #[test]
    fn rss_url_format() {
        assert_eq!(
            rss_url("b006qykl"),
            "https://podcasts.files.bbci.co.uk/b006qykl.rss"
        );
    }
}
