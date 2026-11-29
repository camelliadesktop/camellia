// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The collection as mutable state (K4d): the bundled files, the files a user
//! installed, the face records parsed from both, and the index built from
//! those records.
//!
//! An asset's id is its position in `assets` **for the server's lifetime**: a
//! removed file leaves a hole rather than shifting its neighbours, so a
//! client's `asset_id` keys stay valid across installs and removals (K4b keys
//! its lazy sources by them).

use crate::catalog::Catalog;
use crate::charset::Interner;
use crate::index::{FaceRecord, Index, fold};
use anyhow::{Context, Error};
use fidl_camellia_fonts as ffonts;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// The largest file `Install` accepts.
pub const MAX_INSTALL_BYTES: u64 = 64 * 1024 * 1024;

/// One font file, opened once.
pub struct Asset {
    pub file_name: String,
    pub vmo: zx::Vmo,
    pub size: u64,
    /// Installed by a user, so removable; bundled otherwise.
    pub user: bool,
}

/// `name` as a plain stored file name, or `None`: a base name of ASCII
/// letters, digits, `.`, `_` and `-`, not starting with `.`, ending in a font
/// extension. Rules out path traversal and hidden files by construction.
pub fn sanitize_name(name: &str) -> Option<String> {
    let ok_chars = name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    let lower = name.to_ascii_lowercase();
    let ext = [".ttf", ".otf", ".ttc"].iter().any(|e| lower.ends_with(e) && lower.len() > e.len());
    (ok_chars && ext && !name.starts_with('.') && name.len() <= 128).then(|| name.to_string())
}

/// The first family in `families` whose folded name is a bundled name.
pub fn shadowing<'a>(
    families: impl IntoIterator<Item = &'a str>,
    bundled: &HashSet<String>,
) -> Option<&'a str> {
    families.into_iter().find(|f| bundled.contains(&fold(f)))
}

pub struct Collection {
    catalog: Catalog,
    interner: Rc<Interner>,
    pub assets: Vec<Option<Asset>>,
    records: Vec<FaceRecord>,
    pub index: Index,
    /// Folded names of every bundled family and catalog alias.
    bundled_names: HashSet<String>,
    user_dir: Option<PathBuf>,
}

/// Opens, maps and parses one file, keeping its VMO for responses and its
/// mapping for lazy coverage (address space only; the pages are shared).
fn load(
    asset_id: u32,
    path: &Path,
    interner: &Rc<Interner>,
) -> Result<(zx::Vmo, u64, Vec<FaceRecord>), Error> {
    let file = std::fs::File::open(path).context("open")?;
    let size = file.metadata().context("metadata")?.len();
    let vmo = fdio::get_vmo_copy_from_file(&file).context("get vmo")?;
    let data = camellia_fonts::FontData::map_vmo(&vmo, size as usize).context("map")?;
    let records = crate::font_file::parse(asset_id, Arc::new(data), interner);
    Ok((vmo, size, records))
}

fn font_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|it| {
            it.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| sanitize_name(n).is_some())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

impl Collection {
    /// Loads the bundled files from `bundled_dir`, then any installed ones from
    /// `user_dir` (`None` when the server has no storage).
    pub fn load(catalog: Catalog, bundled_dir: &Path, user_dir: Option<PathBuf>) -> Self {
        let mut c = Collection {
            catalog,
            interner: Rc::new(Interner::default()),
            assets: Vec::new(),
            records: Vec::new(),
            index: Index::default(),
            bundled_names: HashSet::new(),
            user_dir,
        };
        for name in font_files(bundled_dir) {
            c.add_file(&bundled_dir.join(&name), &name, false);
        }
        c.bundled_names = c.records.iter().map(|r| fold(&r.family)).collect();
        for hints in &c.catalog.families {
            c.bundled_names.insert(fold(&hints.name));
            c.bundled_names.extend(hints.aliases.iter().map(|a| fold(a)));
        }
        if let Some(dir) = c.user_dir.clone() {
            let _ = std::fs::create_dir_all(&dir);
            for name in font_files(&dir) {
                c.add_file(&dir.join(&name), &name, true);
            }
        }
        c.rebuild();
        c
    }

    /// Appends one file as a new asset. Returns its records' families, or
    /// `None` (after a WARN) if it yields no faces.
    fn add_file(&mut self, path: &Path, name: &str, user: bool) -> Option<Vec<String>> {
        let id = self.assets.len() as u32;
        match load(id, path, &self.interner) {
            Ok((_, _, records)) if records.is_empty() => {
                log::warn!("{name}: no faces; skipped");
                None
            }
            Ok((vmo, size, records)) => {
                let mut families: Vec<String> = Vec::new();
                for r in &records {
                    if !families.contains(&r.family) {
                        families.push(r.family.clone());
                    }
                }
                self.assets.push(Some(Asset { file_name: name.to_string(), vmo, size, user }));
                self.records.extend(records);
                Some(families)
            }
            Err(e) => {
                log::warn!("{name}: {e:#}; skipped");
                None
            }
        }
    }

    fn rebuild(&mut self) {
        self.index = Index::build(self.records.clone(), &self.catalog);
        for problem in self.index.catalog_problems() {
            log::warn!("catalog: {problem}");
        }
    }

    pub fn interner(&self) -> &Interner {
        &self.interner
    }

    /// Live files and their total size.
    pub fn file_stats(&self) -> (usize, u64) {
        let live = self.assets.iter().flatten();
        (live.clone().count(), live.map(|a| a.size).sum())
    }

    fn user_asset(&self, name: &str) -> Option<usize> {
        self.assets.iter().position(|a| a.as_ref().is_some_and(|a| a.user && a.file_name == name))
    }

    /// U6: the account changed. Drop the last account's installed fonts and
    /// load the new one's from `user_dir` (`None`: nobody is logged in, and
    /// `Install` answers `STORAGE`). Returns how many files were loaded.
    pub fn switch_user(&mut self, user_dir: Option<PathBuf>) -> usize {
        let installed: Vec<usize> = self
            .assets
            .iter()
            .enumerate()
            .filter(|(_, a)| a.as_ref().is_some_and(|a| a.user))
            .map(|(id, _)| id)
            .collect();
        for id in installed {
            self.drop_asset(id);
        }
        self.user_dir = user_dir;
        let mut loaded = 0;
        if let Some(dir) = self.user_dir.clone() {
            for name in font_files(&dir) {
                loaded += usize::from(self.add_file(&dir.join(&name), &name, true).is_some());
            }
        }
        self.rebuild();
        loaded
    }

    fn drop_asset(&mut self, id: usize) {
        self.assets[id] = None;
        self.records.retain(|r| r.asset_id as usize != id);
    }

    /// `Install`: validate, store, add, rebuild. Families on success.
    pub fn install(
        &mut self,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Vec<String>, ffonts::InstallError> {
        let name = sanitize_name(file_name).ok_or(ffonts::InstallError::BadName)?;
        if bytes.len() as u64 > MAX_INSTALL_BYTES {
            return Err(ffonts::InstallError::TooLarge);
        }
        let dir = self.user_dir.clone().ok_or(ffonts::InstallError::Storage)?;
        let final_path = dir.join(&name);
        let tmp = dir.join(format!("{name}.part"));
        std::fs::write(&tmp, bytes).map_err(|e| {
            log::warn!("K4d: writing {tmp:?}: {e}");
            ffonts::InstallError::Storage
        })?;

        // Parse it before anything else sees it. A rejected file is never
        // stored and never announced.
        let probe = load(u32::MAX, &tmp, &self.interner);
        let families: Vec<String> = match &probe {
            Ok((_, _, records)) if !records.is_empty() => {
                let mut f: Vec<String> = Vec::new();
                for r in records {
                    if !f.contains(&r.family) {
                        f.push(r.family.clone());
                    }
                }
                f
            }
            _ => {
                let _ = std::fs::remove_file(&tmp);
                return Err(ffonts::InstallError::Invalid);
            }
        };
        if let Some(f) = shadowing(families.iter().map(String::as_str), &self.bundled_names) {
            log::warn!("K4d: refusing {name}: family {f:?} is a bundled family");
            let _ = std::fs::remove_file(&tmp);
            return Err(ffonts::InstallError::ShadowsBundled);
        }
        drop(probe);

        if let Some(old) = self.user_asset(&name) {
            self.drop_asset(old);
        }
        std::fs::rename(&tmp, &final_path).map_err(|e| {
            log::warn!("K4d: storing {final_path:?}: {e}");
            let _ = std::fs::remove_file(&tmp);
            ffonts::InstallError::Storage
        })?;
        let added = self.add_file(&final_path, &name, true).ok_or(ffonts::InstallError::Invalid)?;
        self.rebuild();
        log::info!("K4d: installed {name}: {added:?}");
        Ok(added)
    }

    /// `Remove`: an installed file only.
    pub fn remove(&mut self, file_name: &str) -> Result<(), ffonts::RemoveError> {
        let id = self.user_asset(file_name).ok_or(ffonts::RemoveError::NotFound)?;
        if let Some(dir) = &self.user_dir {
            if let Err(e) = std::fs::remove_file(dir.join(file_name)) {
                log::warn!("K4d: deleting {file_name}: {e}");
            }
        }
        self.drop_asset(id);
        self.rebuild();
        log::info!("K4d: removed {file_name}");
        Ok(())
    }

    /// The installed fonts and their families.
    /// K7b: the index's families folded by the catalog's `groups`, each with
    /// the scripts its faces cover. Forces every face's coverage once (it is
    /// interned and kept); only the Settings app asks.
    pub fn family_groups(&self) -> Vec<ffonts::FamilyGroup> {
        let families = self.index.families();
        let spec: Vec<(usize, Vec<usize>)> = self
            .catalog
            .groups
            .iter()
            .filter_map(|g| {
                let head = self.index.family_id(&g.name)?;
                Some((head, g.members.iter().filter_map(|m| self.index.family_id(m)).collect()))
            })
            .collect();
        let face_of = |f: usize| families[f].faces.iter().map(|&id| &self.index.face(id).record);
        crate::groups::plan(families.len(), &spec)
            .into_iter()
            .map(|ids| {
                let head = &families[ids[0]];
                let covers = |probes: &[u32]| {
                    ids.iter().any(|&f| face_of(f).any(|r| r.coverage.contains_all(probes)))
                };
                let installed = face_of(ids[0]).any(|r| {
                    self.assets
                        .get(r.asset_id as usize)
                        .and_then(|a| a.as_ref())
                        .is_some_and(|a| a.user)
                });
                ffonts::FamilyGroup {
                    name: Some(head.name.clone()),
                    members: Some(ids.iter().map(|&f| families[f].name.clone()).collect()),
                    scripts: Some(
                        crate::groups::scripts(covers).into_iter().map(String::from).collect(),
                    ),
                    generic: head.generic.map(crate::service::to_generic),
                    starred: Some(head.starred),
                    sample: head.preview.clone(),
                    installed: Some(installed),
                    weights: Some(upright_weights(face_of(ids[0]))),
                    ..Default::default()
                }
            })
            .collect()
    }

    pub fn installed(&self) -> Vec<ffonts::InstalledFont> {
        self.assets
            .iter()
            .enumerate()
            .filter_map(|(id, a)| {
                let a = a.as_ref().filter(|a| a.user)?;
                let mut families: Vec<String> = Vec::new();
                for r in self.records.iter().filter(|r| r.asset_id as usize == id) {
                    if !families.contains(&r.family) {
                        families.push(r.family.clone());
                    }
                }
                Some(ffonts::InstalledFont { file_name: a.file_name.clone(), families })
            })
            .collect()
    }
}

/// C24: a family's upright weights, ascending and distinct, at most
/// `MAX_WEIGHTS` of them.
fn upright_weights<'a>(faces: impl Iterator<Item = &'a FaceRecord>) -> Vec<u16> {
    let mut w: Vec<u16> = faces
        .filter(|r| r.style.slant == crate::index::Slant::Upright)
        .map(|r| r.style.weight)
        .collect();
    w.sort_unstable();
    w.dedup();
    w.truncate(ffonts::MAX_WEIGHTS as usize);
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_font_files() {
        for ok in ["Lobster-Regular.ttf", "a.OTF", "Noto_Sans.ttc", "x-1.2.ttf"] {
            assert_eq!(sanitize_name(ok).as_deref(), Some(ok), "{ok}");
        }
        for bad in [
            "../evil.ttf",
            "dir/font.ttf",
            ".hidden.ttf",
            "font.txt",
            ".ttf",
            "spaces in.ttf",
            "ünicode.ttf",
            "",
        ] {
            assert_eq!(sanitize_name(bad), None, "{bad}");
        }
        assert_eq!(sanitize_name(&format!("{}.ttf", "a".repeat(130))), None);
    }

    #[test]
    fn shadowing_ignores_case_and_spaces() {
        let bundled: HashSet<String> =
            ["roboto", "notosansarabic"].iter().map(|s| s.to_string()).collect();
        assert_eq!(shadowing(["Lobster"], &bundled), None);
        assert_eq!(shadowing(["Lobster", "ROBOTO"], &bundled), Some("ROBOTO"));
        assert_eq!(shadowing(["Noto Sans Arabic"], &bundled), Some("Noto Sans Arabic"));
    }
}
