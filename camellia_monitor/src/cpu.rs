// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! §4.2: CPU.
//!
//! - The machine: each core's `idle_time` from `fuchsia.kernel.Stats.
//!   GetCpuStats`, as deltas; busy = 1 - idle / wall.
//! - A component: the rate of `ZX_INFO_TASK_RUNTIME.cpu_time` of each of
//!   its jobs ([`crate::snapshot::Principal::jobs`]: its own and its
//!   descendants'), summed. The kernel folds a job's own processes, live
//!   and exited, into the job's figure but not its child jobs (M0.3), so the
//!   sum is over every job and never over their processes. Each job's rate
//!   is [`crate::rate::Rates`]' business, kept per job, so a child job that
//!   ends takes only its own share out, not the whole component's.

use fidl_fuchsia_kernel as fkernel;

/// One `GetCpuStats` answer, at the monotonic time it was read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CpuSample {
    pub at_ns: i64,
    /// Per core, in the kernel's order: cumulative idle nanoseconds.
    pub idle_ns: Vec<i64>,
}

impl CpuSample {
    pub fn from_stats(at_ns: i64, stats: &fkernel::CpuStats) -> Self {
        // A core with no idle time would read as always busy: such an
        // answer has no cores, which no sample compares with.
        let idle_ns = stats
            .per_cpu_stats
            .iter()
            .flatten()
            .map(|c| c.idle_time)
            .collect::<Option<Vec<i64>>>()
            .unwrap_or_default();
        Self { at_ns, idle_ns }
    }

    pub fn cores(&self) -> usize {
        self.idle_ns.len()
    }
}

/// The machine's busy fraction, 0..=1, overall and per core.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CpuUsage {
    pub total: f32,
    pub per_core: Vec<f32>,
}

/// The busy fractions between two samples, into `out` (whose vector is
/// reused). False, leaving `out` alone, when the samples cannot be compared:
/// no time between them, or a different number of cores.
pub fn system_usage(prev: &CpuSample, cur: &CpuSample, out: &mut CpuUsage) -> bool {
    let wall = cur.at_ns - prev.at_ns;
    if wall <= 0 || cur.idle_ns.is_empty() || prev.idle_ns.len() != cur.idle_ns.len() {
        return false;
    }
    out.per_core.clear();
    out.per_core.extend(prev.idle_ns.iter().zip(&cur.idle_ns).map(|(p, c)| {
        // A core can report a little more idle than wall time between two
        // reads taken at slightly different moments; never below 0 busy.
        let idle = (c - p).clamp(0, wall);
        (1.0 - idle as f64 / wall as f64) as f32
    }));
    out.total = out.per_core.iter().sum::<f32>() / out.per_core.len() as f32;
    true
}

/// A rate of CPU nanoseconds per second as a share of the whole machine,
/// 0..=1 (100% is every core busy).
pub fn share_of_machine(cpu_ns_per_s: f64, cores: usize) -> f32 {
    if cores == 0 || !cpu_ns_per_s.is_finite() {
        return 0.0;
    }
    (cpu_ns_per_s / (1e9 * cores as f64)).clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rate::Rates;

    const S: i64 = 1_000_000_000;

    fn stats(idle: &[i64]) -> fkernel::CpuStats {
        fkernel::CpuStats {
            actual_num_cpus: idle.len() as u64,
            per_cpu_stats: Some(
                idle.iter()
                    .enumerate()
                    .map(|(i, &idle)| fkernel::PerCpuStats {
                        cpu_number: Some(i as u32),
                        idle_time: Some(idle),
                        ..Default::default()
                    })
                    .collect(),
            ),
        }
    }

    #[test]
    fn busy_is_the_part_of_the_interval_a_core_was_not_idle() {
        let a = CpuSample::from_stats(0, &stats(&[0, 0, 0, 0]));
        let b = CpuSample::from_stats(S, &stats(&[S, S / 2, 0, S + 5]));
        assert_eq!(b.cores(), 4);
        let mut usage = CpuUsage::default();
        assert!(system_usage(&a, &b, &mut usage));
        // Idle the whole second; half; never; more than the interval (clamped).
        assert_eq!(usage.per_core, [0.0, 0.5, 1.0, 0.0]);
        assert_eq!(usage.total, 0.375);
    }

    #[test]
    fn samples_that_cannot_be_compared_leave_the_last_answer() {
        let a = CpuSample::from_stats(S, &stats(&[0, 0]));
        let mut usage = CpuUsage { total: 0.25, per_core: vec![0.25, 0.25] };
        let before = usage.clone();
        assert!(!system_usage(&a, &CpuSample::from_stats(S, &stats(&[0, 0])), &mut usage));
        assert!(!system_usage(&a, &CpuSample::from_stats(0, &stats(&[0, 0])), &mut usage));
        assert!(!system_usage(&a, &CpuSample::from_stats(2 * S, &stats(&[0])), &mut usage));
        assert!(!system_usage(&a, &CpuSample::default(), &mut usage));
        assert_eq!(usage, before);
        // No per-core stats at all.
        let empty = fkernel::CpuStats { actual_num_cpus: 2, per_cpu_stats: None };
        assert_eq!(CpuSample::from_stats(0, &empty).cores(), 0);
        // A core with no idle time: not comparable, rather than 100% busy.
        let mut partial = stats(&[0, 0]);
        partial.per_cpu_stats.as_mut().unwrap()[1].idle_time = None;
        assert_eq!(CpuSample::from_stats(2 * S, &partial).cores(), 0);
        assert!(!system_usage(&a, &CpuSample::from_stats(2 * S, &partial), &mut usage));
    }

    #[test]
    fn a_component_is_its_jobs_rates_summed_and_a_departed_job_takes_only_its_own() {
        // Two cores. The component's job 1 has a child job 2 (M0.3: the
        // kernel does not fold 2 into 1). The rows sum each job's rate.
        let jobs = [1u64, 2];
        let share =
            |rates: &Rates<u64>| share_of_machine(jobs.iter().map(|j| rates.rate(j)).sum(), 2);
        let mut rates = Rates::new();
        rates.update(0, [(1, 1_000u64), (2, 5_000), (9, 77)]);

        // One second later: job 1 used 0.5 s, job 2 0.5 s -> half the machine.
        rates.update(S, [(1, 1_000 + S as u64 / 2), (2, 5_000 + S as u64 / 2)]);
        assert_eq!(share(&rates), 0.5);

        // Job 2 ended: job 1's own quarter second still counts.
        rates.update(2 * S, [(1, 1_000 + S as u64 / 2 + S as u64 / 2)]);
        assert_eq!(share(&rates), 0.25);
    }

    #[test]
    fn a_share_is_bounded_to_the_machine() {
        assert_eq!(share_of_machine(4e9, 2), 1.0);
        assert_eq!(share_of_machine(1e9, 4), 0.25);
        assert_eq!(share_of_machine(1e9, 0), 0.0);
        assert_eq!(share_of_machine(-1.0, 2), 0.0);
        assert_eq!(share_of_machine(f64::NAN, 2), 0.0);
        assert_eq!(share_of_machine(f64::INFINITY, 2), 0.0);
    }
}
