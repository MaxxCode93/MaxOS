//! Error codes as sentences people can act on.

use alloc::format;
use alloc::string::String;

use maxos_i18n::{tr, tr_fmt};
use maxos_rt::error::Error;

/// Why something failed, for the errors people can act on (`None` for the rest).
fn known(e: Error) -> Option<&'static str> {
    Some(match e {
        Error::NOT_FOUND => tr("it no longer exists."),
        Error::ALREADY_EXISTS => tr("an item with that name already exists."),
        Error::READ_ONLY => tr("this location is read-only."),
        Error::NO_SPACE => tr("there isn\u{2019}t enough free space on the disk."),
        Error::NOT_EMPTY => tr("the folder is not empty."),
        Error::NAME_TOO_LONG => tr("the name is too long (255 bytes at most)."),
        Error::INVALID => tr("the name is not valid."),
        Error::NOT_DIR => tr("it is not a folder."),
        Error::IS_DIR => tr("it is a folder."),
        Error::ACCESS => tr("permission was denied."),
        Error::NO_MEMORY => tr("the system is out of memory."),
        Error::IO => tr("the disk reported an error."),
        Error::BAD_ELF => tr("it is not a program MaxOS can run."),
        Error::CROSS_DEVICE => tr("it is on another disk."),
        Error::LIMIT => tr("a system limit was reached."),
        _ => return None,
    })
}

/// Why something failed, as the second half of a sentence.
pub fn reason(e: Error) -> String {
    match known(e) {
        Some(s) => String::from(s),
        None => tr_fmt("of an unexpected error ({0}).", &[format!("{}", e.name()).as_str()]),
    }
}

/// An operation verb (`"copy"`) as the infinitive of the current language.
pub fn verb(v: &str) -> &str {
    match v {
        "open" => tr("open"),
        "copy" => tr("copy"),
        "move" => tr("move"),
        "delete" => tr("delete"),
        "create" => tr("create"),
        "rename" => tr("rename"),
        v => v,
    }
}

/// `Couldn't copy “a.txt”: there isn't enough free space on the disk.`
pub fn failed(verb_en: &str, name: &str, e: Error) -> String {
    let v = verb(verb_en);
    match known(e) {
        Some(r) => tr_fmt("Couldn\u{2019}t {0} \u{201c}{1}\u{201d}: {2}", &[v, name, r]),
        None => tr_fmt("Couldn\u{2019}t {0} \u{201c}{1}\u{201d} because {2}", &[v, name, reason(e).as_str()]),
    }
}
