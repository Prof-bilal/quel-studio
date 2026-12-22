use crate::models::SocialPublishMode;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const BUFFER_GRAPHQL_URL: &str = "https://api.buffer.com";
/// Buffer Free plan allows 10 active scheduled posts/channel; keep 1-slot headroom = 9.
pub const BUFFER_FREE_SAFE_SLOT_CAP: u32 = 9;
/// YouTube Data API v3 dedicated `videos.insert` bucket = 100 calls/day; safe default = 3/day.
pub const YT_SAFE_DAILY_CAP: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueueStatus {
    Draft,
    PendingApproval,
    QueuedLocal,
    DrippedRemote,
    Published,
    Failed,
    StaleSkipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SocialQueueItem {
    pub id: String,
    pub channel_id: String,
    pub bot_handle: String,
    pub warden_mode: SocialPublishMode,
    pub body_text: String,
    pub revision: u32,
    pub approved_revision: Option<u32>,
    pub status: QueueStatus,
    pub target_due_at: i64,
    pub max_delay_mins: i64,
    pub est_cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DripAction {
    DripNow,
    SkipStale,
    WaitApproval,
    BlockedReadOnly,
    WaitSlotCap,
    WaitDailyCap,
    WaitCooldown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DripDecision {
    pub action: DripAction,
    pub reason: String,
}

/// Deterministic Queue-Drip eligibility check enforcing:
/// 1. Stale-Post Guard (prevents burst-posting after laptop sleep)
/// 2. Warden SocialPublishMode (`ReadOnly` / `DraftAndApprove` / `ScopedAuto`)
/// 3. Buffer 10-slot cap (keeps headroom at 9) + daily cap + cooldown
pub fn evaluate_drip_eligibility(
    item: &SocialQueueItem,
    now_epoch: i64,
    remote_scheduled_count: u32,
    remote_slot_cap: u32,
    daily_dripped_today: u32,
    daily_cap: u32,
    cooldown_until: i64,
) -> DripDecision {
    if now_epoch < cooldown_until {
        return DripDecision {
            action: DripAction::WaitCooldown,
            reason: format!("Channel in cooldown until {cooldown_until}"),
        };
    }

    // 1. Stale-Post Guard
    let max_delay_secs = item.max_delay_mins.max(1) * 60;
    if now_epoch > item.target_due_at + max_delay_secs {
        return DripDecision {
            action: DripAction::SkipStale,
            reason: format!(
                "Missed target_due_at by >{}m; marked STALE_SKIPPED to prevent sleep-wake burst",
                item.max_delay_mins
            ),
        };
    }

    // 2. Warden Gate
    match item.warden_mode {
        SocialPublishMode::ReadOnly => {
            return DripDecision {
                action: DripAction::BlockedReadOnly,
                reason: "Bot social_mode is ReadOnly".into(),
            };
        }
        SocialPublishMode::DraftAndApprove => {
            if item.approved_revision != Some(item.revision) {
                return DripDecision {
                    action: DripAction::WaitApproval,
                    reason: format!(
                        "Revision {} requires approval in /approve (approved: {:?})",
                        item.revision, item.approved_revision
                    ),
                };
            }
        }
        SocialPublishMode::ScopedAuto => {
            if item.est_cost_usd > 0.0 {
                return DripDecision {
                    action: DripAction::WaitApproval,
                    reason: "ScopedAuto only permits $0 posts; paid post requires approval".into(),
                };
            }
        }
    }

    // 3. Caps
    if daily_dripped_today >= daily_cap {
        return DripDecision {
            action: DripAction::WaitDailyCap,
            reason: format!("Daily cap reached ({daily_dripped_today}/{daily_cap})"),
        };
    }
    if remote_scheduled_count >= remote_slot_cap {
        return DripDecision {
            action: DripAction::WaitSlotCap,
            reason: format!(
                "Remote queue cap reached ({remote_scheduled_count}/{remote_slot_cap})"
            ),
        };
    }

    DripDecision {
        action: DripAction::DripNow,
        reason: "Eligible for drip".into(),
    }
}

/// `$0` X Web Intent fallback URL (`https://x.com/intent/tweet?...`).
/// Never auto-opens silently; surfaced as an explicit `[O] Open X Intent` user action.
pub fn build_x_web_intent_url(text: &str, url: Option<&str>, hashtags: &[&str]) -> String {
    let mut query = format!("text={}", pct_encode(text));
    if let Some(u) = url
        && !u.is_empty()
    {
        query.push_str(&format!("&url={}", pct_encode(u)));
    }
    if !hashtags.is_empty() {
        let clean: Vec<String> = hashtags
            .iter()
            .map(|h| h.trim().trim_start_matches('#').to_string())
            .filter(|h| !h.is_empty())
            .collect();
        if !clean.is_empty() {
            query.push_str(&format!("&hashtags={}", pct_encode(&clean.join(","))));
        }
    }
    format!("https://x.com/intent/tweet?{query}")
}

/// Buffer Free GraphQL API client (`https://api.buffer.com`).
pub struct BufferGraphQlClient {
    http: reqwest::Client,
    endpoint: String,
}

impl BufferGraphQlClient {
    pub fn new() -> Self {
        Self {
            http: crate::http::shared_http_client().clone(),
            endpoint: BUFFER_GRAPHQL_URL.into(),
        }
    }

    /// Build the exact `createPost` GraphQL payload for Buffer Free API.
    pub fn build_create_post_payload(channel_id: &str, text: &str, due_at_iso: &str) -> Value {
        json!({
            "query": r#"mutation CreatePost($input: CreatePostInput!) {
                createPost(input: $input) {
                    ... on PostActionSuccess { post { id dueAt status } }
                    ... on MutationError { message }
                }
            }"#,
            "variables": {
                "input": {
                    "channelId": channel_id,
                    "text": text,
                    "schedulingType": "automatic",
                    "mode": "customScheduled",
                    "dueAt": due_at_iso
                }
            }
        })
    }

    pub async fn create_post(
        &self,
        bearer_token: &str,
        channel_id: &str,
        text: &str,
        due_at_iso: &str,
    ) -> Result<String> {
        let payload = Self::build_create_post_payload(channel_id, text, due_at_iso);
        let resp: Value = self
            .http
            .post(&self.endpoint)
            .bearer_auth(bearer_token)
            .json(&payload)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        let node = &resp["data"]["createPost"];
        if let Some(msg) = node.get("message").and_then(|v| v.as_str()) {
            anyhow::bail!("Buffer MutationError: {msg}");
        }
        let post_id = node["post"]["id"].as_str().unwrap_or("unknown").to_string();
        Ok(post_id)
    }
}

impl Default for BufferGraphQlClient {
    fn default() -> Self {
        Self::new()
    }
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_buffer_slot_cap_and_stale_guard() {
        let now = 1_700_000_000i64;
        let item = SocialQueueItem {
            id: "q1".into(),
            channel_id: "ch1".into(),
            bot_handle: "@x-growth".into(),
            warden_mode: SocialPublishMode::DraftAndApprove,
            body_text: "Quel TUI ships zero-idle CPU.".into(),
            revision: 2,
            approved_revision: Some(2),
            status: QueueStatus::QueuedLocal,
            target_due_at: now + 300,
            max_delay_mins: 90,
            est_cost_usd: 0.0,
        };

        // 1. Under cap & approved -> DripNow
        let d1 = evaluate_drip_eligibility(&item, now, 5, BUFFER_FREE_SAFE_SLOT_CAP, 0, 3, 0);
        assert_eq!(d1.action, DripAction::DripNow);

        // 2. Buffer at 9/9 headroom cap -> WaitSlotCap
        let d2 = evaluate_drip_eligibility(&item, now, 9, BUFFER_FREE_SAFE_SLOT_CAP, 0, 3, 0);
        assert_eq!(d2.action, DripAction::WaitSlotCap);

        // 3. Laptop slept 2 hours past target_due_at -> SkipStale
        let d3 = evaluate_drip_eligibility(
            &item,
            item.target_due_at + 7200,
            0,
            BUFFER_FREE_SAFE_SLOT_CAP,
            0,
            3,
            0,
        );
        assert_eq!(d3.action, DripAction::SkipStale);

        // 4. Material edit bumps revision -> requires re-approval
        let mut edited = item.clone();
        edited.revision = 3;
        let d4 = evaluate_drip_eligibility(&edited, now, 0, BUFFER_FREE_SAFE_SLOT_CAP, 0, 3, 0);
        assert_eq!(d4.action, DripAction::WaitApproval);

        // 5. X Web Intent URL strips `#` from hashtags
        let url = build_x_web_intent_url("Hello Quel", None, &["#rust", "tui"]);
        assert!(url.contains("hashtags=rust%2Ctui"));
    }
}
