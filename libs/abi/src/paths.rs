//! Canonical filesystem paths for MaxOS.
//!
//! Layout:
//! - `/MaxOS/`   -> system base (read-only image: `Config/`, `Fonts/`)
//! - `/Apps/`    -> system and user applications
//! - `/Data/`    -> persistent read-write disk (`Users/admin/`, `Config/`, `Temp/`)
//! - `/Storage/` -> extra disks, partitions and USB drives

/// System folder inside the read-only image (`Config/`, `Fonts/`).
pub const SYSTEM_DIR: &str = "/MaxOS";

/// Applications directory.
pub const APPS_DIR: &str = "/Apps";

/// Read-only factory configuration directory.
pub const SYSTEM_CONFIG_DIR: &str = "/MaxOS/Config";

/// System fonts directory.
pub const FONTS_DIR: &str = "/MaxOS/Fonts";

/// Bundled sample images directory (read-only system image).
pub const SAMPLES_DIR: &str = "/MaxOS/Samples";

/// Persistent read-write data volume mount point.
pub const DATA_DIR: &str = "/Data";

/// Persistent writable configuration directory.
pub const USER_CONFIG_DIR: &str = "/Data/Config";

/// Parent directory for extra mounted disks and USB drives.
pub const STORAGE_DIR: &str = "/Storage";

/// User profiles root.
pub const USERS_DIR: &str = "/Data/Users";
/// Default single-user home directory.
pub const DEFAULT_USER_HOME: &str = "/Data/Users/admin";
/// User trash directory inside `DEFAULT_USER_HOME`.
pub const TRASH_DIR: &str = "/Data/Users/admin/.Trash";
/// Temporary files directory.
pub const TMP_DIR: &str = "/Data/Temp";

// ---- Core system binaries --------------------------------------------------------------------

pub const BIN_INIT: &str = "/Apps/init";
pub const BIN_GFXDEMO: &str = "/Apps/gfxdemo";
pub const BIN_COMPOSITOR: &str = "/Apps/compositor";
pub const BIN_SSHD: &str = "/Apps/sshd";
pub const BIN_TESTS: &str = "/Apps/tests";
pub const BIN_SHELL: &str = "/Apps/sh";
pub const BIN_TERMINAL: &str = "/Apps/terminal";
pub const BIN_FILES: &str = "/Apps/files";
pub const BIN_SETTINGS: &str = "/Apps/settings";
pub const BIN_EDITOR: &str = "/Apps/editor";
pub const BIN_PRISMA: &str = "/Apps/prisma";
pub const BIN_AGENT: &str = "/Apps/agent";
pub const BIN_ABOUT: &str = "/Apps/about";

// ---- Configuration files ---------------------------------------------------------------------

pub const APPS_CONF: &str = "/MaxOS/Config/apps.conf";
pub const HOSTS_CONF: &str = "/MaxOS/Config/hosts";
pub const SSL_ROOTS: &str = "/MaxOS/Config/ssl/roots.bin";

pub const DESKTOP_CONF: &str = "/Data/Config/desktop.conf";
pub const USERS_CONF: &str = "/Data/Config/users.conf";
/// Per-user personalization preferences (theme, wallpaper, accent, desktop icons, taskbar).
pub const USER_PERSONALIZATION_CONF: &str = "/Data/Users/admin/.personalization.conf";
pub const NET_CONF: &str = "/Data/Config/net.conf";
pub const SSHD_CONF: &str = "/Data/Config/sshd.conf";
pub const DRIVE_NAMES_CONF: &str = "/Data/Config/drive_names.conf";
pub const AGENT_CONF: &str = "/Data/Config/agent.conf";
pub const USER_SSL_CERTS_DIR: &str = "/Data/Config/ssl/certs";
pub const AGENT_SESSIONS_DIR: &str = "/Data/Agent/Sessions";

pub const SSH_DIR: &str = "/Data/Config/ssh";
pub const SSH_AUTHORIZED_KEYS: &str = "/Data/Config/ssh/authorized_keys";
pub const SSH_HOST_KEY: &str = "/Data/Config/ssh/host_ed25519_key";
pub const SSH_HOST_KEY_PUB: &str = "/Data/Config/ssh/host_ed25519_key.pub";

// ---- Fonts -----------------------------------------------------------------------------------

pub const FONT_UI: &str = "/MaxOS/Fonts/Lato-Regular.ttf";
pub const FONT_UI_LIGHT: &str = "/MaxOS/Fonts/Lato-Light.ttf";
pub const FONT_MONO: &str = "/MaxOS/Fonts/SourceCodePro-Regular.ttf";
pub const FONT_MONO_BOLD: &str = "/MaxOS/Fonts/SourceCodePro-Bold.ttf";
