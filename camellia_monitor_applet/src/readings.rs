// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! What the applet shows: the last minute of machine CPU and memory, the
//! latest figures, and the memory pressure level. Pure.

use camellia_l10n::fl;
use camellia_monitor::memory::MemoryBreakdown;
use camellia_monitor::pressure::Pressure;
use camellia_monitor::ring::Ring;

/// The bar's sparklines: one sample a second, 20 of them across the slot's
/// 40 px inside its padding (two pixels a bar at scale 1).
pub const BAR_SAMPLES: usize = 20;

/// The popup's graphs: the last minute.
pub const POPUP_SAMPLES: usize = 60;

/// One reading from the worker.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// The machine's CPU share (`None` with no earlier reading to compare
    /// with) and its memory, a reading of its own.
    Machine { cpu: Option<f32>, memory: Option<MemoryBreakdown> },
    /// `None`: not known (before the first answer, or the provider went).
    Pressure(Option<Pressure>),
    /// A source failed: its name, for the popup.
    Unavailable(String),
}

#[derive(Clone, Debug)]
pub struct Readings {
    /// The popup's minute.
    pub cpu: Ring,
    pub memory: Ring,
    /// The bar's newest [`BAR_SAMPLES`].
    pub cpu_bar: Ring,
    pub memory_bar: Ring,
    pub latest_cpu: Option<f32>,
    pub latest_memory: Option<MemoryBreakdown>,
    pub pressure: Option<Pressure>,
    pub unavailable: Vec<String>,
}

impl Default for Readings {
    fn default() -> Self {
        Self {
            cpu: Ring::new(POPUP_SAMPLES),
            memory: Ring::new(POPUP_SAMPLES),
            cpu_bar: Ring::new(BAR_SAMPLES),
            memory_bar: Ring::new(BAR_SAMPLES),
            latest_cpu: None,
            latest_memory: None,
            pressure: None,
            unavailable: Vec::new(),
        }
    }
}

impl Readings {
    pub fn apply(&mut self, update: Update) {
        match update {
            Update::Machine { cpu, memory } => {
                if let Some(cpu) = cpu {
                    self.cpu.push(cpu);
                    self.cpu_bar.push(cpu);
                    self.latest_cpu = Some(cpu);
                }
                if let Some(m) = memory {
                    self.memory.push(m.used_fraction());
                    self.memory_bar.push(m.used_fraction());
                    self.latest_memory = Some(m);
                }
            }
            Update::Pressure(p) => self.pressure = p,
            Update::Unavailable(what) => {
                if !self.unavailable.contains(&what) {
                    self.unavailable.push(what);
                }
            }
        }
    }

    /// The popup's memory line: "1.03 GiB of 8.00 GiB (13%)".
    pub fn memory_line(
        &self,
        bytes: impl Fn(u64) -> String,
        percent: impl Fn(f32) -> String,
    ) -> String {
        match &self.latest_memory {
            Some(m) => {
                fl!(
                    "memory-line",
                    used = bytes(m.used),
                    total = bytes(m.total),
                    percent = percent(m.used_fraction())
                )
            }
            None => "\u{2013}".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(used: u64, total: u64) -> MemoryBreakdown {
        MemoryBreakdown { total, used, free: total - used, ..Default::default() }
    }

    #[test]
    fn readings_fill_the_rings_and_keep_the_latest() {
        let mut r = Readings::default();
        assert_eq!(
            camellia_l10n::plain(&r.memory_line(|b| b.to_string(), |p| p.to_string())),
            "\u{2013}"
        );
        // The first tick: memory at once, CPU when there is a second reading.
        r.apply(Update::Machine { cpu: None, memory: Some(memory(10, 100)) });
        assert_eq!(r.latest_cpu, None);
        r.apply(Update::Machine { cpu: Some(0.25), memory: Some(memory(25, 100)) });
        r.apply(Update::Machine { cpu: Some(0.5), memory: None });
        assert_eq!(r.cpu.iter().collect::<Vec<_>>(), [0.25, 0.5]);
        assert_eq!(r.memory.iter().collect::<Vec<_>>(), [0.1, 0.25], "no memory, no sample");
        assert_eq!(r.latest_cpu, Some(0.5));
        assert_eq!(
            camellia_l10n::plain(
                &r.memory_line(|b| format!("{b} B"), |p| format!("{:.0}%", p * 100.0))
            ),
            "25 B of 100 B (25%)"
        );
        assert_eq!(r.pressure, None, "not known before the first answer");
        r.apply(Update::Pressure(Some(Pressure::Warning)));
        assert_eq!(r.pressure, Some(Pressure::Warning));
        r.apply(Update::Pressure(None));
        assert_eq!(r.pressure, None, "a provider that went leaves it unknown, not stale");
        r.apply(Update::Unavailable("CPU and memory".into()));
        r.apply(Update::Unavailable("CPU and memory".into()));
        assert_eq!(r.unavailable, ["CPU and memory"]);
    }

    #[test]
    fn the_bar_keeps_the_newest_samples_and_the_popup_the_minute() {
        let mut r = Readings::default();
        for i in 0..70 {
            let f = i as f32 / 100.0;
            r.apply(Update::Machine { cpu: Some(f), memory: Some(memory(i, 100)) });
        }
        assert_eq!(r.cpu.len(), POPUP_SAMPLES);
        assert_eq!(r.cpu_bar.len(), BAR_SAMPLES);
        assert_eq!(r.cpu_bar.iter().next(), Some((70 - BAR_SAMPLES) as f32 / 100.0));
        assert_eq!(r.memory_bar.last(), Some(0.69));
    }
}
