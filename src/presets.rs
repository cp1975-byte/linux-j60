//! 56 patch memories (7 banks x 8, as in the service notes), plus the sound library sorted by
//! type (see factory_data.rs). The memories start with sounds from the library, and whatever
//! the person writes is saved in their config folder.

use crate::params::Params;
use std::path::PathBuf;

pub const BANKS: usize = 7;
pub const PER_BANK: usize = 8;

#[derive(Clone, Debug)]
pub struct Patch {
    pub name: String,
    pub params: Params,
}

/// One sound of the library.
#[derive(Clone, Debug)]
pub struct LibSound {
    pub category: usize,
    pub patch: Patch,
}

/// The sound categories (pad, bass, ...).
pub fn categories() -> &'static [&'static str] {
    &crate::factory_data::CATEGORIES
}

/// Every library sound, sorted by type and then by name.
pub fn library() -> Vec<LibSound> {
    crate::factory_data::LIBRARY
        .iter()
        .map(|(cat, name, text)| LibSound {
            category: *cat as usize,
            patch: Patch { name: name.to_string(), params: Params::from_text(text) },
        })
        .collect()
}

/// What the 56 memories hold before the person writes anything.
pub fn factory() -> Vec<Patch> {
    let lib = crate::factory_data::LIBRARY;
    crate::factory_data::MEMORY
        .iter()
        .map(|&i| {
            let (_, name, text) = lib[i as usize];
            Patch { name: name.to_string(), params: Params::from_text(text) }
        })
        .collect()
}

pub fn save_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("linux-j60").join("patches.txt"))
}

/// Factory patches, with the person's saved ones on top.
pub fn load() -> Vec<Patch> {
    let mut patches = factory();
    if let Some(path) = save_path() {
        if let Ok(text) = std::fs::read_to_string(path) {
            for line in text.lines() {
                // slot|name|params
                let mut parts = line.splitn(3, '|');
                let (Some(slot), Some(name), Some(params)) = (parts.next(), parts.next(), parts.next()) else {
                    continue;
                };
                if let Ok(i) = slot.trim().parse::<usize>() {
                    if i < patches.len() {
                        patches[i] = Patch { name: name.trim().to_string(), params: Params::from_text(params) };
                    }
                }
            }
        }
    }
    patches
}

pub fn save(patches: &[Patch]) -> Result<(), String> {
    let path = save_path().ok_or("no home folder")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // only the memories the person changed are stored, so new factory sounds still show up
    let fac = factory();
    let mut out = String::new();
    for (i, pt) in patches.iter().enumerate() {
        if let Some(f) = fac.get(i) {
            if f.name == pt.name && f.params.to_text() == pt.params.to_text() {
                continue;
            }
        }
        let name = pt.name.replace('|', "/");
        out.push_str(&format!("{i}|{name}|{}\n", pt.params.to_text()));
    }
    std::fs::write(path, out).map_err(|e| e.to_string())
}
