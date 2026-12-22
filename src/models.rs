use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadArtifact {
    pub id: String,
    pub thread_id: String,
    pub path: String,
    pub kind: String,
    pub prompt: String,
    pub style_type: String,
    pub provider: String,
    pub parent_artifact_id: Option<String>,
    pub created_at: i64,
}
