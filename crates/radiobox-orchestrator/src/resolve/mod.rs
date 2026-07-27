use anyhow::Result;
use radiobox_common::span::current_turn_id;
use radiobox_common::TURN_ID_HEADER;

use crate::config::Config;

mod candidates;
mod catalog_probe;
mod envelopes;
mod errors;
mod host_volume;
mod legacy;
mod playback;
mod schedule;
mod search;
mod state;
mod volume;
mod zone;

pub use candidates::{fetch_candidates, play_chosen, resolve_chosen};
pub use catalog_probe::{catalog_match, CatalogMatch};
pub use envelopes::{PlaybackEnvelope, PlaybackErrorDetails};
pub use errors::ResolverError;
pub use host_volume::{host_volume, host_volume_absolute, HostVolumeResult};
pub use legacy::{play, resolve};
pub use playback::{pause, stop, unpause};
pub use schedule::{
    schedule, seek, seek_relative, Programme, RelativeSeekKind, RelativeSeekOutcome, Schedule,
    SeekMode, SeekOutcome,
};
pub use search::search;
pub use state::playback_state;
pub use volume::{duck, restore};
pub use zone::{get_effective_zone, set_zone, SetZoneOutcome, Zone};

fn vm_client(cfg: &Config) -> Result<reqwest::Client> {
    cfg.vm_client()
}

fn resolver_base(cfg: &Config) -> String {
    cfg.resolver_url.trim_end_matches('/').to_string()
}

fn with_turn_id_header(builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    if let Some(id) = current_turn_id() {
        builder.header(TURN_ID_HEADER, id.to_string())
    } else {
        builder
    }
}
