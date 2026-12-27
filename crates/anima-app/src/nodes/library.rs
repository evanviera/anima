//! Node groups and looks that are kept for all projects: each is a small
//! project file with nothing else in it.

use crate::app::App;
use crate::prefs;
use anima_core::{file, Project};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shelf {
    Groups,
    Looks,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub name: String,
    pub path: PathBuf,
}

const ENDING: &str = "anima";

fn dir(shelf: Shelf) -> PathBuf {
    prefs::dir().join(match shelf {
        Shelf::Groups => "node groups",
        Shelf::Looks => "looks",
    })
}

/// A name of a file that every system allows.
fn file_name(name: &str) -> String {
    let ok = |c: char| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '-' } else { c };
    let name: String = name.trim().chars().map(ok).take(80).collect();
    let name = name.trim_matches(['.', ' ']);
    format!("{}.{ENDING}", if name.is_empty() { "Unnamed" } else { name })
}

/// What there is, by name.
pub fn list(shelf: Shelf) -> Vec<Saved> {
    let Ok(all) = std::fs::read_dir(dir(shelf)) else { return Vec::new() };
    let paths = all.filter_map(|e| Some(e.ok()?.path())).filter(|p| p.extension().is_some_and(|e| e == ENDING));
    let saved = |path: PathBuf| Some(Saved { name: path.file_stem()?.to_str()?.to_owned(), path });
    let mut out: Vec<Saved> = paths.filter_map(saved).collect();
    out.sort_by_key(|s| s.name.to_lowercase());
    out
}

/// Saves what `fill` puts into an empty project. One of the same name is
/// replaced.
pub fn save(shelf: Shelf, name: &str, fill: impl FnOnce(&mut Project) -> Option<u64>) -> Result<(), String> {
    let mut p = Project::new(name, 16, 16, 24.0);
    p.groups.clear();
    fill(&mut p).ok_or("it is not there any more")?;
    let dir = dir(shelf);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(file_name(name));
    // Written next to it first, so that the old one is not lost half-way.
    let new = path.with_extension("new");
    file::save(&p, &new).map_err(|e| e.to_string())?;
    std::fs::rename(&new, &path).map_err(|e| e.to_string())
}

/// The project in a file, and the id of what it is about: the node group or
/// look that comes last, after those it uses.
pub fn read(shelf: Shelf, path: &Path) -> Result<(Project, u64), String> {
    let p = file::load(path).map_err(|e| e.to_string())?;
    let (list, what) = match shelf {
        Shelf::Groups => (&p.node_groups, "node group"),
        Shelf::Looks => (&p.looks, "look"),
    };
    let id = list.last().map(|g| g.id).ok_or(format!("there is no {what} in this file"))?;
    Ok((p, id))
}

pub fn remove(app: &mut App, path: &Path) {
    if let Err(e) = std::fs::remove_file(path) {
        app.error(format!("Could not remove it: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_files() {
        assert_eq!(file_name("Moon / night: 2"), "Moon - night- 2.anima");
        assert_eq!(file_name(" .. "), "Unnamed.anima");
    }
}
