// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Times an operation and prints a line of a Markdown table: the median of three passes of a
//! second each.

use std::hint::black_box;
use std::time::{Duration, Instant};

/// How long one pass lasts, about.
const PASS_DURATION: Duration = Duration::from_secs(1);
/// How long the runs that estimate the speed last, at least.
const CALIBRATION_DURATION: Duration = Duration::from_millis(50);
/// Passes of each operation.
const PASS_COUNT: usize = 3;

/// Prints the first lines of the table.
pub(crate) fn print_table_header() {
    println!("| Operation | Time | Unit |");
    println!("| --- | ---: | --- |");
}

/// Times `work` and prints the line. What it returns is freed inside the measured time.
pub(crate) fn measure<Output>(operation: &str, mut work: impl FnMut() -> Output) {
    let run_count = runs_per_pass(&mut work);
    let passes = [(); PASS_COUNT].map(|()| seconds_per_run(&mut work, run_count));
    let seconds = median(passes);
    let (unit, units_per_second) = if seconds < 1e-6 {
        ("ns", 1e9)
    } else if seconds < 1e-3 {
        ("µs", 1e6)
    } else {
        ("ms", 1e3)
    };
    let time = seconds * units_per_second;
    println!("| {operation} | {time:.1} | {unit} |");
}

/// How many runs fill a pass, from runs doubled until they last long enough to be timed.
fn runs_per_pass<Output>(work: &mut impl FnMut() -> Output) -> u32 {
    let mut run_count = 1_u32;
    loop {
        let elapsed = time_of(work, run_count);
        if elapsed >= CALIBRATION_DURATION {
            let runs = u128::from(run_count) * PASS_DURATION.as_nanos() / elapsed.as_nanos();
            return u32::try_from(runs).unwrap_or(u32::MAX).max(1);
        }
        run_count = run_count.saturating_mul(2);
    }
}

fn seconds_per_run<Output>(work: &mut impl FnMut() -> Output, run_count: u32) -> f64 {
    time_of(work, run_count).as_secs_f64() / f64::from(run_count)
}

fn time_of<Output>(work: &mut impl FnMut() -> Output, run_count: u32) -> Duration {
    let started = Instant::now();
    for _ in 0..run_count {
        black_box(work());
    }
    started.elapsed()
}

fn median(mut passes: [f64; PASS_COUNT]) -> f64 {
    passes.sort_by(f64::total_cmp);
    passes[PASS_COUNT / 2]
}
