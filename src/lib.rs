#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-application-crash-reporting: crash/coredump reporting via
//! `coredumpctl` (systemd-coredump).
//!
//! Lists and inspects real coredumps captured by systemd-coredump:
//! `coredumpctl list`, `info`, and `dump`. Entries are parsed into
//! structured records; queries filter by executable, pid, signal,
//! and time. Backend binary is `SIGMAOS_COREDUMPCTL`-overridable.
//! Fail-fast on errors — no fabricated crash data.

use std::fmt;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug)]
pub enum CrashError {
    BackendNotFound,
    BackendFailed { args: Vec<String>, stderr: String },
    Parse(String),
}

impl fmt::Display for CrashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BackendNotFound => write!(f, "coredumpctl not found"),
            Self::BackendFailed { args, stderr } => {
                write!(
                    f,
                    "coredumpctl {} failed: {}",
                    args.join(" "),
                    stderr.trim()
                )
            }
            Self::Parse(m) => write!(f, "coredumpctl output parse error: {m}"),
        }
    }
}

impl std::error::Error for CrashError {}

/// One coredump entry from `coredumpctl list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoredumpEntry {
    /// Timestamp string as printed by coredumpctl (e.g. "Wed 2026-10-14 16:38:36 IST").
    pub time: String,
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
    /// Signal name/number that killed the process, e.g. "SIGABRT".
    pub signal: String,
    /// Corefile availability: "missing" or a size/path indicator.
    pub corefile: String,
    /// Executable path.
    pub exe: String,
    /// Reported size column (human readable).
    pub size: String,
}

impl CoredumpEntry {
    /// Whether the corefile is actually retrievable.
    pub fn has_corefile(&self) -> bool {
        self.corefile != "missing" && self.corefile != "-"
    }
}

/// coredumpctl backend.
pub struct CrashReporter {
    bin: PathBuf,
}

impl CrashReporter {
    /// `$SIGMAOS_COREDUMPCTL` override, else `coredumpctl` on PATH.
    pub fn new() -> Self {
        let bin = std::env::var_os("SIGMAOS_COREDUMPCTL")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("coredumpctl"));
        Self { bin }
    }

    fn run(&self, args: &[&str]) -> Result<String, CrashError> {
        let out = Command::new(&self.bin)
            .args(args)
            .output()
            .map_err(|_| CrashError::BackendNotFound)?;
        if !out.status.success() {
            return Err(CrashError::BackendFailed {
                args: args.iter().map(|s| s.to_string()).collect(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            });
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// `coredumpctl list` → parsed entries (skips header).
    pub fn list(&self) -> Result<Vec<CoredumpEntry>, CrashError> {
        let text = self.run(&["list", "--no-pager"])?;
        parse_list(&text)
    }

    /// `coredumpctl list <match>` filtered by journal match (e.g. exe path).
    pub fn list_matching(&self, pattern: &str) -> Result<Vec<CoredumpEntry>, CrashError> {
        let text = self.run(&["list", "--no-pager", pattern])?;
        parse_list(&text)
    }

    /// `coredumpctl info <match>` — detailed info block.
    pub fn info(&self, pattern: &str) -> Result<String, CrashError> {
        self.run(&["info", "--no-pager", pattern])
    }

    /// `coredumpctl dump <match>` — raw corefile to stdout bytes.
    pub fn dump(&self, pattern: &str) -> Result<Vec<u8>, CrashError> {
        let out = Command::new(&self.bin)
            .args(["dump", "--no-pager", pattern])
            .output()
            .map_err(|_| CrashError::BackendNotFound)?;
        if !out.status.success() {
            return Err(CrashError::BackendFailed {
                args: vec!["dump".into(), pattern.into()],
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            });
        }
        Ok(out.stdout)
    }

    /// Crashes for a specific executable path substring.
    pub fn crashes_for_exe(&self, exe_substr: &str) -> Result<Vec<CoredumpEntry>, CrashError> {
        Ok(self
            .list()?
            .into_iter()
            .filter(|e| e.exe.contains(exe_substr))
            .collect())
    }

    /// Summary: total dumps, unique exes, most recent.
    pub fn summary(&self) -> Result<CrashSummary, CrashError> {
        let entries = self.list()?;
        let mut exes = std::collections::BTreeSet::new();
        let mut signals = std::collections::BTreeMap::new();
        for e in &entries {
            exes.insert(e.exe.clone());
            *signals.entry(e.signal.clone()).or_insert(0usize) += 1;
        }
        Ok(CrashSummary {
            total: entries.len(),
            unique_exes: exes.len(),
            most_recent: entries.first().map(|e| e.time.clone()),
            by_signal: signals,
        })
    }
}

impl Default for CrashReporter {
    fn default() -> Self {
        Self::new()
    }
}

/// Aggregate crash statistics.
#[derive(Debug, Default)]
pub struct CrashSummary {
    pub total: usize,
    pub unique_exes: usize,
    pub most_recent: Option<String>,
    pub by_signal: std::collections::BTreeMap<String, usize>,
}

/// Parse `coredumpctl list` output.
///
/// Real format (column-aligned, space-separated fields where the
/// timestamp itself contains spaces — first 4 fields are date+time+
/// tz, then PID UID GID SIG COREFILE EXE SIZE):
/// ```text
/// TIME                            PID  UID  GID SIG     COREFILE EXE  SIZE
/// Wed 2026-10-14 16:38:36 IST   14431 1000 1000 SIGABRT missing   /tmp/x -
/// ```
pub fn parse_list(text: &str) -> Result<Vec<CoredumpEntry>, CrashError> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("TIME") || t.starts_with("--") {
            continue;
        }
        let fields: Vec<&str> = t.split_whitespace().collect();
        // Expect: <Dow> <date> <time> <tz> <pid> <uid> <gid> <sig> <corefile> <exe...> <size>
        // exe may contain spaces — it's second-to-last field.
        if fields.len() < 11 {
            continue;
        }
        let pid = fields[4]
            .parse::<u32>()
            .map_err(|_| CrashError::Parse(format!("bad pid in: {t}")))?;
        let uid = fields[5]
            .parse::<u32>()
            .map_err(|_| CrashError::Parse(format!("bad uid in: {t}")))?;
        let gid = fields[6]
            .parse::<u32>()
            .map_err(|_| CrashError::Parse(format!("bad gid in: {t}")))?;
        let signal = fields[7].to_string();
        let corefile = fields[8].to_string();
        let size = fields[fields.len() - 1].to_string();
        // exe = fields[9..len-1] joined (path may contain spaces).
        let exe = fields[9..fields.len() - 1].join(" ");
        let time = fields[0..4].join(" ");
        entries.push(CoredumpEntry {
            time,
            pid,
            uid,
            gid,
            signal,
            corefile,
            exe,
            size,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_list() {
        let text = "TIME                            PID  UID  GID SIG     COREFILE EXE SIZE\nWed 2026-10-14 16:38:36 IST   14431 1000 1000 SIGABRT missing   /tmp/test_sigmasnapshot -\nMon 2026-10-19 10:17:24 IST   10061 1000 1000 SIGILL  missing   /opt/google/chrome/chrome -\n";
        let entries = parse_list(text).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].pid, 14431);
        assert_eq!(entries[0].signal, "SIGABRT");
        assert_eq!(entries[0].exe, "/tmp/test_sigmasnapshot");
        assert!(!entries[0].has_corefile());
        assert_eq!(entries[1].exe, "/opt/google/chrome/chrome");
    }

    #[test]
    fn test_parse_list_exe_with_spaces() {
        let text = "Wed 2026-01-01 00:00:00 UTC 1 0 0 SIGSEGV present /opt/My App/bin/run 4.0M\n";
        let entries = parse_list(text).unwrap();
        assert_eq!(entries[0].exe, "/opt/My App/bin/run");
        assert_eq!(entries[0].size, "4.0M");
        assert!(entries[0].has_corefile());
    }

    #[test]
    fn test_parse_empty() {
        assert!(parse_list("").unwrap().is_empty());
        assert!(parse_list("TIME PID\n").unwrap().is_empty());
    }

    #[test]
    fn test_backend_missing() {
        std::env::set_var("SIGMAOS_COREDUMPCTL", "/nonexistent/coredumpctl");
        let r = CrashReporter::new();
        assert!(matches!(r.list(), Err(CrashError::BackendNotFound)));
        std::env::remove_var("SIGMAOS_COREDUMPCTL");
    }

    #[test]
    fn test_summary_shape() {
        let s = CrashSummary {
            total: 3,
            ..Default::default()
        };
        assert_eq!(s.total, 3);
    }
}
