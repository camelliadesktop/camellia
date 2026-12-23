// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! §4.1: the platform's memory pressure level
//! (`fuchsia.memorypressure.Watcher.OnLevelChanged`), as the System Monitor
//! and the panel's monitor applet both show it.

use camellia_l10n::fl;
use fidl_fuchsia_memorypressure as fpressure;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pressure {
    #[default]
    Normal,
    Warning,
    Critical,
}

impl From<fpressure::Level> for Pressure {
    fn from(level: fpressure::Level) -> Self {
        match level {
            fpressure::Level::Normal => Pressure::Normal,
            fpressure::Level::Warning => Pressure::Warning,
            fpressure::Level::Critical => Pressure::Critical,
        }
    }
}

impl Pressure {
    /// The level in one word, for a narrow place (the applet's popup).
    pub fn label(self) -> String {
        match self {
            Pressure::Normal => fl!("pressure-normal"),
            Pressure::Warning => fl!("pressure-warning"),
            Pressure::Critical => fl!("pressure-critical"),
        }
    }

    /// The words the System Monitor shows.
    pub fn describe(self) -> String {
        match self {
            Pressure::Normal => fl!("pressure-normal"),
            Pressure::Warning => fl!("pressure-warning-long"),
            Pressure::Critical => fl!("pressure-critical-long"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_level_maps_and_reads() {
        assert_eq!(Pressure::from(fpressure::Level::Normal), Pressure::Normal);
        assert_eq!(Pressure::from(fpressure::Level::Warning), Pressure::Warning);
        assert_eq!(Pressure::from(fpressure::Level::Critical), Pressure::Critical);
        assert_eq!(Pressure::default().describe(), "Normal");
        assert_eq!(Pressure::Critical.label(), "Critical");
    }
}
