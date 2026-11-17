//! Published reference-model scores, not measurements of our quantized Mac builds.
//! Snapshot of the public Open ASR Leaderboard's English and multilingual tables.
use crate::local_audio::ModelChoice;
use serde::Deserialize;
use std::sync::LazyLock;

pub const LANGUAGES: [&str; 4] = ["English", "German", "Spanish", "French"];

#[derive(Deserialize)]
pub struct Catalog {
    pub version: String,
    pub published: String,
    pub retrieved: String,
    pub source: String,
    pub models: Vec<Benchmark>,
}

#[derive(Deserialize)]
pub struct Benchmark {
    pub model_id: String,
    /// WER percentages in LANGUAGES order. Missing results remain unavailable.
    pub wer: [Option<f64>; 4],
    pub rtfx: Option<f64>,
}

static CATALOG: LazyLock<Result<Catalog, serde_json::Error>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../../data/asr-benchmarks.json")));

pub fn catalog() -> Option<&'static Catalog> {
    CATALOG.as_ref().ok()
}

pub fn for_model(model: ModelChoice) -> Option<&'static Benchmark> {
    let id = match model {
        ModelChoice::Nemotron => "nvidia/nemotron-3.5-asr-streaming-0.6b",
        ModelChoice::Whisper => "openai/whisper-large-v3-turbo",
        ModelChoice::Parakeet => "nvidia/parakeet-tdt-0.6b-v3",
    };
    catalog()?.models.iter().find(|entry| entry.model_id == id)
}

pub fn wer_label(score: Option<f64>) -> String {
    score.map_or_else(|| "Not reported".into(), |value| format!("{value:.2}%"))
}

pub fn delivery(model: ModelChoice) -> &'static str {
    match model {
        ModelChoice::Nemotron => "Live · streaming",
        ModelChoice::Whisper | ModelChoice::Parakeet => "Chunked · ~12 seconds",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_covers_shipped_models_without_confusing_runtime_variants() {
        let catalog = catalog().unwrap();
        assert_eq!(catalog.models.len(), ModelChoice::ALL.len());
        assert!(
            catalog
                .source
                .ends_with(&format!("version={}", catalog.version))
        );
        assert!(catalog.published <= catalog.retrieved);
        let ids: std::collections::BTreeSet<_> =
            catalog.models.iter().map(|entry| &entry.model_id).collect();
        assert_eq!(ids.len(), catalog.models.len());
        for model in ModelChoice::ALL {
            let scores = for_model(model).unwrap();
            assert!(
                scores
                    .wer
                    .iter()
                    .all(|v| v.is_some_and(|v| v.is_finite() && v >= 0.))
            );
            assert!(scores.rtfx.is_some_and(|v| v.is_finite() && v > 0.));
        }
    }

    #[test]
    fn missing_scores_are_not_zero_and_wer_is_not_capped_or_inverted() {
        assert_eq!(wer_label(None), "Not reported");
        assert_eq!(wer_label(Some(105.25)), "105.25%");
        assert_eq!(wer_label(Some(4.12)), "4.12%");
        let missing: Benchmark = serde_json::from_str(
            r#"{"model_id":"unknown","wer":[null,null,null,null],"rtfx":null}"#,
        )
        .unwrap();
        assert!(missing.wer.iter().all(Option::is_none));
        assert!(missing.rtfx.is_none());
    }
}
