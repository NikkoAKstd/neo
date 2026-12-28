//! What one command of the agent may use (`tools.limits`): the server sends it with each call, the
//! tool daemon applies it to the cgroup of the call, within its own memory.

use serde::{Deserialize, Serialize};

/// Range of `memory_mb`, besides 0.
pub const MEMORY_MB_RANGE: std::ops::RangeInclusive<u64> = 64..=1_048_576;
/// Range of `processes`, besides 0.
pub const PROCESSES_RANGE: std::ops::RangeInclusive<u64> = 16..=32_768;
/// Range of `cpu_percent`, besides 0.
pub const CPU_PERCENT_RANGE: std::ops::RangeInclusive<u64> = 10..=25_600;

/// 0 (the default) leaves the daemon choose, from what it has itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CallLimits {
    /// Memory, MiB.
    pub memory_mb: u64,
    /// Processes and threads.
    pub processes: u64,
    /// Processor time, in percent of one core (200: two cores).
    pub cpu_percent: u64,
}

impl CallLimits {
    pub fn check(&self) -> Result<(), String> {
        for (key, value, range) in [
            ("memory_mb", self.memory_mb, MEMORY_MB_RANGE),
            ("processes", self.processes, PROCESSES_RANGE),
            ("cpu_percent", self.cpu_percent, CPU_PERCENT_RANGE),
        ] {
            if value != 0 && !range.contains(&value) {
                return Err(format!(
                    "{key} must be 0 (automatic) or in {}..={}",
                    range.start(),
                    range.end()
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_is_automatic_and_the_rest_is_bounded() {
        assert!(CallLimits::default().check().is_ok());
        let l = |memory_mb, processes, cpu_percent| CallLimits {
            memory_mb,
            processes,
            cpu_percent,
        };
        assert!(l(4096, 512, 400).check().is_ok());
        assert!(l(10, 0, 0).check().unwrap_err().contains("memory_mb"));
        assert!(l(0, 1, 0).check().unwrap_err().contains("processes"));
        assert!(l(0, 0, 1).check().unwrap_err().contains("cpu_percent"));
    }
}
