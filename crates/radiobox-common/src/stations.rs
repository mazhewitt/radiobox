/// Resolve a human-friendly station name to a BBC station ID.
///
/// Matching is case-insensitive and supports common aliases.
pub fn resolve_station(name: &str) -> Option<&'static str> {
    // Identity pass-through: a canonical BBC ID resolves to itself so the
    // resolver is idempotent (radiobox-voice already emits canonical IDs).
    if let Some(id) = canonical_id(name) {
        return Some(id);
    }
    match name.to_lowercase().replace(' ', "").as_str() {
        "radio1" | "r1" | "bbcradio1" => Some("bbc_radio_one"),
        "radio2" | "r2" | "bbcradio2" => Some("bbc_radio_two"),
        "radio3" | "r3" | "bbcradio3" => Some("bbc_radio_three"),
        "radio4" | "r4" | "bbcradio4" => Some("bbc_radio_fourfm"),
        "radio4extra" | "r4extra" | "r4x" => Some("bbc_radio_four_extra"),
        "radio5" | "r5" | "5live" | "radio5live" => Some("bbc_radio_five_live"),
        "6music" | "6" | "bbcradio6music" => Some("bbc_6music"),
        "asiannetwork" | "asian" => Some("bbc_asian_network"),
        "worldservice" | "ws" | "world" => Some("bbc_world_service"),
        "radio1xtra" | "1xtra" => Some("bbc_1xtra"),
        _ => None,
    }
}

fn canonical_id(name: &str) -> Option<&'static str> {
    match name {
        "bbc_radio_one" => Some("bbc_radio_one"),
        "bbc_radio_two" => Some("bbc_radio_two"),
        "bbc_radio_three" => Some("bbc_radio_three"),
        "bbc_radio_fourfm" => Some("bbc_radio_fourfm"),
        "bbc_radio_four_extra" => Some("bbc_radio_four_extra"),
        "bbc_radio_five_live" => Some("bbc_radio_five_live"),
        "bbc_6music" => Some("bbc_6music"),
        "bbc_asian_network" => Some("bbc_asian_network"),
        "bbc_world_service" => Some("bbc_world_service"),
        "bbc_1xtra" => Some("bbc_1xtra"),
        _ => None,
    }
}

/// Tier 1 fallback stream for live radio when VPN-gated tiers are unavailable.
pub fn fallback_live_stream_url(station_id: &str) -> Option<String> {
    canonical_id(station_id)
        .map(|id| format!("https://stream.live.vc.bbcmedia.co.uk/{id}"))
}

/// Return all known station aliases and their BBC IDs, for help text.
pub fn all_stations() -> Vec<(&'static str, &'static str)> {
    vec![
        ("radio1 / r1", "bbc_radio_one"),
        ("radio2 / r2", "bbc_radio_two"),
        ("radio3 / r3", "bbc_radio_three"),
        ("radio4 / r4", "bbc_radio_fourfm"),
        ("radio4extra / r4x", "bbc_radio_four_extra"),
        ("radio5 / 5live", "bbc_radio_five_live"),
        ("6music / 6", "bbc_6music"),
        ("asiannetwork", "bbc_asian_network"),
        ("worldservice / ws", "bbc_world_service"),
        ("1xtra", "bbc_1xtra"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_match() {
        assert_eq!(resolve_station("radio4"), Some("bbc_radio_fourfm"));
    }

    #[test]
    fn alias_match() {
        assert_eq!(resolve_station("r4"), Some("bbc_radio_fourfm"));
        assert_eq!(resolve_station("5live"), Some("bbc_radio_five_live"));
    }

    #[test]
    fn case_insensitive() {
        assert_eq!(resolve_station("Radio4"), Some("bbc_radio_fourfm"));
        assert_eq!(resolve_station("RADIO4"), Some("bbc_radio_fourfm"));
        assert_eq!(resolve_station("6Music"), Some("bbc_6music"));
    }

    #[test]
    fn with_spaces() {
        assert_eq!(resolve_station("radio 4"), Some("bbc_radio_fourfm"));
        assert_eq!(resolve_station("6 music"), Some("bbc_6music"));
    }

    #[test]
    fn unknown_station() {
        assert_eq!(resolve_station("radio99"), None);
        assert_eq!(resolve_station(""), None);
    }
}
