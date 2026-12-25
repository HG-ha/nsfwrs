use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub actor: String,
    pub role: String, // "admin" | "reviewer" | "viewer" | "api_client"
    /// `None` means unrestricted (global admin). `Some(vec)` restricts strictly to listed project IDs.
    pub allowed_projects: Option<Vec<i64>>,
    /// Default project resolved for write/classify calls (pinned for project API keys).
    pub default_project_id: i64,
    pub user_id: Option<i64>,
    #[allow(dead_code)]
    pub user_display: Option<String>,
    pub pinned_project: bool,
}

impl AuthContext {
    pub fn global_admin(actor: String) -> Self {
        Self {
            actor,
            role: "admin".into(),
            allowed_projects: None,
            default_project_id: 1,
            user_id: None,
            user_display: None,
            pinned_project: false,
        }
    }

    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }

    pub fn can_write_moderation(&self) -> bool {
        matches!(self.role.as_str(), "admin" | "reviewer" | "api_client")
    }

    pub fn can_access_project(&self, project_id: i64) -> bool {
        match &self.allowed_projects {
            None => true,
            Some(ids) => ids.contains(&project_id),
        }
    }
}

pub fn hash_password(password: &str) -> Result<String, String> {
    if password.len() < 6 {
        return Err("密码至少 6 位".into());
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("password hash error: {}", e))
}

pub fn verify_password(password: &str, phc_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn random_token(prefix: &str) -> String {
    let mut buf = [0u8; 24];
    OsRng.fill_bytes(&mut buf);
    let mut hex = String::with_capacity(prefix.len() + buf.len() * 2);
    hex.push_str(prefix);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
}

pub fn token_sha256_hex(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    // Hash both inputs first so comparison runs in fixed 32 bytes without leaking secret length.
    let da = Sha256::digest(a);
    let db = Sha256::digest(b);
    let mut diff = 0u8;
    for (x, y) in da.iter().zip(db.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub async fn verify_password_async(password: String, phc_hash: String) -> bool {
    tokio::task::spawn_blocking(move || verify_password(&password, &phc_hash))
        .await
        .unwrap_or(false)
}

pub async fn hash_password_async(password: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|e| format!("password hash task error: {}", e))?
}

pub fn extract_cookie(cookie_header: Option<&str>, name: &str) -> Option<String> {
    let raw = cookie_header?;
    for part in raw.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix(&format!("{}=", name)) {
            let v = val.trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}
