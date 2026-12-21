//! Shared user trash (`/Data/Users/Max/.Trash`) operations for desktop and Files.

use alloc::format;
use alloc::string::String;

use maxos_rt::abi::paths::DATA_DIR;
use maxos_rt::env;
use maxos_rt::{Error, fs};

fn meta_dir() -> String {
    format!("{}/.meta", env::trash_dir())
}

fn meta_path(id: &str) -> String {
    format!("{}/.meta/{id}.info", env::trash_dir())
}

/// True if `path` is inside the Trash directory itself.
pub fn is_in_trash(path: &str) -> bool {
    let t = env::trash_dir();
    path == t || (path.starts_with(&t) && path.as_bytes().get(t.len()) == Some(&b'/'))
}

/// True if `path` lives on `/Data` and can be moved to the Trash rather than deleted immediately.
pub fn is_trashable(path: &str) -> bool {
    let data_prefix = format!("{DATA_DIR}/");
    path.starts_with(&data_prefix) && !is_in_trash(path) && path != env::home()
}

fn is_internal_meta(name: &str) -> bool {
    name == ".meta" || name == "." || name == ".."
}

/// Number of user items currently in the Trash (ignoring `.meta`).
pub fn count() -> usize {
    let Ok(rd) = fs::read_dir(&env::trash_dir()) else {
        return 0;
    };
    rd.flatten().filter(|e| !is_internal_meta(&e.name)).count()
}

fn split_name(name: &str) -> (&str, &str) {
    if name.starts_with('.') {
        return (name, "");
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

fn unique_path_in(dir: &str, name: &str) -> String {
    let first = format!("{dir}/{name}");
    if fs::metadata(&first).is_err() {
        return first;
    }
    let (stem, ext) = split_name(name);
    for n in 2..1000 {
        let cand = format!("{dir}/{stem} ({n}){ext}");
        if fs::metadata(&cand).is_err() {
            return cand;
        }
    }
    format!("{dir}/{name}_old")
}

/// Moves `path` into `/Data/Users/Max/.Trash` and records its original path in `.meta`.
pub fn move_to_trash(path: &str) -> Result<String, Error> {
    if !is_trashable(path) {
        return Err(Error::INVALID);
    }
    let t = env::trash_dir();
    fs::create_dir_all(&t)?;
    fs::create_dir_all(&meta_dir())?;
    let name = path.rsplit('/').next().unwrap_or("item");
    let dst = unique_path_in(&t, name);
    let id = dst.rsplit('/').next().unwrap_or(name);
    fs::rename(path, &dst)?;
    let info = format!("origin={path}\nname={name}\n");
    if let Err(e) = fs::write(&meta_path(id), info.as_bytes()) {
        let _ = fs::rename(&dst, path);
        return Err(e);
    }
    Ok(String::from(id))
}

/// Original path recorded for trashed entry `id`, if available.
pub fn origin_of(id: &str) -> Option<String> {
    let txt = fs::read_to_string(&meta_path(id)).ok()?;
    for line in txt.lines() {
        if let Some(v) = line.strip_prefix("origin=") {
            let v = v.trim();
            if !v.is_empty() {
                return Some(String::from(v));
            }
        }
    }
    None
}

/// Restores trashed entry `id` back to its original location (or `DEFAULT_USER_HOME`).
pub fn restore(id: &str) -> Result<String, Error> {
    let src = format!("{}/{id}", env::trash_dir());
    let home_owned = env::home();
    let origin = origin_of(id).unwrap_or_else(|| format!("{home_owned}/{id}"));
    let parent = match origin.rfind('/') {
        Some(i) if i > 0 => &origin[..i],
        _ => &home_owned,
    };
    let name = origin.rsplit('/').next().unwrap_or(id);
    fs::create_dir_all(parent)?;
    let dst = unique_path_in(parent, name);
    fs::rename(&src, &dst)?;
    let _ = fs::remove_file(&meta_path(id));
    Ok(dst)
}

/// Permanently deletes one entry `id` from the Trash and removes its metadata.
pub fn delete_permanently(id: &str) -> Result<(), Error> {
    let src = format!("{}/{id}", env::trash_dir());
    let meta = fs::metadata(&src)?;
    if meta.is_dir() {
        fs::remove_dir_all(&src)?;
    } else {
        fs::remove_file(&src)?;
    }
    let _ = fs::remove_file(&meta_path(id));
    Ok(())
}

/// Permanently deletes every item inside the Trash.
pub fn empty() -> Result<(), Error> {
    let Ok(rd) = fs::read_dir(&env::trash_dir()) else {
        return Ok(());
    };
    for e in rd.flatten() {
        if is_internal_meta(&e.name) {
            continue;
        }
        delete_permanently(&e.name)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_meta_excludes_only_meta_and_dots() {
        assert!(is_internal_meta(".meta"));
        assert!(is_internal_meta("."));
        assert!(is_internal_meta(".."));
        assert!(!is_internal_meta(".hidden"));
        assert!(!is_internal_meta(".gitignore"));
        assert!(!is_internal_meta("notes.txt"));
    }

    #[test]
    fn split_name_preserves_dotfiles() {
        assert_eq!(split_name(".hidden"), (".hidden", ""));
        assert_eq!(split_name("photo.png"), ("photo", ".png"));
        assert_eq!(split_name("readme"), ("readme", ""));
    }
}
