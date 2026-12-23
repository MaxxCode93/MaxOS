//! OS-level persistence and CSPRNG wrappers for [`maxos_users`].

use alloc::format;

pub use maxos_users::{
    PBKDF2_ITERATIONS, Role, SALT_LEN, UserError, UserRecord, UserStore, is_valid_home,
    is_valid_username,
};
use maxos_rt::abi::paths::{DATA_DIR, USER_CONFIG_DIR, USERS_CONF};
use maxos_rt::{fs, random};

/// Loads `/Data/Config/users.conf` or initializes it with the default `admin` account.
/// Never fails on missing/read-only `/Data`: returns the default store in memory.
pub fn load_or_init() -> UserStore {
    if let Ok(bytes) = fs::read(USERS_CONF)
        && let Ok(text) = core::str::from_utf8(&bytes)
    {
        let store = UserStore::parse(text);
        if !store.users.is_empty() {
            return store;
        }
    }
    let store = UserStore::default_admin();
    if let Some(u) = store.users.first() {
        let _ = ensure_home_dirs(&u.home);
    }
    let _ = save(&store);
    store
}

/// Atomically writes `/Data/Config/users.conf` (via temp file + rename).
pub fn save(store: &UserStore) -> Result<(), UserError> {
    if fs::metadata(DATA_DIR).is_err() {
        return Err(UserError::Io);
    }
    fs::create_dir_all(USER_CONFIG_DIR).map_err(|_| UserError::Io)?;
    let tmp = format!("{USER_CONFIG_DIR}/.users.conf.tmp");
    let data = store.serialize();
    fs::write(&tmp, data.as_bytes()).map_err(|_| UserError::Io)?;
    fs::rename(&tmp, USERS_CONF).map_err(|_| UserError::Io)?;
    Ok(())
}

/// Sets a password using kernel CSPRNG for the 16-byte salt.
pub fn set_password(store: &mut UserStore, user_id: u16, password: &str) -> Result<(), UserError> {
    let mut salt = [0u8; SALT_LEN];
    random::fill(&mut salt).map_err(|_| UserError::NoEntropy)?;
    store.set_password_with_salt(user_id, password, salt)
}

/// Adds a new user account, creating its home directory structure when `/Data` is writable.
pub fn add_user(
    store: &mut UserStore,
    username: &str,
    display_name: &str,
    role: Role,
    password: Option<&str>,
) -> Result<u16, UserError> {
    let mut salt = [0u8; SALT_LEN];
    if password.is_some_and(|p| !p.is_empty()) {
        random::fill(&mut salt).map_err(|_| UserError::NoEntropy)?;
    }
    let id = store.add_user_with_salt(username, display_name, role, password, salt)?;
    if let Some(u) = store.find_by_id(id) {
        let _ = ensure_home_dirs(&u.home);
    }
    Ok(id)
}

/// Ensures standard user subdirectories exist inside `home`.
pub fn ensure_home_dirs(home: &str) -> maxos_rt::Result<()> {
    if !is_valid_home(home) {
        return Err(maxos_rt::Error::INVALID);
    }
    fs::create_dir_all(home)?;
    for sub in ["Desktop", "Documents", "Downloads", "Pictures", "Music", ".Trash"] {
        let _ = fs::create_dir_all(&format!("{home}/{sub}"));
    }
    Ok(())
}

/// Verifies a login and transparently upgrades legacy password hashes.
/// A fresh CSPRNG salt is generated for every successful verification attempt.
pub fn verify_password(store: &mut UserStore, user_id: u16, password: &str) -> bool {
    let mut salt = [0u8; SALT_LEN];
    if random::fill(&mut salt).is_err() {
        return store.find_by_id(user_id)
            .is_some_and(|user| UserStore::verify_password(user, password));
    }
    let ok = store.verify_password_and_upgrade(user_id, password, salt);
    if ok {
        let _ = save(store);
    }
    ok
}
