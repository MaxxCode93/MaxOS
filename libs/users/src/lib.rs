//! Pure user account store, roles, capabilities and PBKDF2-HMAC-SHA256 verification.
//!
//! No runtime/OS I/O dependencies so it can be unit-tested on the host and shared across
//! `libs/wm`, `libs/app`, `user/compositor`, `user/settings` and `user/init`.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use maxos_abi::caps;
use maxos_abi::paths::USERS_DIR;
use maxos_crypto::ct;
use maxos_crypto::kdf::pbkdf2::pbkdf2_hmac_sha256;
use maxos_crypto::zeroize::Zeroize;

/// Default PBKDF2-HMAC-SHA256 iteration count for user passwords.
/// OWASP-recommended work factor for PBKDF2-HMAC-SHA256.
pub const PBKDF2_ITERATIONS: u32 = 600_000;
pub const SALT_LEN: usize = 16;
pub const HASH_LEN: usize = 32;

/// Account role (MaxOS supports only `Admin` and `Standard`, no Guest account).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Admin,
    Standard,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Standard => "standard",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "admin" => Some(Role::Admin),
            "standard" => Some(Role::Standard),
            _ => None,
        }
    }

    /// Maximum capability mask allowed for a session of this role.
    pub const fn default_caps(self) -> u64 {
        match self {
            Role::Admin => caps::ALL,
            Role::Standard => caps::STANDARD_USER,
        }
    }
}

/// Errors returned by user store management operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserError {
    InvalidUsername,
    InvalidDisplayName,
    InvalidPassword,
    DuplicateUsername,
    NotFound,
    CannotRemoveActive,
    LastAdmin,
    NoEntropy,
    Io,
}

/// A single MaxOS user account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserRecord {
    pub id: u16,
    pub username: String,
    pub display_name: String,
    pub role: Role,
    pub home: String,
    /// Empty string means passwordless account; otherwise `pbkdf2-sha256$<iters>$<salt_hex>$<hash_hex>`.
    pub password_hash: String,
    pub autologin: bool,
}

impl UserRecord {
    pub fn has_password(&self) -> bool {
        !self.password_hash.is_empty()
    }

    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }

    pub fn allowed_caps(&self) -> u64 {
        self.role.default_caps()
    }

    pub fn trash_dir(&self) -> String {
        format!("{}/.Trash", self.home)
    }

    pub fn personalization_conf(&self) -> String {
        format!("{}/.personalization.conf", self.home)
    }

    pub fn files_conf(&self) -> String {
        format!("{}/.files.conf", self.home)
    }
}

/// In-memory view of `/Data/Config/users.conf`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserStore {
    pub users: Vec<UserRecord>,
}

impl UserStore {
    /// Default single-admin store (`admin`, role `Admin`, `/Data/Users/admin`, no password, autologin).
    pub fn default_admin() -> Self {
        Self {
            users: vec![UserRecord {
                id: 1,
                username: String::from("admin"),
                display_name: String::from("Admin"),
                role: Role::Admin,
                home: format!("{USERS_DIR}/admin"),
                password_hash: String::new(),
                autologin: true,
            }],
        }
    }

    /// Serializes the store in a line-oriented, human-readable format.
    pub fn serialize(&self) -> String {
        let mut out = String::from("# MaxOS users (managed by system)\n");
        for u in &self.users {
            let auto = if u.autologin { "1" } else { "0" };
            out.push_str(&format!(
                "{}|{}|{}|{}|{}|{}|{}\n",
                u.id,
                u.username,
                sanitize_field(&u.display_name),
                u.role.as_str(),
                u.home,
                u.password_hash,
                auto
            ));
        }
        out
    }

    /// Parses `users.conf`. Invalid or corrupt lines are skipped; ensures at least one Admin if valid records exist.
    pub fn parse(text: &str) -> Self {
        let mut users = Vec::new();
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split('|').collect();
            if parts.len() != 7 {
                continue;
            }
            let Ok(id) = parts[0].trim().parse::<u16>() else {
                continue;
            };
            if id == 0 {
                continue;
            }
            let username = parts[1].trim();
            if !is_valid_username(username) {
                continue;
            }
            if users.iter().any(|u: &UserRecord| u.id == id || u.username == username) {
                continue;
            }
            let display_name = parts[2].trim();
            if display_name.is_empty() || display_name.len() > 48 {
                continue;
            }
            let Some(role) = Role::parse(parts[3]) else {
                continue;
            };
            let home = parts[4].trim();
            if !is_valid_home(home) {
                continue;
            }
            let password_hash = parts[5].trim();
            let autologin = parts[6].trim() == "1";
            users.push(UserRecord {
                id,
                username: String::from(username),
                display_name: String::from(display_name),
                role,
                home: String::from(home),
                password_hash: String::from(password_hash),
                autologin,
            });
        }
        if !users.is_empty() && !users.iter().any(|u| u.is_admin()) {
            users[0].role = Role::Admin;
        }
        Self { users }
    }

    pub fn find(&self, username: &str) -> Option<&UserRecord> {
        let lower = username.trim().to_ascii_lowercase();
        self.users.iter().find(|u| u.username == lower)
    }

    pub fn find_by_id(&self, id: u16) -> Option<&UserRecord> {
        self.users.iter().find(|u| u.id == id)
    }

    pub fn find_by_id_mut(&mut self, id: u16) -> Option<&mut UserRecord> {
        self.users.iter_mut().find(|u| u.id == id)
    }

    pub fn admin_count(&self) -> usize {
        self.users.iter().filter(|u| u.is_admin()).count()
    }

    /// Whether the login screen should be shown at boot instead of entering directly.
    pub fn should_show_login(&self) -> bool {
        if self.users.len() != 1 {
            return true;
        }
        let u = &self.users[0];
        u.has_password() || !u.autologin
    }

    /// Returns the user to auto-login when `should_show_login()` is false.
    pub fn autologin_user(&self) -> Option<&UserRecord> {
        if self.should_show_login() {
            return None;
        }
        self.users.first()
    }

    /// Verifies `password` against `user.password_hash` in constant time.
    pub fn verify_password(user: &UserRecord, password: &str) -> bool {
        if user.password_hash.is_empty() {
            return password.is_empty();
        }
        verify_pbkdf2_hash(&user.password_hash, password)
    }

    /// Verifies a password and upgrades a legacy work factor after successful authentication.
    /// The caller must supply a fresh cryptographically-random salt.
    pub fn verify_password_and_upgrade(&mut self, user_id: u16, password: &str, new_salt: [u8; SALT_LEN]) -> bool {
        let Some(user) = self.find_by_id(user_id) else { return false; };
        if !Self::verify_password(user, password) { return false; }
        let needs_upgrade = password_hash_iterations(&user.password_hash).is_some_and(|n| n < PBKDF2_ITERATIONS);
        if needs_upgrade {
            if let Some(user) = self.find_by_id_mut(user_id) { user.password_hash = hash_password(password, &new_salt); }
        }
        true
    }

    /// Sets a password with an explicit salt.
    pub fn set_password_with_salt(
        &mut self,
        user_id: u16,
        password: &str,
        salt: [u8; SALT_LEN],
    ) -> Result<(), UserError> {
        if password.is_empty() || password.len() > 128 {
            return Err(UserError::InvalidPassword);
        }
        let Some(u) = self.find_by_id_mut(user_id) else {
            return Err(UserError::NotFound);
        };
        u.password_hash = hash_password(password, &salt);
        u.autologin = false;
        Ok(())
    }

    /// Clears a user's password (passwordless login).
    pub fn clear_password(&mut self, user_id: u16) -> Result<(), UserError> {
        let Some(u) = self.find_by_id_mut(user_id) else {
            return Err(UserError::NotFound);
        };
        u.password_hash.clear();
        Ok(())
    }

    /// Adds a new user with an explicit salt. Returns `(new_id, home_path)`.
    pub fn add_user_with_salt(
        &mut self,
        username: &str,
        display_name: &str,
        role: Role,
        password: Option<&str>,
        salt: [u8; SALT_LEN],
    ) -> Result<u16, UserError> {
        let uname = username.trim().to_ascii_lowercase();
        if !is_valid_username(&uname) {
            return Err(UserError::InvalidUsername);
        }
        let dname = sanitize_field(display_name.trim());
        if dname.is_empty() || dname.len() > 48 {
            return Err(UserError::InvalidDisplayName);
        }
        if self.users.iter().any(|u| u.username == uname) {
            return Err(UserError::DuplicateUsername);
        }
        let pw_hash = match password {
            Some(p) if !p.is_empty() => {
                if p.len() > 128 {
                    return Err(UserError::InvalidPassword);
                }
                hash_password(p, &salt)
            }
            _ => String::new(),
        };
        let next_id = self
            .users
            .iter()
            .map(|u| u.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
            .max(1);
        let home = format!("{USERS_DIR}/{uname}");
        for u in &mut self.users {
            u.autologin = false;
        }
        self.users.push(UserRecord {
            id: next_id,
            username: uname,
            display_name: dname,
            role,
            home,
            password_hash: pw_hash,
            autologin: false,
        });
        Ok(next_id)
    }

    pub fn set_role(&mut self, user_id: u16, role: Role) -> Result<(), UserError> {
        let is_currently_admin = self.find_by_id(user_id).ok_or(UserError::NotFound)?.is_admin();
        if is_currently_admin && role != Role::Admin && self.admin_count() <= 1 {
            return Err(UserError::LastAdmin);
        }
        if let Some(u) = self.find_by_id_mut(user_id) {
            u.role = role;
        }
        Ok(())
    }

    pub fn set_display_name(&mut self, user_id: u16, name: &str) -> Result<(), UserError> {
        let clean = sanitize_field(name.trim());
        if clean.is_empty() || clean.len() > 48 {
            return Err(UserError::InvalidDisplayName);
        }
        let u = self.find_by_id_mut(user_id).ok_or(UserError::NotFound)?;
        u.display_name = clean;
        Ok(())
    }

    pub fn set_autologin(&mut self, user_id: u16, enabled: bool) -> Result<(), UserError> {
        if !self.users.iter().any(|u| u.id == user_id) {
            return Err(UserError::NotFound);
        }
        for u in &mut self.users {
            if u.id == user_id {
                u.autologin = enabled;
            } else if enabled {
                u.autologin = false;
            }
        }
        Ok(())
    }

    pub fn remove_user(&mut self, user_id: u16, active_user_id: u16) -> Result<(), UserError> {
        if user_id == active_user_id {
            return Err(UserError::CannotRemoveActive);
        }
        let idx = self
            .users
            .iter()
            .position(|u| u.id == user_id)
            .ok_or(UserError::NotFound)?;
        if self.users[idx].is_admin() && self.admin_count() <= 1 {
            return Err(UserError::LastAdmin);
        }
        self.users.remove(idx);
        Ok(())
    }
}

pub fn is_valid_username(s: &str) -> bool {
    if s.is_empty() || s.len() > 32 {
        return false;
    }
    if matches!(s, "." | ".." | "root" | "system" | "nobody" | "guest") {
        return false;
    }
    let bytes = s.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

pub fn is_valid_home(s: &str) -> bool {
    let prefix = format!("{USERS_DIR}/");
    s.starts_with(&prefix) && s.len() > prefix.len() && !s.contains("..") && !s.contains('|')
}

fn sanitize_field(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && *c != '|')
        .collect()
}

fn hash_password(password: &str, salt: &[u8; SALT_LEN]) -> String {
    let mut dk = [0u8; HASH_LEN];
    pbkdf2_hmac_sha256(password.as_bytes(), salt, PBKDF2_ITERATIONS, &mut dk);
    let out = format!(
        "pbkdf2-sha256${}${}${}",
        PBKDF2_ITERATIONS,
        hex_encode(salt),
        hex_encode(&dk)
    );
    dk.zeroize();
    out
}

fn password_hash_iterations(stored: &str) -> Option<u32> {
    let mut parts = stored.split('$');
    if parts.next()? != "pbkdf2-sha256" { return None; }
    parts.next()?.parse::<u32>().ok()
}

fn verify_pbkdf2_hash(stored: &str, password: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2-sha256" { return false; }
    let Ok(iters) = parts[1].parse::<u32>() else { return false; };
    if !(1..=1_000_000).contains(&iters) { return false; }
    let Some(salt) = hex_decode(parts[2]) else { return false; };
    let Some(expected) = hex_decode(parts[3]) else { return false; };
    if salt.len() != SALT_LEN || expected.len() != HASH_LEN { return false; }
    let mut dk = [0u8; HASH_LEN];
    pbkdf2_hmac_sha256(password.as_bytes(), &salt, iters, &mut dk);
    let ok = ct::eq_bytes(&dk, &expected).into_bool();
    dk.zeroize();
    ok
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let b = s.as_bytes();
    for pair in b.chunks_exact(2) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_admin_properties() {
        let store = UserStore::default_admin();
        assert_eq!(store.users.len(), 1);
        let u = &store.users[0];
        assert_eq!(u.id, 1);
        assert_eq!(u.username, "admin");
        assert_eq!(u.role, Role::Admin);
        assert_eq!(u.home, "/Data/Users/admin");
        assert!(!store.should_show_login());
        assert!(UserStore::verify_password(u, ""));
    }

    #[test]
    fn password_hash_and_constant_time_verify() {
        let mut store = UserStore::default_admin();
        let salt = [0x42u8; SALT_LEN];
        store.set_password_with_salt(1, "S3cureMaxOS!", salt).unwrap();
        let u = store.find("admin").unwrap();
        assert!(u.has_password());
        assert!(!u.autologin);
        assert!(store.should_show_login());
        assert!(UserStore::verify_password(u, "S3cureMaxOS!"));
        assert!(!UserStore::verify_password(u, "wrong"));
        assert!(!UserStore::verify_password(u, ""));
    }

    #[test]
    fn legacy_hash_upgrades_only_after_correct_password() {
        let mut store = UserStore::default_admin();
        let salt = [0x11u8; SALT_LEN];
        let mut dk = [0u8; HASH_LEN];
        pbkdf2_hmac_sha256(b"legacy-pass", &salt, 10_000, &mut dk);
        store.find_by_id_mut(1).unwrap().password_hash =
            format!("pbkdf2-sha256$10000${}${}", hex_encode(&salt), hex_encode(&dk));
        dk.zeroize();
        assert!(!store.verify_password_and_upgrade(1, "wrong", [0x22; SALT_LEN]));
        assert_eq!(password_hash_iterations(&store.find_by_id(1).unwrap().password_hash), Some(10_000));
        assert!(store.verify_password_and_upgrade(1, "legacy-pass", [0x22; SALT_LEN]));
        assert_eq!(password_hash_iterations(&store.find_by_id(1).unwrap().password_hash), Some(PBKDF2_ITERATIONS));
        assert!(UserStore::verify_password(store.find_by_id(1).unwrap(), "legacy-pass"));
    }

    #[test]
    fn serialize_and_parse_roundtrip() {
        let mut store = UserStore::default_admin();
        store.set_password_with_salt(1, "alpha", [1u8; SALT_LEN]).unwrap();
        let id2 = store
            .add_user_with_salt("maria", "María", Role::Standard, Some("beta"), [2u8; SALT_LEN])
            .unwrap();
        assert_eq!(id2, 2);

        let text = store.serialize();
        let parsed = UserStore::parse(&text);
        assert_eq!(parsed, store);
        assert!(UserStore::verify_password(parsed.find("maria").unwrap(), "beta"));
        assert_eq!(parsed.find("maria").unwrap().allowed_caps(), caps::STANDARD_USER);
    }

    #[test]
    fn safety_rules_on_remove_and_demote() {
        let mut store = UserStore::default_admin();
        assert_eq!(store.remove_user(1, 2), Err(UserError::LastAdmin));
        assert_eq!(store.set_role(1, Role::Standard), Err(UserError::LastAdmin));

        let id2 = store
            .add_user_with_salt("carlos", "Carlos", Role::Standard, None, [0u8; SALT_LEN])
            .unwrap();
        assert_eq!(store.remove_user(id2, id2), Err(UserError::CannotRemoveActive));
        assert_eq!(store.remove_user(id2, 1), Ok(()));
    }

    #[test]
    fn username_validation_rejects_unsafe_names() {
        assert!(is_valid_username("admin"));
        assert!(is_valid_username("max_93"));
        assert!(!is_valid_username(""));
        assert!(!is_valid_username("root"));
        assert!(!is_valid_username("guest"));
        assert!(!is_valid_username("../etc"));
        assert!(!is_valid_username("Max"));
        assert!(!is_valid_username("-bad"));
    }
}
);
    if parts.next()? != "pbkdf2-sha256" { return None; }
    parts.next()?.parse::<u32>().ok()
}

fn verify_pbkdf2_hash(stored: &str, password: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2-sha256" {
        return false;
    }
    let Ok(iters) = parts[1].parse::<u32>() else {
        return false;
    };
    if !(1..=1_000_000).contains(&iters) {
        return false;
    }
    let Some(salt) = hex_decode(parts[2]) else {
        return false;
    };
    let Some(expected) = hex_decode(parts[3]) else {
        return false;
    };
    if salt.is_empty() || expected.len() != HASH_LEN {
        return false;
    }
    let mut dk = [0u8; HASH_LEN];
    pbkdf2_hmac_sha256(password.as_bytes(), &salt, iters, &mut dk);
    let ok = ct::eq_bytes(&dk, &expected).into_bool();
    dk.zeroize();
    ok
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let b = s.as_bytes();
    for pair in b.chunks_exact(2) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_admin_properties() {
        let store = UserStore::default_admin();
        assert_eq!(store.users.len(), 1);
        let u = &store.users[0];
        assert_eq!(u.id, 1);
        assert_eq!(u.username, "admin");
        assert_eq!(u.role, Role::Admin);
        assert_eq!(u.home, "/Data/Users/admin");
        assert!(!store.should_show_login());
        assert!(UserStore::verify_password(u, ""));
    }

    #[test]
    fn password_hash_and_constant_time_verify() {
        let mut store = UserStore::default_admin();
        let salt = [0x42u8; SALT_LEN];
        store.set_password_with_salt(1, "S3cureMaxOS!", salt).unwrap();
        let u = store.find("admin").unwrap();
        assert!(u.has_password());
        assert!(!u.autologin);
        assert!(store.should_show_login());
        assert!(UserStore::verify_password(u, "S3cureMaxOS!"));
        assert!(!UserStore::verify_password(u, "wrong"));
        assert!(!UserStore::verify_password(u, ""));
    }

    #[test]
    fn serialize_and_parse_roundtrip() {
        let mut store = UserStore::default_admin();
        store.set_password_with_salt(1, "alpha", [1u8; SALT_LEN]).unwrap();
        let id2 = store
            .add_user_with_salt("maria", "María", Role::Standard, Some("beta"), [2u8; SALT_LEN])
            .unwrap();
        assert_eq!(id2, 2);

        let text = store.serialize();
        let parsed = UserStore::parse(&text);
        assert_eq!(parsed, store);
        assert!(UserStore::verify_password(parsed.find("maria").unwrap(), "beta"));
        assert_eq!(parsed.find("maria").unwrap().allowed_caps(), caps::STANDARD_USER);
    }

    #[test]
    fn safety_rules_on_remove_and_demote() {
        let mut store = UserStore::default_admin();
        assert_eq!(store.remove_user(1, 2), Err(UserError::LastAdmin));
        assert_eq!(store.set_role(1, Role::Standard), Err(UserError::LastAdmin));

        let id2 = store
            .add_user_with_salt("carlos", "Carlos", Role::Standard, None, [0u8; SALT_LEN])
            .unwrap();
        assert_eq!(store.remove_user(id2, id2), Err(UserError::CannotRemoveActive));
        assert_eq!(store.remove_user(id2, 1), Ok(()));
    }

    #[test]
    fn username_validation_rejects_unsafe_names() {
        assert!(is_valid_username("admin"));
        assert!(is_valid_username("max_93"));
        assert!(!is_valid_username(""));
        assert!(!is_valid_username("root"));
        assert!(!is_valid_username("guest"));
        assert!(!is_valid_username("../etc"));
        assert!(!is_valid_username("Max"));
        assert!(!is_valid_username("-bad"));
    }
}
