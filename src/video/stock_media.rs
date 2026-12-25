use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// 24-hour local disk cache TTL for stock media search JSON and downloaded assets.
pub const STOCK_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Minimum image width required for crisp `1080p` framing (avoids blurry/letterboxed assets).
pub const MIN_STOCK_WIDTH_PX: u32 = 1000;

/// Descriptive User-Agent required by Wikimedia Commons API policy.
pub const WIKIMEDIA_USER_AGENT: &str = "QuelStudio/0.1 (local-first video engine; CC0/PD stock fetcher)";

/// Return true only for modes allowed to use stock imagery (`concept` and `documentary`).
/// `technical` mode MUST remain 100% product-grounded (zero stock imagery).
pub fn stock_media_allowed_for_mode(mode_id: &str) -> bool {
    matches!(
        mode_id.trim().to_ascii_lowercase().as_str(),
        "concept" | "documentary"
    )
}

/// Fail-closed license verification: allows only verified CC0, Public Domain, or
/// Pixabay Content License entries (never NC/ND/watermarked/unknown licenses).
pub fn is_verified_free_license(license: &str) -> bool {
    let norm = license.trim().to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "cc0" | "pdm" | "public domain" | "public-domain" | "cc0 1.0" | "pixabay" | "pixabay content license"
    )
}

/// Allowlist strictly `https:` download URLs.
pub fn is_safe_stock_url(url: &str) -> bool {
    url.trim().to_ascii_lowercase().starts_with("https://")
}

/// Openverse search URL (default, zero API key) enforcing strict `license=cc0,pdm`.
pub fn build_openverse_search_url(query: &str, page_size: u32) -> String {
    let q = query.trim().replace(' ', "+");
    format!(
        "https://api.openverse.org/v1/images/?q={q}&license=cc0,pdm&page_size={page_size}"
    )
}

/// Wikimedia Commons search URL (default fallback, zero API key).
pub fn build_wikimedia_search_url(query: &str, limit: u32) -> String {
    let q = query.trim().replace(' ', "+");
    format!(
        "https://commons.wikimedia.org/w/api.php?action=query&generator=search&gsrnamespace=6&gsrlimit={limit}&gsrsearch={q}&prop=imageinfo&iiprop=url|size|extmetadata&format=json"
    )
}

/// Optional Pixabay photo search URL (returns `None` when `PIXABAY_API_KEY` is unset).
pub fn build_pixabay_photo_url(query: &str, api_key: Option<&str>) -> Option<String> {
    let key = api_key.map(str::trim).filter(|k| !k.is_empty())?;
    let q = query.trim().replace(' ', "+");
    Some(format!(
        "https://pixabay.com/api/?key={key}&q={q}&image_type=photo&safesearch=true&min_width={MIN_STOCK_WIDTH_PX}"
    ))
}

/// Optional Pixabay HD video search URL (returns `None` when `PIXABAY_API_KEY` is unset).
pub fn build_pixabay_video_url(query: &str, api_key: Option<&str>) -> Option<String> {
    let key = api_key.map(str::trim).filter(|k| !k.is_empty())?;
    let q = query.trim().replace(' ', "+");
    Some(format!(
        "https://pixabay.com/api/videos/?key={key}&q={q}&safesearch=true"
    ))
}

/// Check whether a local cache file exists and is younger than `ttl` (default 24h).
pub fn is_cache_fresh(path: &Path, now: SystemTime, ttl: Duration) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    now.duration_since(modified).is_ok_and(|age| age < ttl)
}

/// Attribution record written into `<output_dir>/credits.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StockCredit {
    pub asset_id: String,
    pub source: String,
    pub title: String,
    pub author: String,
    pub license: String,
    pub source_url: String,
    pub local_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct StockCreditsFile {
    #[serde(default)]
    pub credits: Vec<StockCredit>,
}

impl StockCreditsFile {
    /// Validate a candidate credit fail-closed before recording it.
    pub fn push_verified(&mut self, credit: StockCredit) -> Result<()> {
        anyhow::ensure!(
            is_verified_free_license(&credit.license),
            "rejected asset `{}`: unverified or restricted license `{}`",
            credit.asset_id,
            credit.license
        );
        anyhow::ensure!(
            is_safe_stock_url(&credit.source_url),
            "rejected asset `{}`: non-https source URL `{}`",
            credit.asset_id,
            credit.source_url
        );
        self.credits.push(credit);
        Ok(())
    }

    pub fn save_json(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("failed writing credits file {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openverse_enforces_cc0_pdm_and_pixabay_gates_on_api_key() {
        let ov = build_openverse_search_url("minimal dark architecture", 10);
        assert!(ov.starts_with("https://api.openverse.org/v1/images/"));
        assert!(ov.contains("license=cc0,pdm"));

        let wm = build_wikimedia_search_url("server rack", 5);
        assert!(wm.starts_with("https://commons.wikimedia.org/w/api.php"));
        assert!(WIKIMEDIA_USER_AGENT.contains("QuelStudio"));

        assert!(build_pixabay_photo_url("office", None).is_none());
        assert!(build_pixabay_photo_url("office", Some("")).is_none());
        assert!(build_pixabay_video_url("office", None).is_none());
        let px = build_pixabay_photo_url("office", Some("demo-key")).unwrap();
        assert!(px.contains("key=demo-key"));
        assert!(px.contains("min_width=1000"));
        assert!(build_pixabay_video_url("office", Some("demo-key"))
            .unwrap()
            .contains("/api/videos/"));
    }

    #[test]
    fn mode_gate_rejects_technical_and_allows_concept_and_documentary() {
        assert!(stock_media_allowed_for_mode("concept"));
        assert!(stock_media_allowed_for_mode("documentary"));
        assert!(!stock_media_allowed_for_mode("technical"));
        assert!(!stock_media_allowed_for_mode("x-launch"));
    }

    #[test]
    fn cache_freshness_credits_json_and_license_fail_closed() {
        let tmp = std::env::temp_dir().join(format!("quel-stock-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let cache_file = tmp.join("search.json");
        std::fs::write(&cache_file, "{}").unwrap();
        assert!(is_cache_fresh(&cache_file, SystemTime::now(), STOCK_CACHE_TTL));
        assert!(!is_cache_fresh(
            &tmp.join("missing.json"),
            SystemTime::now(),
            STOCK_CACHE_TTL
        ));

        let mut credits = StockCreditsFile::default();
        // Unknown / NC license rejected fail-closed.
        assert!(
            credits
                .push_verified(StockCredit {
                    asset_id: "bad1".into(),
                    source: "openverse".into(),
                    title: "Restricted".into(),
                    author: "Someone".into(),
                    license: "cc-by-nc".into(),
                    source_url: "https://example.com/a.jpg".into(),
                    local_path: "a.jpg".into(),
                })
                .is_err()
        );
        // Non-https URL rejected.
        assert!(
            credits
                .push_verified(StockCredit {
                    asset_id: "bad2".into(),
                    source: "openverse".into(),
                    title: "Insecure".into(),
                    author: "Someone".into(),
                    license: "cc0".into(),
                    source_url: "http://example.com/b.jpg".into(),
                    local_path: "b.jpg".into(),
                })
                .is_err()
        );
        // Valid CC0 entry accepted & persisted.
        credits
            .push_verified(StockCredit {
                asset_id: "ov-123".into(),
                source: "openverse".into(),
                title: "Clean Studio".into(),
                author: "Public".into(),
                license: "cc0".into(),
                source_url: "https://images.example.com/ov-123.jpg".into(),
                local_path: "stock/ov-123.jpg".into(),
            })
            .unwrap();
        let out = tmp.join("credits.json");
        credits.save_json(&out).unwrap();
        let reloaded: StockCreditsFile =
            serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(reloaded, credits);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
