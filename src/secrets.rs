use crate::traits::{SecretBackendKind, SecretError, SecretStore};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use zeroize::Zeroizing;

const SERVICE_NAME: &str = "dev.quel.secrets";

pub struct KeychainSecretStore {
    backend: SecretBackendKind,
    ram_fallback: Arc<RwLock<HashMap<String, Zeroizing<String>>>>,
}

impl KeychainSecretStore {
    pub fn new() -> Self {
        let probe_ok = keyring::Entry::new(SERVICE_NAME, "__quel_probe__").is_ok();
        Self {
            backend: if probe_ok {
                SecretBackendKind::OsKeychain
            } else {
                SecretBackendKind::SessionRamOnly
            },
            ram_fallback: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn session_ram_only() -> Self {
        Self {
            backend: SecretBackendKind::SessionRamOnly,
            ram_fallback: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl Default for KeychainSecretStore {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SecretStore for KeychainSecretStore {
    async fn get(&self, alias: &str) -> Result<Option<Zeroizing<String>>, SecretError> {
        {
            let guard = self.ram_fallback.read().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = guard.get(alias) {
                return Ok(Some(cached.clone()));
            }
        }
        if self.backend == SecretBackendKind::OsKeychain {
            let alias_owned = alias.to_string();
            let res = tokio::task::spawn_blocking(move || {
                let entry = keyring::Entry::new(SERVICE_NAME, &alias_owned)
                    .map_err(|e| SecretError::Unavailable(e.to_string()))?;
                match entry.get_password() {
                    Ok(pw) => Ok(Some(Zeroizing::new(pw))),
                    Err(keyring::Error::NoEntry) => Ok(None),
                    Err(e) => Err(SecretError::Unavailable(e.to_string())),
                }
            })
            .await
            .map_err(|e| SecretError::Storage(e.to_string()))?;

            if let Ok(Some(found)) = res {
                let mut guard = self.ram_fallback.write().unwrap_or_else(|e| e.into_inner());
                guard.insert(alias.to_string(), found.clone());
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    async fn set(&self, alias: &str, secret: Zeroizing<String>) -> Result<(), SecretError> {
        {
            let mut guard = self.ram_fallback.write().unwrap_or_else(|e| e.into_inner());
            guard.insert(alias.to_string(), secret.clone());
        }
        if self.backend == SecretBackendKind::OsKeychain {
            let alias_owned = alias.to_string();
            let value = secret.to_string();
            tokio::task::spawn_blocking(move || {
                let entry = keyring::Entry::new(SERVICE_NAME, &alias_owned)
                    .map_err(|e| SecretError::Unavailable(e.to_string()))?;
                entry
                    .set_password(&value)
                    .map_err(|e| SecretError::Storage(e.to_string()))
            })
            .await
            .map_err(|e| SecretError::Storage(e.to_string()))??;
        }
        Ok(())
    }

    async fn delete(&self, alias: &str) -> Result<(), SecretError> {
        {
            let mut guard = self.ram_fallback.write().unwrap_or_else(|e| e.into_inner());
            guard.remove(alias);
        }
        if self.backend == SecretBackendKind::OsKeychain {
            let alias_owned = alias.to_string();
            tokio::task::spawn_blocking(move || {
                let entry = keyring::Entry::new(SERVICE_NAME, &alias_owned)
                    .map_err(|e| SecretError::Unavailable(e.to_string()))?;
                match entry.delete_credential() {
                    Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                    Err(e) => Err(SecretError::Storage(e.to_string())),
                }
            })
            .await
            .map_err(|e| SecretError::Storage(e.to_string()))??;
        }
        Ok(())
    }

    fn backend_kind(&self) -> SecretBackendKind {
        self.backend
    }
}
