//! Shared loader-registry fixtures for the waste-collection skill's unit
//! tests. Moved verbatim from the single-file skill's `mod tests` so the
//! reply-template tests and the Mr. Green tests build the same shapes.

use std::sync::Arc;

use crate::skills::mr_green_loader::{MrGreenApiLoader, MrGreenClient};
use crate::waste_schedule::{EmbeddedYamlLoader, StreamLoaderRegistry, WasteSchedule};

pub(super) fn schedule() -> WasteSchedule {
    crate::waste_schedule::load_for_year(2026).expect("2026 schedule embedded")
}

/// YAML-only registry — Mr. Green queries return YamlMissing,
/// which the render layer treats as the network-failure message
/// for Mr. Green-specific intents.
pub(super) fn yaml_only_registry() -> StreamLoaderRegistry {
    StreamLoaderRegistry::new(Box::new(EmbeddedYamlLoader::new(Some(
        Arc::new(schedule()),
    ))))
}

/// Registry with a configurable Mr. Green client attached.
pub(super) fn registry_with_mr_green<C: MrGreenClient + 'static>(
    client: C,
) -> StreamLoaderRegistry {
    StreamLoaderRegistry::new(Box::new(EmbeddedYamlLoader::new(Some(
        Arc::new(schedule()),
    ))))
    .with_mr_green(Box::new(MrGreenApiLoader::new(client)))
}
