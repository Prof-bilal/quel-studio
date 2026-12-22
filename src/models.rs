use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SocialPublishMode {
    ReadOnly,
    DraftAndApprove,
    ScopedAuto,
}

impl SocialPublishMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "ReadOnly",
            Self::DraftAndApprove => "Draft & Approve",
            Self::ScopedAuto => "Scoped Auto (cap: 3/day)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::ReadOnly => Self::DraftAndApprove,
            Self::DraftAndApprove => Self::ScopedAuto,
            Self::ScopedAuto => Self::ReadOnly,
        }
    }
}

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

#[derive(Debug, Clone)]
pub struct PublishSlot {
    pub channel: String,
    pub time: String,
    pub title: String,
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct StudioAsset {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub resolution: String,
    pub protocol: String,
    pub preview_art: Vec<String>,
    pub metadata: String,
    pub path: Option<std::path::PathBuf>,
}

impl StudioAsset {
    pub fn resolved_path(&self) -> Option<String> {
        if let Some(p) = &self.path {
            return Some(p.to_string_lossy().into_owned());
        }
        let trimmed = self.metadata.trim();
        if let Some(rest) = trimmed.strip_prefix("Saved to ") {
            let clean = rest.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
        if trimmed.contains('/')
            || trimmed.ends_with(".png")
            || trimmed.ends_with(".svg")
            || trimmed.ends_with(".mp4")
        {
            return Some(trimmed.to_string());
        }
        None
    }
}

#[derive(Debug, Clone)]
pub struct TrendHit {
    pub source: String,
    pub topic: String,
    pub score: u8,
    pub angle: String,
}

#[derive(Debug, Clone)]
pub struct TasteRule {
    pub rule: String,
    pub confidence: u8,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct WorkflowLoop {
    pub name: String,
    pub schedule: String,
    pub owner: String,
    pub active: bool,
    pub last_run: String,
    pub objective: String,
}
