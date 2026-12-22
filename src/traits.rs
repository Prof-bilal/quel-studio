use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecretBackendKind {
    OsKeychain,
    SessionRamOnly,
}

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("credential store unavailable: {0}")]
    Unavailable(String),
    #[error("secret storage error: {0}")]
    Storage(String),
}

#[async_trait]
pub trait SecretStore: Send + Sync {
    async fn get(&self, alias: &str) -> Result<Option<Zeroizing<String>>, SecretError>;
    async fn set(&self, alias: &str, secret: Zeroizing<String>) -> Result<(), SecretError>;
    async fn delete(&self, alias: &str) -> Result<(), SecretError>;
    fn backend_kind(&self) -> SecretBackendKind;
}
