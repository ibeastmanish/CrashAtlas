//! # CrashAtlas
//!
//! Open-source crash-consistency and recovery testing platform for storage
//! engines and write-ahead logs.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;
use thiserror::Error;

/// Errors returned by [`CrashRunner`] or a [`StorageEngine`] under test.
#[derive(Debug, Error)]
pub enum CrashError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("engine error: {0}")]
    Engine(String),
}

/// Trait implemented by any storage engine or WAL library to be tested by CrashAtlas.
pub trait StorageEngine: Sized {
    /// Human-readable engine name shown in reports.
    fn name() -> &'static str;
    /// Opens or creates an engine instance backed by `dir`.
    fn open(dir: &Path) -> Result<Self, CrashError>;
    /// Persists and acknowledges `(key, value)` (must survive subsequent crashes).
    fn put_ack(&mut self, key: &str, value: &[u8]) -> Result<(), CrashError>;
    /// Returns the primary data/WAL file path to target during byte-level fault injection.
    fn primary_log_path(dir: &Path) -> PathBuf;
    /// Recovers all durable key-value pairs after a simulated crash.
    fn recover_all(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, CrashError>;
}

/// Fault-injection scenarios executed against the storage engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FaultScenario {
    CleanShutdown,
    TornTailWrite { keep_bytes: usize },
    BitFlipLastFrame { offset_from_end: usize },
    TrailingZeroPad { zero_bytes: usize },
    CorruptUnackedAppend { garbage_bytes: usize },
}

impl FaultScenario {
    pub fn label(&self) -> String {
        match self {
            FaultScenario::CleanShutdown => "Clean Shutdown (Baseline)".into(),
            FaultScenario::TornTailWrite { keep_bytes } => {
                format!("Torn Tail Write (keep {keep_bytes}B)")
            }
            FaultScenario::BitFlipLastFrame { offset_from_end } => {
                format!("Bit-Flip Corruption (-{offset_from_end}B from EOF)")
            }
            FaultScenario::TrailingZeroPad { zero_bytes } => {
                format!("Trailing Zero-Fill (+{zero_bytes}B)")
            }
            FaultScenario::CorruptUnackedAppend { garbage_bytes } => {
                format!("Unacked Corrupt Append (+{garbage_bytes}B)")
            }
        }
    }
}

/// Configuration for a CrashAtlas test suite run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuiteConfig {
    pub acked_records: usize,
    pub scenarios: Vec<FaultScenario>,
}

impl Default for SuiteConfig {
    fn default() -> Self {
        Self {
            acked_records: 25,
            scenarios: vec![
                FaultScenario::CleanShutdown,
                FaultScenario::TornTailWrite { keep_bytes: 7 },
                FaultScenario::BitFlipLastFrame { offset_from_end: 3 },
                FaultScenario::TrailingZeroPad { zero_bytes: 64 },
                FaultScenario::CorruptUnackedAppend { garbage_bytes: 19 },
            ],
        }
    }
}

/// Result of a single fault-injection scenario.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioResult {
    pub scenario: FaultScenario,
    pub label: String,
    pub passed: bool,
    pub acked_count: usize,
    pub recovered_count: usize,
    pub missing_keys: Vec<String>,
    pub corrupted_keys: Vec<String>,
    #[serde(default)]
    pub unexpected_keys: Vec<String>,
    pub recovery_micros: u128,
    pub notes: String,
}

/// Full reproducible report produced by [`CrashRunner::run_suite`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrashReport {
    pub engine_name: String,
    pub acked_records_per_scenario: usize,
    pub results: Vec<ScenarioResult>,
    pub limitations: Vec<String>,
}

impl CrashReport {
    /// Returns `true` if every executed scenario preserved all durability invariants.
    pub fn all_passed(&self) -> bool {
        !self.results.is_empty() && self.results.iter().all(|r| r.passed)
    }

    /// Renders a self-contained HTML report with summary cards and a scenario matrix.
    pub fn render_html(&self) -> String {
        let total = self.results.len();
        let passed = self.results.iter().filter(|r| r.passed).count();
        let mut rows = String::new();
        for r in &self.results {
            let badge = if r.passed {
                "<span class=\"pass\">PASS</span>"
            } else {
                "<span class=\"fail\">FAIL</span>"
            };
            rows.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{}/{}</td><td>{}</td><td>{}</td><td>{}</td><td>{} µs</td><td>{}</td></tr>\n",
                escape_html(&r.label),
                badge,
                r.recovered_count,
                r.acked_count,
                r.missing_keys.len(),
                r.corrupted_keys.len(),
                r.unexpected_keys.len(),
                r.recovery_micros,
                escape_html(&r.notes),
            ));
        }
        let lims: String = self
            .limitations
            .iter()
            .map(|l| format!("<li>{}</li>", escape_html(l)))
            .collect::<Vec<_>>()
            .join("\n");

        format!(
            r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<title>CrashAtlas Report | {engine}</title>
<style>
  body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; margin: 2rem auto; max-width: 1020px; padding: 0 1rem; background: #0b0f14; color: #e6edf3; }}
  h1, h2 {{ margin-bottom: 0.4rem; }}
  .cards {{ display: grid; grid-template-columns: repeat(3, 1fr); gap: 1rem; margin: 1.5rem 0; }}
  .card {{ background: #131a22; border: 1px solid #263241; border-radius: 8px; padding: 1rem; }}
  .card .num {{ font-size: 1.75rem; font-weight: 700; margin-top: 0.25rem; }}
  table {{ width: 100%; border-collapse: collapse; margin-top: 1rem; background: #131a22; border: 1px solid #263241; }}
  th, td {{ text-align: left; padding: 0.65rem 0.75rem; border-bottom: 1px solid #263241; font-size: 0.92rem; }}
  th {{ background: #18222d; color: #9fb0c3; }}
  .pass {{ color: #3fb950; font-weight: 700; }}
  .fail {{ color: #f85149; font-weight: 700; }}
  .muted {{ color: #8b949e; }}
</style>
</head>
<body>
  <h1>CrashAtlas Recovery Report</h1>
  <p class="muted">Engine under test: <strong>{engine}</strong></p>
  <div class="cards">
    <div class="card"><div class="muted">Scenarios Passed</div><div class="num">{passed} / {total}</div></div>
    <div class="card"><div class="muted">Acknowledged Writes / Run</div><div class="num">{acked}</div></div>
    <div class="card"><div class="muted">Overall Verdict</div><div class="num">{verdict}</div></div>
  </div>
  <h2>Fault Injection Matrix</h2>
  <table>
    <thead><tr><th>Scenario</th><th>Status</th><th>Recovered</th><th>Missing</th><th>Corrupted</th><th>Unexpected</th><th>Recovery Time</th><th>Notes</th></tr></thead>
    <tbody>
      {rows}
    </tbody>
  </table>
  <h2>Testing Limitations</h2>
  <ul>{lims}</ul>
</body>
</html>"#,
            engine = escape_html(&self.engine_name),
            passed = passed,
            total = total,
            acked = self.acked_records_per_scenario,
            verdict = if self.all_passed() { "PASS" } else { "FAIL" },
            rows = rows,
            lims = lims
        )
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Compare recovered rows with a known committed snapshot, including extra keys.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct RecoveryDiff {
    pub missing: Vec<String>,
    pub corrupted: Vec<String>,
    pub unexpected: Vec<String>,
}

impl RecoveryDiff {
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.corrupted.is_empty() && self.unexpected.is_empty()
    }
}

/// Use only at a known commit boundary. An ambiguous commit needs a separate oracle.
pub fn compare_recovery(
    expected: &BTreeMap<String, Vec<u8>>,
    actual: &BTreeMap<String, Vec<u8>>,
) -> RecoveryDiff {
    let mut diff = RecoveryDiff::default();
    for (key, value) in expected {
        match actual.get(key) {
            None => diff.missing.push(key.clone()),
            Some(v) if v != value => diff.corrupted.push(key.clone()),
            _ => {}
        }
    }
    diff.unexpected.extend(
        actual
            .keys()
            .filter(|k| !expected.contains_key(*k))
            .cloned(),
    );
    diff
}

/// Executes fault-injection suites against any [`StorageEngine`].
pub struct CrashRunner;

impl CrashRunner {
    pub fn run_suite<E: StorageEngine>(
        base_dir: &Path,
        config: SuiteConfig,
    ) -> Result<CrashReport, CrashError> {
        if config.scenarios.is_empty() || config.acked_records == 0 {
            return Err(CrashError::Engine(
                "Specify at least one scenario and record".into(),
            ));
        }
        fs::create_dir_all(base_dir)?;
        // Never delete a caller's existing work directory.
        let mut attempt = 0u64;
        let work = loop {
            let path = base_dir.join(format!("run-{}-{attempt}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => attempt += 1,
                Err(e) => return Err(e.into()),
            }
        };
        let mut results = Vec::with_capacity(config.scenarios.len());

        for (idx, scenario) in config.scenarios.iter().enumerate() {
            let run_dir = work.join(format!("scenario_{idx}"));
            fs::create_dir(&run_dir)?;

            let mut expected = BTreeMap::new();
            {
                let mut engine = E::open(&run_dir)?;
                for i in 0..config.acked_records {
                    let k = format!("k_{i:04}");
                    let v = format!("payload_value_{i:04}_integrity_check").into_bytes();
                    engine.put_ack(&k, &v)?;
                    expected.insert(k, v);
                }
            }

            let log_path = E::primary_log_path(&run_dir);
            let note = inject_fault(&log_path, scenario)?;

            let start = Instant::now();
            let recovered = E::recover_all(&run_dir)?;
            let recovery_micros = start.elapsed().as_micros();

            let diff = compare_recovery(&expected, &recovered);
            let passed = diff.is_empty();
            results.push(ScenarioResult {
                scenario: scenario.clone(),
                label: scenario.label(),
                passed,
                acked_count: expected.len(),
                recovered_count: recovered.len(),
                missing_keys: diff.missing,
                corrupted_keys: diff.corrupted,
                unexpected_keys: diff.unexpected,
                recovery_micros,
                notes: note,
            });
        }

        Ok(CrashReport {
            engine_name: E::name().to_string(),
            acked_records_per_scenario: config.acked_records,
            results,
            limitations: vec![
                "The bit flip damages committed data. A CRC can detect that damage but cannot restore the missing record.".into(),
                "Userspace byte-level fault injection; does not model kernel/controller write-reordering across separate fsync barriers.".into(),
                "Evaluates single-process crash-and-recover cycles rather than concurrent multi-writer contention.".into(),
            ],
        })
    }
}

fn inject_fault(log_path: &Path, scenario: &FaultScenario) -> Result<String, CrashError> {
    if matches!(
        scenario,
        FaultScenario::TornTailWrite { keep_bytes: 0 }
            | FaultScenario::TrailingZeroPad { zero_bytes: 0 }
            | FaultScenario::CorruptUnackedAppend { garbage_bytes: 0 }
    ) {
        return Err(CrashError::Engine("Cannot append zero bytes".into()));
    }
    match scenario {
        FaultScenario::CleanShutdown => Ok("No fault injected.".into()),
        FaultScenario::TornTailWrite { keep_bytes } => {
            let mut file = OpenOptions::new().read(true).write(true).open(log_path)?;
            let len = file.metadata()?.len();
            // Append an incomplete partial frame after all acked records
            file.seek(SeekFrom::End(0))?;
            let partial = vec![0xAAu8; *keep_bytes];
            file.write_all(&partial)?;
            file.sync_all()?;
            Ok(format!(
                "Appended {keep_bytes}B partial frame after {len}B durable prefix."
            ))
        }
        FaultScenario::BitFlipLastFrame { offset_from_end } => {
            let mut data = fs::read(log_path)?;
            if (1..=data.len()).contains(offset_from_end) {
                let idx = data.len() - offset_from_end;
                data[idx] ^= 1;
                fs::write(log_path, data)?;
                Ok(format!("Flipped one bit at -{offset_from_end}B from EOF."))
            } else {
                Err(CrashError::Engine(
                    "Offset must be within 1..=file length".into(),
                ))
            }
        }
        FaultScenario::TrailingZeroPad { zero_bytes } => {
            let mut file = OpenOptions::new().append(true).open(log_path)?;
            file.write_all(&vec![0u8; *zero_bytes])?;
            file.sync_all()?;
            Ok(format!("Appended {zero_bytes} zero bytes at EOF."))
        }
        FaultScenario::CorruptUnackedAppend { garbage_bytes } => {
            let mut file = OpenOptions::new().append(true).open(log_path)?;
            file.write_all(&vec![0x5Au8; *garbage_bytes])?;
            file.sync_all()?;
            Ok(format!("Appended {garbage_bytes}B unacknowledged garbage."))
        }
    }
}

/// Built-in CRC32-framed reference WAL engine for self-testing & benchmarking.
/// Frame layout: `[u32 key_len][u32 val_len][u32 crc32][key_bytes][val_bytes]` (little-endian).
pub struct ReferenceWalEngine {
    file: File,
}

impl StorageEngine for ReferenceWalEngine {
    fn name() -> &'static str {
        "ReferenceCrc32Wal"
    }

    fn open(dir: &Path) -> Result<Self, CrashError> {
        let path = Self::primary_log_path(dir);
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self { file })
    }

    fn put_ack(&mut self, key: &str, value: &[u8]) -> Result<(), CrashError> {
        let kb = key.as_bytes();
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(kb);
        hasher.update(value);
        let crc = hasher.finalize();

        self.file.write_all(&(kb.len() as u32).to_le_bytes())?;
        self.file.write_all(&(value.len() as u32).to_le_bytes())?;
        self.file.write_all(&crc.to_le_bytes())?;
        self.file.write_all(kb)?;
        self.file.write_all(value)?;
        self.file.sync_data()?;
        Ok(())
    }

    fn primary_log_path(dir: &Path) -> PathBuf {
        dir.join("wal.log")
    }

    fn recover_all(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, CrashError> {
        let path = Self::primary_log_path(dir);
        let mut out = BTreeMap::new();
        if !path.exists() {
            return Ok(out);
        }
        let mut buf = Vec::new();
        File::open(path)?.read_to_end(&mut buf)?;

        let mut pos = 0usize;
        while pos + 12 <= buf.len() {
            let klen = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap()) as usize;
            let vlen = u32::from_le_bytes(buf[pos + 4..pos + 8].try_into().unwrap()) as usize;
            let expected_crc = u32::from_le_bytes(buf[pos + 8..pos + 12].try_into().unwrap());
            pos += 12;

            if klen == 0 || pos.saturating_add(klen).saturating_add(vlen) > buf.len() {
                break;
            }
            let key_bytes = &buf[pos..pos + klen];
            let val_bytes = &buf[pos + klen..pos + klen + vlen];
            let mut hasher = crc32fast::Hasher::new();
            hasher.update(key_bytes);
            hasher.update(val_bytes);
            if hasher.finalize() != expected_crc {
                break;
            }
            let key = String::from_utf8_lossy(key_bytes).into_owned();
            out.insert(key, val_bytes.to_vec());
            pos += klen + vlen;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_reports_each_kind_of_mismatch() {
        let expected = BTreeMap::from([("a".into(), vec![1]), ("b".into(), vec![2])]);
        let actual = BTreeMap::from([("b".into(), vec![3]), ("c".into(), vec![4])]);
        let diff = compare_recovery(&expected, &actual);
        assert_eq!(diff.missing, ["a"]);
        assert_eq!(diff.corrupted, ["b"]);
        assert_eq!(diff.unexpected, ["c"]);
        assert!(!diff.is_empty());
    }

    #[test]
    fn invalid_offsets_do_not_count_as_tests() {
        let dir = std::env::temp_dir().join(format!("atlas-offset-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("test.log");
        let flip = |offset_from_end| {
            inject_fault(&path, &FaultScenario::BitFlipLastFrame { offset_from_end })
        };
        assert!(flip(1).is_err());
        fs::write(&path, [0u8]).unwrap();
        assert!(flip(0).is_err());
        assert!(flip(2).is_err());
        flip(1).unwrap();
        assert_eq!(fs::read(path).unwrap(), [1]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reference_wal_reports_loss_of_a_damaged_acknowledged_frame() {
        let dir = std::env::temp_dir().join(format!(
            "crash_atlas_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let saved = dir.join("scenario_0/user-data");
        fs::create_dir_all(saved.parent().unwrap()).unwrap();
        fs::write(&saved, "untouched").unwrap();
        let report =
            CrashRunner::run_suite::<ReferenceWalEngine>(&dir, SuiteConfig::default()).unwrap();
        assert_eq!(fs::read_to_string(saved).unwrap(), "untouched");
        assert!(!report.all_passed());
        assert_eq!(report.results[2].missing_keys, ["k_0024"]);
        assert_eq!(report.results.iter().filter(|r| r.passed).count(), 4);
        let html = report.render_html();
        assert!(html.contains("ReferenceCrc32Wal"));
        assert!(html.contains("PASS"));
        let _ = fs::remove_dir_all(&dir);
    }
}
