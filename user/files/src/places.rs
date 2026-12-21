//! The sidebar: favourite folders in the home folder and the locations (volumes) of the
//! system, plus the home folder layout created on first use.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use files_core::path::join;
use maxos_i18n::tr;
use maxos_rt::fs;
use maxos_ui::{Icon, ListModel, Row, Tone};

/// Where the user's files live (on the persistent disk).
pub fn home() -> String { maxos_rt::env::home() }

/// The virtual «This PC» location (B3/V3b): not a path, the drive cards.
pub const THIS_PC: &str = "this-pc:";
/// User trash folder.
pub fn trash_dir() -> String { maxos_rt::env::trash_dir() }

/// Folders created in a new home folder (and shown as favourites).
pub const STANDARD: [(&str, Icon); 5] = [
    ("Desktop", Icon::Folder),
    ("Documents", Icon::FileText),
    ("Downloads", Icon::Download),
    ("Pictures", Icon::Image),
    ("Music", Icon::Volume),
];

/// Creates `/data/home` and its standard folders if the data disk is there and they are
/// missing. Returns whether the home folder exists afterwards.
pub fn ensure_home() -> bool {
    let home_dir = home();
    if fs::metadata(&home_dir).is_ok_and(|m| m.is_dir()) {
        return true;
    }
    if !fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir() && !m.read_only()) {
        return false;
    }
    if fs::create_dir_all(&home_dir).is_err() {
        return false;
    }
    for (name, _) in STANDARD {
        let _ = fs::create_dir(&join(&home_dir, name));
    }
    maxos_rt::println!("files: created the home folder {}", home_dir);
    true
}

const DRIVE_NAMES_PATH: &str = maxos_rt::abi::paths::DRIVE_NAMES_CONF;

/// Reads custom user-assigned drive names (`dev=name`) from `/data/etc/drive_names.conf`.
pub fn load_drive_names() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(bytes) = fs::read(DRIVE_NAMES_PATH) else {
        return map;
    };
    let Ok(text) = core::str::from_utf8(&bytes) else {
        return map;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if !k.is_empty() && !v.is_empty() {
                map.insert(String::from(k), String::from(v));
            }
        }
    }
    map
}

/// Saves (or clears, when `name` is empty) a custom drive name in `/data/etc/drive_names.conf`.
pub fn save_drive_name(dev: &str, name: &str) -> bool {
    let mut map = load_drive_names();
    let trimmed = name.trim();
    if trimmed.is_empty() {
        map.remove(dev);
    } else {
        map.insert(String::from(dev), String::from(trimmed));
    }
    let _ = fs::create_dir_all(maxos_rt::abi::paths::USER_CONFIG_DIR);
    let mut out = String::new();
    for (k, v) in &map {
        out.push_str(k);
        out.push('=');
        out.push_str(v);
        out.push('\n');
    }
    fs::write(DRIVE_NAMES_PATH, out.as_bytes()).is_ok()
}

pub struct Place {
    pub name: String,
    pub icon: Icon,
    pub path: String,
    pub dev: String,
    pub available: bool,
}

/// A sidebar section.
pub struct Places(pub Vec<Place>);

impl Places {
    pub fn favourites(home: bool) -> Places {
        let home_dir = self::home();
        let mut v = Vec::new();
        v.push(Place {
            name: String::from(tr("Home")),
            icon: Icon::Home,
            path: home_dir.clone(),
            dev: String::new(),
            available: home,
        });
        for (name, icon) in STANDARD {
            v.push(Place {
                name: String::from(name),
                icon,
                path: join(&home_dir, name),
                dev: String::new(),
                available: home && fs::exists(&join(&home_dir, name)),
            });
        }
        v.push(Place {
            name: String::from(tr("Trash")),
            icon: Icon::Trash,
            path: trash_dir(),
            dev: String::new(),
            available: home,
        });
        Places(v)
    }

    /// «This PC», the root of the drives tree (B3/V3c). One row; the fold arrow is a button
    /// beside it (see `view::locations`).
    pub fn this_pc() -> Places {
        let mut v = Vec::new();
        v.push(Place {
            name: String::from(tr("This PC")),
            icon: Icon::Grid,
            path: String::from(THIS_PC),
            dev: String::new(),
            available: true,
        });
        Places(v)
    }

    /// The disks the kernel found (hidden partitions left out), shown under «This PC». A disk
    /// that cannot be opened has an empty path and is shown dimmed.
    pub fn disks(data: bool) -> Places {
        let mut v: Vec<Place> = Vec::new();
        let mut devs: Vec<String> = Vec::new();
        let aliases = load_drive_names();
        // The system drive (`/data`) always comes first, then the rest in the kernel's order.
        let mut list = fs::volumes().unwrap_or_default();
        list.sort_by_key(|d| (d.flags & maxos_abi::VolumeInfo::FLAG_DATA) == 0);
        for d in list {
            if d.hidden() {
                continue;
            }
            let is_data = d.flags & maxos_abi::VolumeInfo::FLAG_DATA != 0;
            let open = d.state == 0 && (!is_data || data);
            let name = if let Some(alias) = aliases.get(d.dev_name()) {
                alias.clone()
            } else {
                match (d.label_text(), d.model_text()) {
                    ("", "") if is_data => String::from(tr("Data disk")),
                    ("", "") => String::from(d.dev_name()),
                    ("", model) => String::from(model),
                    (label, _) => String::from(label),
                }
            };
            let path = if open {
                if is_data {
                    String::from(maxos_rt::abi::paths::DATA_DIR)
                } else if maxos_rt::abi::paths::STORAGE_DIR == "/" {
                    format!("/{}", d.dev_name())
                } else {
                    format!("{}/{}", maxos_rt::abi::paths::STORAGE_DIR, d.dev_name())
                }
            } else {
                String::new()
            };
            v.push(Place {
                name,
                // `policy` 2 is protected.
                icon: if d.policy == 2 { Icon::Lock } else { Icon::Memory },
                path,
                dev: String::from(d.dev_name()),
                available: open,
            });
            devs.push(String::from(d.dev_name()));
        }
        // Two disks with the same name: tell them apart by device.
        let names: Vec<String> = v.iter().map(|p| p.name.clone()).collect();
        for (p, dev) in v.iter_mut().zip(&devs) {
            if names.iter().filter(|n| **n == p.name).count() > 1 {
                p.name = format!("{} ({})", p.name, dev);
            }
        }
        // The list could not be read: keep the data disk reachable.
        if v.is_empty() {
            v.push(Place {
                name: String::from(tr("Data disk")),
                icon: Icon::Memory,
                path: String::from(maxos_rt::abi::paths::DATA_DIR),
                dev: String::new(),
                available: data,
            });
        }
        Places(v)
    }

    /// The fixed system places (their own sidebar section).
    pub fn system() -> Places {
        let mut v = Vec::new();
        v.push(Place {
            name: String::from(tr("System")),
            icon: Icon::Cpu,
            path: String::from(maxos_rt::abi::paths::SYSTEM_DIR),
            dev: String::new(),
            available: true,
        });
        v.push(Place {
            name: String::from(tr("Programs")),
            icon: Icon::Terminal,
            path: String::from(maxos_rt::abi::paths::APPS_DIR),
            dev: String::new(),
            available: true,
        });
        Places(v)
    }

    pub fn index_of(&self, path: &str) -> Option<usize> {
        self.0.iter().position(|p| p.path == path)
    }
}

/// What the sidebar shows for a place. The standard folders keep their English names on the
/// disk (they are paths); only the label is translated.
pub fn label(name: &str) -> &str {
    match name {
        "Desktop" => tr("Desktop"),
        "Documents" => tr("Documents"),
        "Downloads" => tr("Downloads"),
        "Pictures" => tr("Pictures"),
        "Music" => tr("Music"),
        n => n,
    }
}

impl ListModel for Places {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn row<'a>(&'a self, index: usize, row: &mut Row<'a>) {
        let p = &self.0[index];
        let tone = if p.available { Tone::Normal } else { Tone::Dim };
        row.icon(p.icon, Tone::Dim).cell_tone(label(&p.name), tone);
    }
}
