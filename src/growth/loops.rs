use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrendCandidate {
    pub source: String,
    pub topic: String,
    pub relevance: u8, // 0..=100
    pub matched_commit: Option<String>,
}

/// Rank Trend Radar hits by relevance, boosting hits backed by a real shipped commit.
pub fn rank_trend_hits(mut hits: Vec<TrendCandidate>) -> Vec<TrendCandidate> {
    hits.sort_by(|a, b| {
        let sa = a.relevance as u16 + if a.matched_commit.is_some() { 10 } else { 0 };
        let sb = b.relevance as u16 + if b.matched_commit.is_some() { 10 } else { 0 };
        sb.cmp(&sa)
    });
    hits
}

/// Compiles `taste.rs` confidence rules into a compact `<= 600` token static prompt prefix.
pub struct TasteConfidenceEngine;

impl TasteConfidenceEngine {
    pub fn compile_constitution(rules: &[(String, u8)], min_confidence: u8) -> Vec<String> {
        let mut kept: Vec<String> = rules
            .iter()
            .filter(|(_, conf)| *conf >= min_confidence)
            .map(|(r, conf)| format!("- [{conf}%] {r}"))
            .collect();
        kept.sort();
        kept
    }
}
