use std::{process::Command, time::Duration};

const QUERY_TIMEOUT: Duration = Duration::from_secs(10);
const QUERY_LIMIT: usize = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub(super) enum TelemetryError {
    #[error("nvidia-smi is not installed")]
    Missing,
    #[error("nvidia-smi failed")]
    Failed(#[source] anyhow::Error),
    #[error("nvidia-smi reported no usable memory totals: '{0}'")]
    Unusable(String),
}

/// Live VRAM on the GPU the worker loads on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Usage {
    pub used_mib: u64,
    /// Less than total minus used: the driver keeps some memory for itself.
    pub free_mib: u64,
    pub total_mib: u64,
}

impl Usage {
    pub(super) fn percent(self) -> f64 {
        100. * self.used_mib as f64 / self.total_mib as f64
    }
}

fn parse(report: &str) -> Result<Usage, TelemetryError> {
    let line = report.lines().next().unwrap_or("").trim();
    let fields: Option<Vec<u64>> = line.split(',').map(|n| n.trim().parse().ok()).collect();
    match fields.as_deref() {
        Some(&[total_mib, used_mib, free_mib])
            if total_mib > 0 && used_mib <= total_mib && free_mib <= total_mib =>
        {
            Ok(Usage {
                used_mib,
                free_mib,
                total_mib,
            })
        }
        _ => Err(TelemetryError::Unusable(line.chars().take(200).collect())),
    }
}

pub(super) fn usage() -> Result<Usage, TelemetryError> {
    if !crate::process::installed("nvidia-smi") {
        return Err(TelemetryError::Missing);
    }
    let report = crate::process::output(
        Command::new("nvidia-smi").args([
            "--id=0",
            "--query-gpu=memory.total,memory.used,memory.free",
            "--format=csv,noheader,nounits",
        ]),
        b"",
        QUERY_TIMEOUT,
        QUERY_LIMIT,
    )
    .map_err(TelemetryError::Failed)?;
    parse(&String::from_utf8_lossy(&report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_memory_report_gives_use_and_free_headroom() {
        let usage = parse("32607, 2533, 29630\n").unwrap();
        assert_eq!(
            usage,
            Usage {
                used_mib: 2533,
                free_mib: 29630,
                total_mib: 32607
            }
        );
        assert!((usage.percent() - 7.768).abs() < 1e-3);
    }

    #[test]
    fn a_report_without_memory_totals_is_refused() {
        for report in [
            "",
            "No devices were found",
            "[N/A], [N/A], [N/A]",
            "0, 0, 0",
            "32607, 2533",
            "100, 200, 50",
        ] {
            assert!(
                matches!(parse(report), Err(TelemetryError::Unusable(_))),
                "{report}"
            );
        }
    }
}
