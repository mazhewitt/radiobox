use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContentType {
    LiveRadio,
    Podcast,
    OnDemand,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedContent {
    pub content_type: ContentType,
    pub title: String,
    pub stream_url: String,
    pub tier: Tier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tier {
    Rss,
    BbcApi,
    Browser,
}

impl std::fmt::Display for Tier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Tier::Rss => write!(f, "Tier 1 (RSS)"),
            Tier::BbcApi => write!(f, "Tier 2 (BBC API)"),
            Tier::Browser => write!(f, "Tier 3 (Browser)"),
        }
    }
}
