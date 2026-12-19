//! Canonical filesystem paths for MaxOS.
//!
//! Phase 1: centralise every hardcoded system path here while keeping the current layout
//! (`/bin`, `/etc`, `/fonts`, `/data`) intact so nothing breaks during migration.
//!
//! Target MaxOS layout (Phase 3):
//! - `/MaxOS/`   -> system base (read-only image: `Config/`, `Fonts/`)
//! - `/Apps/`    -> system and user applications (currently `/bin`)
//! - `/Users/`   -> user home folders (`/Users/Max/{Desktop,Documents,Downloads,Pictures}`)
//! - `/Config/`  -> persistent system & user configuration (currently `/data/etc`)
//! - `/Storage/` -> extra disks, partitions and USB drives (currently `/<dev>`)

/// Root of the read-only system image.
pub const SYSTEM_DIR: &str = "/";

/// Applications directory (Phase 3: `"/Apps"`).
pub const APPS_DIR: &str = "/bin";

/// Read-only factory configuration directory (Phase 3: `"/MaxOS/Config"`).
pub const SYSTEM_CONFIG_DIR: &str = "/etc";

/// System fonts directory (Phase 3: `"/MaxOS/Fonts"`).
pub const FONTS_DIR: &str = "/fonts";

/// Persistent read-write data volume mount point (Phase 3: `"/Data"` or `"/Users"` + `"/Config"`).
pub const DATA_DIR: &str = "/data";

/// Persistent writable configuration directory (Phase 3: `"/Config"`).
pub const USER_CONFIG_DIR: &str = "/data/etc";

/// Parent directory for extra mounted disks and USB drives (Phase 3: `"/Storage"`).
pub const STORAGE_DIR: &str = "/Storage";

/// User profiles root (Phase 2/3: `"/Users"`).
pub const USERS_DIR: &str = "/data/Users";
/// Default single-user home directory (Phase 2/3: `"/Users/Max"`).
pub const DEFAULT_USER_HOME: &str = "/data/Users/Max";
/// Temporary files directory.
pub const TMP_DIR: &str = "/data/tmp";

// ---- Core system binaries --------------------------------------------------------------------

pub const BIN_INIT: &str = "/bin/init";
pub const BIN_GFXDEMO: &str = "/bin/gfxdemo";
pub const BIN_COMPOSITOR: &str = "/bin/compositor";
pub const BIN_SSHD: &str = "/bin/sshd";
pub const BIN_TESTS: &str = "/bin/tests";
pub const BIN_SHELL: &str = "/bin/sh";
pub const BIN_TERMINAL: &str = "/bin/terminal";
pub const BIN_FILES: &str = "/bin/files";
pub const BIN_SETTINGS: &str = "/bin/settings";
pub const BIN_EDITOR: &str = "/bin/editor";
pub const BIN_AGENT: &str = "/bin/agent";
pub const BIN_ABOUT: &str = "/bin/about";

// ---- Configuration files ---------------------------------------------------------------------

pub const APPS_CONF: &str = "/etc/apps.conf";
pub const HOSTS_CONF: &str = "/etc/hosts";
pub const SSL_ROOTS: &str = "/etc/ssl/roots.bin";

pub const DESKTOP_CONF: &str = "/data/etc/desktop.conf";
pub const NET_CONF: &str = "/data/etc/net.conf";
pub const SSHD_CONF: &str = "/data/etc/sshd.conf";
pub const DRIVE_NAMES_CONF: &str = "/data/etc/drive_names.conf";
pub const AGENT_CONF: &str = "/data/etc/agent.conf";
pub const USER_SSL_CERTS_DIR: &str = "/data/etc/ssl/certs";
pub const AGENT_SESSIONS_DIR: &str = "/data/agent/sessions";

pub const SSH_DIR: &str = "/data/etc/ssh";
pub const SSH_AUTHORIZED_KEYS: &str = "/data/etc/ssh/authorized_keys";
pub const SSH_HOST_KEY: &str = "/data/etc/ssh/host_ed25519_key";
pub const SSH_HOST_KEY_PUB: &str = "/data/etc/ssh/host_ed25519_key.pub";

// ---- Fonts -----------------------------------------------------------------------------------

pub const FONT_UI: &str = "/fonts/Lato-Regular.ttf";
pub const FONT_UI_LIGHT: &str = "/fonts/Lato-Light.ttf";
pub const FONT_MONO: &str = "/fonts/SourceCodePro-Regular.ttf";
pub const FONT_MONO_BOLD: &str = "/fonts/SourceCodePro-Bold.ttf";
