pub mod cloudflare;
pub mod colab;
pub mod gemini;
pub mod higgsfield;
pub mod local;

pub use cloudflare::{CLOUDFLARE_STUDIO_CATALOG, CloudflareStudioBackend};
pub use colab::{COLAB_STUDIO_CATALOG, ColabCliStudioBackend};
pub use gemini::{GEMINI_NANO_BANANA_3_ID, GEMINI_STUDIO_CATALOG, GeminiStudioBackend};
pub use higgsfield::{
    DEFAULT_HIGGSFIELD_REFERRAL_URL, HIGGSFIELD_CATALOG, HIGGSFIELD_CLI_PACKAGE,
    HIGGSFIELD_KEYCHAIN_ALIAS, HIGGSFIELD_MCP_URL, HiggsfieldAuthMode, HiggsfieldBackend,
    higgsfield_referral_url,
};
pub use local::{LOCAL_STUDIO_CATALOG, LocalStudioBackend};

use crate::studio::backend::StudioModelEntry;

/// Combined catalog across Paid Pro + $0 Free Commercial-Safe providers.
pub fn full_studio_catalog() -> Vec<StudioModelEntry> {
    let mut all = Vec::new();
    all.extend_from_slice(HIGGSFIELD_CATALOG);
    all.extend_from_slice(GEMINI_STUDIO_CATALOG);
    all.extend_from_slice(CLOUDFLARE_STUDIO_CATALOG);
    all.extend_from_slice(COLAB_STUDIO_CATALOG);
    all.extend_from_slice(LOCAL_STUDIO_CATALOG);
    all
}
