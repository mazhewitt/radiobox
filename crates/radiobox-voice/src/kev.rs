//! Kev-4B client for candidate ranking (openspec change `kev-ranker`, design D2).
//!
//! One `choice` question per call: the heard query is the `state`, the candidate
//! titles are the options in the order given, and `none` is the last option. Kev
//! answers with a probability per option; the top probability `p` is
//! `probabilities[choice]`. The reply's `confidence` field is a different number,
//! `(p_max − 1/K) / (1 − 1/K)`, which moves with the length of the shortlist; the
//! bands were cut on `p`, so this client never reads `confidence`.
//!
//! Tests: `tests/kev_ranker.rs` (the recorded fixture and an in-process stub).

use crate::ranker::RankResult;
use anyhow::{Context, Result};
use serde_json::Value;
use std::time::Duration;

const MODEL: &str = "kev-latest";
const QUESTION_ID: &str = "r";
const INSTRUCTIONS: &str = "Which BBC programme title genuinely matches what the user asked for? \
                            A wrong programme is worse than none.";
const NONE_KEY: &str = "none";
const NONE_DESC: &str = "None of the listed titles genuinely matches what the user asked for";

/// Attempts per call, and the pause between them (design D2).
pub const KEV_MAX_ATTEMPTS: u32 = 2;
const KEV_RETRY_DELAY_MS: u64 = 250;

/// The default per-attempt timeout (`RADIOBOX_KEV_TIMEOUT_MS`, design D7).
pub const KEV_DEFAULT_TIMEOUT: Duration = Duration::from_millis(1000);

/// Where Kev is and how long one attempt may take.
#[derive(Debug, Clone, PartialEq)]
pub struct KevConfig {
    /// Base URL, e.g. `http://192.168.1.117:8009`; `/v1/systemone` is appended.
    pub base_url: String,
    /// Timeout for one attempt.
    pub timeout: Duration,
}

/// The serialised request for one ranking call, plus the map from the options
/// actually sent back to the caller's candidate list.
#[derive(Debug, Clone, PartialEq)]
pub struct KevRequest {
    /// The exact bytes posted: compact JSON, keys in contract order.
    pub body: String,
    /// The option titles sent, in order (`none` excluded).
    titles: Vec<String>,
    /// For each sent title, its index in the caller's original list.
    original_index: Vec<usize>,
}

/// Build the request for `query` over `candidate_titles` (design D2).
///
/// Titles equal after `trim().to_lowercase()` are option keys that would
/// collide, so only the first (highest-scoring) of them is sent. A title equal
/// to `none` under the same comparison is dropped too: it would collide with the
/// refusal option.
pub fn build_request(query: &str, candidate_titles: &[&str]) -> KevRequest {
    let mut seen = vec![NONE_KEY.to_string()];
    let mut titles = Vec::new();
    let mut original_index = Vec::new();
    for (i, title) in candidate_titles.iter().enumerate() {
        let key = title.trim().to_lowercase();
        if !seen.contains(&key) {
            seen.push(key);
            titles.push((*title).to_string());
            original_index.push(i);
        }
    }

    // Written by hand: `serde_json` here has no `preserve_order`, so a map would
    // sort the keys, and option order is part of Kev's input.
    let s = |v: &str| Value::from(v).to_string();
    let mut criteria: Vec<String> = titles.iter().map(|t| format!("{}:null", s(t))).collect();
    criteria.push(format!("{}:{}", s(NONE_KEY), s(NONE_DESC)));
    let body = format!(
        "{{\"model\":{},\"state\":{},\"questions\":{{{}:{{\"type\":\"choice\",\"instructions\":{},\"criteria\":{{{}}}}}}}}}",
        s(MODEL),
        s(&format!("The user asked to play: \"{query}\"")),
        s(QUESTION_ID),
        s(INSTRUCTIONS),
        criteria.join(","),
    );
    KevRequest {
        body,
        titles,
        original_index,
    }
}

/// Map Kev's reply body onto a [`RankResult`] for the request it answers.
///
/// `Invalid` for a body that does not parse, a choice that was not offered, or a
/// missing (or non-numeric) probability for the choice; [`check_reply`] says
/// which.
pub fn parse_reply(req: &KevRequest, body: &[u8]) -> RankResult {
    check_reply(req, body).unwrap_or(RankResult::Invalid)
}

/// [`parse_reply`], with a malformed reply as `Err(reason)`: what was wrong,
/// for the rank event's failure reason. Never `Ok(Invalid)`.
pub fn check_reply(req: &KevRequest, body: &[u8]) -> std::result::Result<RankResult, String> {
    let invalid = |what: String| format!("Kev reply invalid: {what}");
    let raw = serde_json::from_slice::<Value>(body)
        .map_err(|err| invalid(format!("the body is not JSON ({err})")))?;
    let answer = &raw["answers"][QUESTION_ID];
    let choice = answer["choice"]
        .as_str()
        .ok_or_else(|| invalid(format!("no answers.{QUESTION_ID}.choice")))?;
    let in_options = choice == NONE_KEY || req.titles.iter().any(|t| t == choice);
    if !in_options {
        return Err(invalid(format!(
            "the choice {choice} is not among the options"
        )));
    }
    // p is the chosen option's probability; `answer["confidence"]` is not p.
    let p = answer["probabilities"][choice]
        .as_f64()
        .ok_or_else(|| invalid(format!("no numeric probability for the choice {choice}")))?;
    let confidence = Some(p as f32);
    if choice == NONE_KEY {
        return Ok(RankResult::NoMatch { confidence });
    }
    let sent = req
        .titles
        .iter()
        .position(|t| t == choice)
        .expect("checked above");
    Ok(RankResult::Picked {
        index: req.original_index[sent],
        reason: None,
        confidence,
    })
}

/// A Kev ranking client. Holds one connection pool; cheap to clone.
#[derive(Debug, Clone)]
pub struct KevRanker {
    url: String,
    client: reqwest::Client,
}

impl KevRanker {
    pub fn new(cfg: &KevConfig) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(cfg.timeout)
            .build()
            .context("building the Kev HTTP client")?;
        Ok(Self {
            url: format!("{}/v1/systemone", cfg.base_url.trim_end_matches('/')),
            client,
        })
    }

    /// Ask Kev which candidate title matches `query`.
    ///
    /// `Ok(Picked)` / `Ok(NoMatch)` carry Kev's top probability; `Ok(Invalid)`
    /// for a malformed reply; `Err` only after every attempt failed on transport,
    /// timeout or a non-2xx status. An empty list is `NoMatch` with no request.
    pub async fn rank(&self, query: &str, candidate_titles: &[&str]) -> Result<RankResult> {
        Ok(self.rank_explained(query, candidate_titles).await?.0)
    }

    /// [`Self::rank`], with the reason when the result is `Invalid`
    /// ([`check_reply`]); `None` otherwise.
    pub async fn rank_explained(
        &self,
        query: &str,
        candidate_titles: &[&str],
    ) -> Result<(RankResult, Option<String>)> {
        if candidate_titles.is_empty() {
            return Ok((RankResult::NoMatch { confidence: None }, None));
        }
        let req = build_request(query, candidate_titles);
        let mut last_err = None;
        for attempt in 1..=KEV_MAX_ATTEMPTS {
            match self.post(&req).await {
                Ok(body) => {
                    return Ok(match check_reply(&req, &body) {
                        Ok(ranked) => (ranked, None),
                        Err(reason) => (RankResult::Invalid, Some(reason)),
                    })
                }
                Err(err) => {
                    last_err = Some(err);
                    if attempt < KEV_MAX_ATTEMPTS {
                        tokio::time::sleep(Duration::from_millis(KEV_RETRY_DELAY_MS)).await;
                    }
                }
            }
        }
        Err(last_err.expect("every failing attempt records its error"))
    }

    /// One attempt: transport errors, timeouts and non-2xx statuses are `Err`.
    async fn post(&self, req: &KevRequest) -> Result<Vec<u8>> {
        let resp = self
            .client
            .post(&self.url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(req.body.clone())
            .send()
            .await
            .with_context(|| format!("POST {}", self.url))?;
        let status = resp.status();
        let body = resp
            .bytes()
            .await
            .with_context(|| format!("reading the Kev reply (status {status})"))?;
        if !status.is_success() {
            anyhow::bail!(
                "Kev ranker returned {status}: {}",
                String::from_utf8_lossy(&body)
            );
        }
        Ok(body.to_vec())
    }
}
