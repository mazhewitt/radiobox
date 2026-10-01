//! In-process picker classifier.
//!
//! Reads a small JSON weights file (~50 KB) and runs inference on an
//! utterance text to produce `(skill_id, confidence)`. The classifier is
//! a TF-IDF feature extractor + multinomial logistic regression — small
//! enough to load at boot, fast enough (<1 ms) that the picker tax goes
//! from ~600 ms (LLM call) to ~50 µs (inference) on the warm path.
//!
//! Two model shapes are supported, selected by the `model_kind` field in
//! the JSON:
//! - `tfidf_lr`: TF-IDF features + multinomial LR. Default.
//! - `embed_knn`: embedded utterances + K-nearest-neighbour against the
//!   labelled corpus. Used only if TF-IDF underfits (see §3.11 of the
//!   `router-cleanup-and-classifier-picker` change).
//!
//! Both shapes implement the same `predict(text) -> (id, confidence)`
//! contract so the picker code path is the same regardless.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

/// On-disk classifier shape. Only the variants relevant to the loaded
/// `model_kind` need to be populated; the rest are `default`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "model_kind", rename_all = "snake_case")]
pub enum ClassifierWeights {
    /// TF-IDF features + multinomial logistic regression.
    TfidfLr(TfidfLrWeights),
    /// Embedded utterances + KNN against a labelled corpus.
    EmbedKnn(EmbedKnnWeights),
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TfidfLrWeights {
    /// Vocabulary tokens. Index into this list maps to feature dimension.
    pub vocab: Vec<String>,
    /// Class labels (skill ids). Index into this list is the LR class.
    pub classes: Vec<String>,
    /// IDF weights, parallel to `vocab`. `len() == vocab.len()`.
    pub idf: Vec<f32>,
    /// LR weights, shape `[n_classes][n_vocab]`.
    pub weights: Vec<Vec<f32>>,
    /// LR intercepts, one per class.
    pub intercepts: Vec<f32>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct EmbedKnnWeights {
    /// Class labels (skill ids), parallel to `embeddings`.
    pub labels: Vec<String>,
    /// Embedded corpus utterances, shape `[n_examples][embedding_dim]`.
    /// Inference embeds the query and computes cosine similarity against
    /// each row.
    pub embeddings: Vec<Vec<f32>>,
    /// The ONNX/binary embedding model bytes. Loaded once at boot.
    /// For now we store the embeddings only; the embedding model loading
    /// is deferred to §3.11 when the matrix proves TF-IDF doesn't beat
    /// the bar.
    #[serde(default)]
    pub embedding_model_path: Option<String>,
}

/// Inference handle. Constructed by `load_from_path`; the picker calls
/// `predict` per turn.
pub(super) struct Classifier {
    inner: ClassifierInner,
}

enum ClassifierInner {
    TfidfLr {
        vocab_idx: HashMap<String, usize>,
        classes: Vec<String>,
        idf: Vec<f32>,
        weights: Vec<Vec<f32>>,
        intercepts: Vec<f32>,
    },
    EmbedKnn(EmbedKnnWeights),
}

impl Classifier {
    pub(super) fn load_from_path(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("read classifier weights at {}", path.display()))?;
        let weights: ClassifierWeights = serde_json::from_str(&raw)
            .with_context(|| format!("parse classifier weights at {}", path.display()))?;
        Self::from_weights(weights)
    }

    pub(super) fn from_weights(weights: ClassifierWeights) -> Result<Self> {
        match weights {
            ClassifierWeights::TfidfLr(w) => Self::from_tfidf_lr(w),
            ClassifierWeights::EmbedKnn(w) => Ok(Self {
                inner: ClassifierInner::EmbedKnn(w),
            }),
        }
    }

    fn from_tfidf_lr(w: TfidfLrWeights) -> Result<Self> {
        if w.vocab.len() != w.idf.len() {
            return Err(anyhow!(
                "tfidf_lr: vocab.len() ({}) != idf.len() ({})",
                w.vocab.len(),
                w.idf.len()
            ));
        }
        if w.weights.len() != w.classes.len() {
            return Err(anyhow!(
                "tfidf_lr: weights rows ({}) != classes ({})",
                w.weights.len(),
                w.classes.len()
            ));
        }
        if w.intercepts.len() != w.classes.len() {
            return Err(anyhow!(
                "tfidf_lr: intercepts ({}) != classes ({})",
                w.intercepts.len(),
                w.classes.len()
            ));
        }
        for (i, row) in w.weights.iter().enumerate() {
            if row.len() != w.vocab.len() {
                return Err(anyhow!(
                    "tfidf_lr: weights row {} has len {}, expected {}",
                    i,
                    row.len(),
                    w.vocab.len()
                ));
            }
        }
        let vocab_idx = w
            .vocab
            .iter()
            .enumerate()
            .map(|(i, t)| (t.clone(), i))
            .collect();
        Ok(Self {
            inner: ClassifierInner::TfidfLr {
                vocab_idx,
                classes: w.classes,
                idf: w.idf,
                weights: w.weights,
                intercepts: w.intercepts,
            },
        })
    }

    /// Predict the most likely class for an utterance text. Returns the
    /// class id and the softmax confidence for it.
    pub(super) fn predict(&self, text: &str) -> (String, f32) {
        match &self.inner {
            ClassifierInner::TfidfLr {
                vocab_idx,
                classes,
                idf,
                weights,
                intercepts,
            } => predict_tfidf_lr(text, vocab_idx, classes, idf, weights, intercepts),
            ClassifierInner::EmbedKnn(_w) => {
                // Embedded KNN inference path is deferred to §3.11.
                // Returning a low-confidence "llm_fallthrough" pick makes
                // the hybrid path fall back to LLM, preserving accuracy.
                ("llm_fallthrough".to_string(), 0.0)
            }
        }
    }
}

/// TF-IDF + multinomial LR inference. Returns `(class_id, softmax_top)`.
///
/// Tokenisation matches the trainer (`examples/train_picker.rs`):
/// lowercase, split on non-alphanumeric, filter empties.
///
/// OOV detection: if the input has zero in-vocab tokens, the TF-IDF
/// vector collapses to zero and logits reduce to the trained intercepts.
/// On the corpus the `llm_fallthrough` intercept is the largest (its class
/// has the highest base rate among non-claim utterances), so an all-OOV
/// input would otherwise return `llm_fallthrough` with high softmax
/// confidence — a confidently wrong pick. Surfaced in S3.7 UTM smoke
/// §5.3 ("is it gonna chuck it down later"). We detect this case
/// explicitly and return a sentinel low-confidence pick so the hybrid
/// picker falls back to the LLM call.
fn predict_tfidf_lr(
    text: &str,
    vocab_idx: &HashMap<String, usize>,
    classes: &[String],
    idf: &[f32],
    weights: &[Vec<f32>],
    intercepts: &[f32],
) -> (String, f32) {
    // 1. Tokenise and count term frequencies against the known vocab.
    let mut tf = vec![0u32; idf.len()];
    let mut total = 0u32;
    let mut in_vocab = 0u32;
    for token in tokenise(text) {
        total += 1;
        if let Some(&i) = vocab_idx.get(&token) {
            tf[i] += 1;
            in_vocab += 1;
        }
    }
    if total == 0 || in_vocab == 0 {
        // No signal (empty text OR every token is out-of-vocab). Return
        // a low-confidence pick; the hybrid picker's threshold will fail
        // and the LLM picker will fire.
        return (classes.first().cloned().unwrap_or_default(), 0.0);
    }

    // 2. Build the TF-IDF feature vector (term_count * idf).
    //    sklearn-style sublinear TF is off — counts are small (utterances
    //    are short), the linear form is fine here.
    let total_f = total as f32;
    let mut x = vec![0f32; idf.len()];
    for (i, &count) in tf.iter().enumerate() {
        if count > 0 {
            x[i] = (count as f32 / total_f) * idf[i];
        }
    }
    // L2-normalise (matches scikit-learn TfidfVectorizer default).
    let norm = x.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 0.0 {
        for v in x.iter_mut() {
            *v /= norm;
        }
    }

    // 3. Compute logits per class: logit_k = intercepts[k] + w[k] · x.
    let mut logits = vec![0f32; classes.len()];
    for (k, row) in weights.iter().enumerate() {
        let mut z = intercepts[k];
        for (i, &xi) in x.iter().enumerate() {
            if xi != 0.0 {
                z += row[i] * xi;
            }
        }
        logits[k] = z;
    }

    // 4. Softmax → confidence + argmax.
    softmax_argmax(&logits, classes)
}

fn softmax_argmax(logits: &[f32], classes: &[String]) -> (String, f32) {
    let max = logits.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let exps: Vec<f32> = logits.iter().map(|z| (z - max).exp()).collect();
    let sum: f32 = exps.iter().sum();
    let probs: Vec<f32> = exps.iter().map(|e| e / sum).collect();
    let (best_idx, &best_prob) = probs
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
        .unwrap_or((0, &0.0));
    let id = classes.get(best_idx).cloned().unwrap_or_default();
    (id, best_prob)
}

/// Tokenise an utterance: lowercase, split on non-alphanumeric, filter
/// empties. Must stay in sync with `examples/train_picker.rs::tokenise`.
pub fn tokenise(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three_class_weights() -> TfidfLrWeights {
        // Vocab: timer / weather / play
        // Classes: timer / weather / bbc
        // Each class's weight vector is one-hot on its keyword, so the
        // argmax matches the keyword in the input.
        TfidfLrWeights {
            vocab: vec!["timer".into(), "weather".into(), "play".into()],
            classes: vec!["timer".into(), "weather".into(), "bbc".into()],
            idf: vec![1.0, 1.0, 1.0],
            weights: vec![
                vec![5.0, -2.0, -2.0],
                vec![-2.0, 5.0, -2.0],
                vec![-2.0, -2.0, 5.0],
            ],
            intercepts: vec![0.0, 0.0, 0.0],
        }
    }

    #[test]
    fn predict_picks_class_matching_keyword() {
        let c = Classifier::from_weights(ClassifierWeights::TfidfLr(three_class_weights()))
            .expect("load");
        let (id, conf) = c.predict("set a timer please");
        assert_eq!(id, "timer");
        assert!(conf > 0.5, "expected high confidence, got {conf}");

        let (id, _) = c.predict("what's the weather today");
        assert_eq!(id, "weather");

        let (id, _) = c.predict("play radio four");
        assert_eq!(id, "bbc");
    }

    #[test]
    fn predict_on_empty_text_returns_zero_confidence() {
        // Empty text → no signal → 0.0 confidence so hybrid falls back
        // to LLM picker.
        let c = Classifier::from_weights(ClassifierWeights::TfidfLr(three_class_weights()))
            .expect("load");
        let (_id, conf) = c.predict("");
        assert_eq!(conf, 0.0);
    }

    #[test]
    fn predict_on_all_oov_text_returns_zero_confidence() {
        // Input has tokens but none are in vocab → 0.0 confidence so
        // the hybrid picker falls back to LLM. This is the §5.3 case from
        // S3.7 UTM smoke ("is it gonna chuck it down later" — every token
        // OOV; classifier was previously returning the highest-intercept
        // class at 0.99 confidence, which is a confidently wrong pick).
        let c = Classifier::from_weights(ClassifierWeights::TfidfLr(three_class_weights()))
            .expect("load");
        let (_id, conf) = c.predict("nonexistent xyzzy");
        assert_eq!(
            conf, 0.0,
            "all-OOV input must return 0.0 confidence so hybrid falls back"
        );
    }

    #[test]
    fn predict_on_partial_oov_keeps_signal() {
        // One in-vocab token + one OOV token → in_vocab > 0 → normal
        // softmax over the in-vocab features. The OOV-detect guard only
        // fires when EVERY token is OOV.
        let c = Classifier::from_weights(ClassifierWeights::TfidfLr(three_class_weights()))
            .expect("load");
        let (id, conf) = c.predict("set xyzzy timer");
        assert_eq!(id, "timer");
        assert!(conf > 0.5);
    }

    /// voice-help regression, live incident 2026-07-27: the shipped
    /// weights (trained before the help skill existed) routed "what can
    /// you do?" to `weather` at 0.94 confidence — over the 0.6 hybrid
    /// threshold — so the aggregator (which owns the `help` tool) never
    /// saw the turn and the user got the no-route apology. Help questions
    /// MUST classify as `llm_fallthrough`; this pins the COMMITTED
    /// weights file, so a retrain that regresses it fails here.
    #[test]
    fn committed_weights_route_help_questions_to_the_aggregator() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("picker_weights.json");
        let c = Classifier::load_from_path(&path).expect("load committed picker weights");
        // The 0.6 threshold is prod's RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD:
        // below it the hybrid picker falls back to the LLM picker, so a
        // low-confidence wrong pick is tolerable; a confident one is not.
        for utt in [
            "what can you do?",
            "can you tell me about your capabilities?",
            "how do timers work?",
            "how do I set a timer?",
            "can I set two timers at once?",
            "how does the shopping list work?",
        ] {
            let (id, conf) = c.predict(utt);
            assert!(
                id == "llm_fallthrough" || conf < 0.6,
                "help question {utt:?} confidently picked {id:?} at {conf:.2} — \
                 must route to the aggregator (llm_fallthrough) or fall below \
                 the hybrid threshold"
            );
        }
        // Question-shaped COMMANDS must keep their confident direct routes.
        let (id, _) = c.predict("what's the weather today");
        assert_eq!(
            id, "weather",
            "weather question must still route to weather"
        );
    }

    /// `search_bbc_sounds` was retired (`.scratch/bbc-search-endpoint-missing/01`):
    /// a find/search request for a programme must reach a path that offers
    /// `play_audio` — the bbc skill's scoped call or the aggregator — and the
    /// committed weights must not confidently send it anywhere else.
    #[test]
    fn committed_weights_route_find_requests_to_a_play_audio_path() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("picker_weights.json");
        let c = Classifier::load_from_path(&path).expect("load committed picker weights");
        for utt in ["find in our time", "search for more or less"] {
            let (id, conf) = c.predict(utt);
            assert!(
                id == "bbc" || id == "llm_fallthrough" || conf < 0.6,
                "find request {utt:?} confidently picked {id:?} at {conf:.2}"
            );
        }
    }

    #[test]
    fn load_rejects_mismatched_shapes() {
        let bad = TfidfLrWeights {
            vocab: vec!["a".into(), "b".into()],
            classes: vec!["x".into()],
            idf: vec![1.0, 1.0],
            weights: vec![vec![0.5, 0.5, 0.5]], // wrong length
            intercepts: vec![0.0],
        };
        let res = Classifier::from_weights(ClassifierWeights::TfidfLr(bad));
        assert!(res.is_err());
    }

    #[test]
    fn tokenise_lowercases_and_splits() {
        assert_eq!(
            tokenise("Set a 10-minute Timer!"),
            vec!["set", "a", "10", "minute", "timer"]
        );
        assert_eq!(tokenise(""), Vec::<String>::new());
        assert_eq!(tokenise("   "), Vec::<String>::new());
    }
}
