//! Argon2id hashing and verification with bounded concurrency.
//!
//! Argon2 is deliberately expensive. Work runs on the blocking thread pool and
//! a semaphore caps how many hashes run at once, so a flood of login or
//! setup requests cannot starve the rest of the server.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier},
};
use tokio::sync::Semaphore;

use super::error::AuthError;

/// Maximum number of argon2 operations running at the same time.
pub const MAX_CONCURRENT_HASHES: usize = 4;

/// Hashes and verifies passwords; cheap to share behind an `Arc`.
#[derive(Debug)]
pub struct PasswordService {
    permits: Arc<Semaphore>,
    verifications: AtomicUsize,
}

impl PasswordService {
    /// Creates the service with [`MAX_CONCURRENT_HASHES`] permits.
    pub fn new() -> Result<Self, AuthError> {
        Self::with_permits(MAX_CONCURRENT_HASHES)
    }

    /// Creates the service allowing `permits` concurrent argon2 operations.
    pub fn with_permits(permits: usize) -> Result<Self, AuthError> {
        Ok(Self {
            permits: Arc::new(Semaphore::new(permits)),
            verifications: AtomicUsize::new(0),
        })
    }

    /// Hashes `password` into a PHC string (`$argon2id$...`) with a random salt.
    pub async fn hash(&self, password: &str) -> Result<String, AuthError> {
        let password = password.to_owned();
        self.run_limited(move || hash_blocking(&password)).await?
    }

    /// Checks `password` against a stored PHC string; `false` on mismatch.
    pub async fn verify(&self, password: &str, hash: &str) -> Result<bool, AuthError> {
        self.verifications.fetch_add(1, Ordering::Relaxed);
        let (password, hash) = (password.to_owned(), hash.to_owned());
        self.run_limited(move || Ok(verify_blocking(&password, &hash)))
            .await?
    }

    /// Number of verifications started so far; used by tests.
    pub fn verifications(&self) -> usize {
        self.verifications.load(Ordering::Relaxed)
    }

    /// Runs `job` on the blocking pool while holding a semaphore permit.
    async fn run_limited<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, AuthError> {
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| AuthError::Internal(format!("hash semaphore: {e}")))?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            job()
        })
        .await
        .map_err(|e| AuthError::Internal(format!("hash task: {e}")))
    }
}

/// Hashes with default argon2id parameters and a fresh random salt.
fn hash_blocking(password: &str) -> Result<String, AuthError> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| AuthError::Internal(format!("argon2 hash: {e}")))
}

/// Verifies against a PHC string; a malformed stored hash counts as a mismatch.
fn verify_blocking(password: &str, hash: &str) -> bool {
    Argon2::default()
        .verify_password(password.as_bytes(), hash)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hash_is_argon2id_and_verifies() {
        let svc = PasswordService::new().unwrap();
        let hash = svc.hash("correct horse battery").await.unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(!hash.contains("correct horse"));
        assert!(svc.verify("correct horse battery", &hash).await.unwrap());
        assert!(!svc.verify("wrong horse battery", &hash).await.unwrap());
    }

    #[tokio::test]
    async fn salts_differ_between_hashes() {
        let svc = PasswordService::new().unwrap();
        let a = svc.hash("same password 123").await.unwrap();
        let b = svc.hash("same password 123").await.unwrap();
        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn malformed_hash_is_a_mismatch_not_an_error() {
        let svc = PasswordService::new().unwrap();
        assert!(!svc.verify("whatever password", "not-a-hash").await.unwrap());
    }
}
