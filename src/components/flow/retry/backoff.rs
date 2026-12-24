use std::time::Duration;

/// Return min(step * retry, limit). The first retry is numbered one.
pub fn linear(step: Duration, limit: Duration) -> impl Fn(u32) -> Duration + Copy {
    move |n| step.saturating_mul(n).min(limit)
}

/// Return min(initial * 2^(retry - 1), limit) without overflowing.
pub fn exponential(initial: Duration, limit: Duration) -> impl Fn(u32) -> Duration + Copy {
    move |n| {
        if n == 0 || initial.is_zero() {
            return Duration::ZERO;
        }
        let shift = n - 1;
        if initial.as_nanos() > limit.as_nanos().checked_shr(shift).unwrap_or(0) {
            return limit;
        }
        duration(initial.as_nanos() << shift)
    }
}

/// Sample uniformly from [0, base(retry)) at nanosecond precision.
/// Randomness is used only for scheduling.
pub fn full_jitter<B: Fn(u32) -> Duration>(base: B) -> impl Fn(u32) -> Duration {
    move |n| {
        let upper = base(n).as_nanos();
        if upper == 0 {
            return Duration::ZERO;
        }
        duration(fastrand::u128(0..upper))
    }
}

fn duration(ns: u128) -> Duration {
    Duration::new((ns / 1_000_000_000) as u64, (ns % 1_000_000_000) as u32)
}
