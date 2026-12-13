//! The sidebar: favourite folders in the home folder and the locations (volumes) of the
//! system, plus the home folder layout created on first use.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use files_core::path::join;
use vibe_i18n::tr;
use vibe_rt::fs;
use vibe_ui::{Icon, ListModel, Row, Tone};

/// Where the user's files live (on the persistent disk).
pub const HOME: &str = "/data/home";

/// The virtual «This PC» location (B3/V3b): not a path, the drive cards.
pub const THIS_PC: &str = "this-pc:";

/// Folders created in a new home folder (and shown as favourites).
pub const STANDARD: [(&str, Icon); 4] = [
    ("Documents", Icon::FileText),
    ("Downloads", Icon::Download),
    ("Pictures", Icon::Image),
    ("Music", Icon::Volume),
];

/// Creates `/data/home` and its standard folders if the data disk is there and they are
/// missing. Returns whether the home folder exists afterwards.
pub fn ensure_home() -> bool {
    if fs::metadata(HOME).is_ok_and(|m| m.is_dir()) {
        return true;
    }
    if !fs::metadata("/data").is_ok_and(|m| m.is_dir() && !m.read_only()) {
        return false;
    }
    if fs::create_dir_all(HOME).is_err() {
        return false;
    }
    for (name, _) in STANDARD {
        let _ = fs::create_dir(&join(HOME, name));
    }
    vibe_rt::println!("files: created the home folder {}", HOME);
    true
}

pub struct Place {
    pub name: String,
    pub icon: Icon,
    pub path: String,
    pub available: bool,
}

/// A sidebar section.
pub struct Places(pub Vec<Place>);

impl Places {
    pub fn favourites(home: bool) -> Places {
        let mut v = Vec::new();
        v.push(Place {
            name: String::from(tr("Home")),
            icon: Icon::Home,
            path: String::from(HOME),
            available: home,
        });
        for (name, icon) in STANDARD {
            v.push(Place {
                name: String::from(name),
                icon,
                path: join(HOME, name),
                available: home && fs::exists(&join(HOME, name)),
            });
        }
        Places(v)
    }

    /// The disks the kernel found (hidden partitions left out), then the fixed places. A disk
    /// that cannot be opened has an empty path and is shown dimmed.
    pub fn locations(data: bool) -> Places {
        let mut v: Vec<Place> = Vec::new();
        let mut devs: Vec<String> = Vec::new();
        for d in fs::volumes().unwrap_or_default() {
            if d.hidden() {
                continue;
            }
            // `state` 0 is mounted; today the only mounted disk is `/data`.
            let open = data && d.state == 0;
            let name = match (d.label_text(), d.model_text()) {
                ("", "") if open => String::from(tr("Data disk")),
                ("", "") => String::from(d.dev_name()),
                ("", model) => String::from(model),
                (label, _) => String::from(label),
            };
            v.push(Place {
                name,
                icon: Icon::Memory,
                path: String::from(if open { "/data" } else { "" }),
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
        if !v.iter().any(|p| p.path == "/data") {
            v.insert(
                0,
                Place {
                    name: String::from(tr("Data disk")),
                    icon: Icon::Memory,
                    path: String::from("/data"),
                    available: data,
                },
            );
        }
        v.insert(
            0,
            Place {
                name: String::from(tr("This PC")),
                icon: Icon::Grid,
                path: String::from(THIS_PC),
                available: true,
            },
        );
        v.push(Place {
            name: String::from(tr("System")),
            icon: Icon::Cpu,
            path: String::from("/"),
            available: true,
        });
        v.push(Place {
            name: String::from(tr("Programs")),
            icon: Icon::Terminal,
            path: String::from("/bin"),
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
