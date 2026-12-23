// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! §5.2: the Apps page's rows -- every principal of an app (its component,
//! its applet, components it started, parts its runner reported) summed
//! under the app's id.

use crate::snapshot::Snapshot;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppUsage {
    pub app_id: String,
    /// Committed bytes, summed over the app's principals. Both add up
    /// across principals; a Total (everything each can reach) would count
    /// what they share once per principal, so none is kept.
    pub private: u64,
    pub scaled: u64,
    /// Every job of the app, each once, for its CPU.
    pub jobs: Vec<u64>,
    /// The components' monikers (the app's, its applet's, its children's),
    /// for the Inspect selectors.
    pub monikers: Vec<String>,
}

/// One row per running app, by app id.
pub fn apps(snapshot: &Snapshot) -> Vec<AppUsage> {
    let mut out: Vec<AppUsage> = Vec::new();
    for p in &snapshot.principals {
        let Some(app_id) = p.class.app_id() else { continue };
        let row = match out.iter_mut().position(|a| a.app_id == app_id) {
            Some(i) => &mut out[i],
            None => {
                out.push(AppUsage { app_id: app_id.to_string(), ..Default::default() });
                out.last_mut().unwrap()
            }
        };
        row.private = row.private.saturating_add(p.private);
        row.scaled = row.scaled.saturating_add(p.scaled);
        row.jobs.extend(&p.jobs);
        if p.is_component {
            row.monikers.push(p.name.clone());
        }
    }
    for row in &mut out {
        row.jobs.sort_unstable();
        row.jobs.dedup();
        row.monikers.sort();
        row.monikers.dedup();
    }
    out.sort_by(|a, b| a.app_id.cmp(&b.app_id));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{fixture, summarize};

    #[test]
    fn an_apps_principals_are_one_row() {
        let rows = apps(&summarize(fixture::snapshot()).unwrap());
        assert_eq!(rows.len(), 1, "the WM and component_manager are not apps");
        let hello = &rows[0];
        assert_eq!(hello.app_id, "org.camelliadesktop.CosmicHello");
        // Hello (0 / 4096 / 8192) + its part (16384 each) + its child (0).
        assert_eq!((hello.private, hello.scaled), (16384, 20480));
        assert_eq!(hello.jobs, [300, 400, 500]);
        assert_eq!(
            hello.monikers,
            [fixture::HELLO_MONIKER.to_string(), format!("{}/worker", fixture::HELLO_MONIKER)]
        );
        assert!(apps(&Snapshot::default()).is_empty());
    }
}
