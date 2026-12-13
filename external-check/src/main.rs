// Standalone engine probes. They deliberately use only disposable files.
use redb::{Database, ReadableTable, TableDefinition};
use rusqlite::Connection;
use serde::Serialize;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const ITEMS: TableDefinition<u64, u64> = TableDefinition::new("items");
const N: u64 = 8;
fn ack_and_wait() -> Result<()> {
    println!("ready");
    io::stdout().flush()?;
    let mut cmd = String::new();
    io::stdin().read_line(&mut cmd)?;
    if cmd.trim() != "close" {
        return Err("parent closed pipe".into());
    }
    Ok(())
}
fn writer(engine: &str, phase: &str) -> Result<()> {
    let path = "scratch.db";
    match engine {
        "redb" => {
            let db = Database::create(path)?;
            for k in 1..=N {
                let tx = db.begin_write()?;
                tx.open_table(ITEMS)?.insert(k, k * k)?;
                tx.commit()?;
            }
            if phase == "pending" {
                let tx = db.begin_write()?;
                tx.open_table(ITEMS)?.insert(N + 1, 12345)?;
                ack_and_wait()?;
                tx.abort()?;
            } else {
                ack_and_wait()?;
            }
        }
        "sqlite" => {
            let mut db = Connection::open(path)?;
            db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; CREATE TABLE items(k INTEGER PRIMARY KEY, v INTEGER NOT NULL);")?;
            for k in 1..=N {
                let tx = db.transaction()?;
                tx.execute("INSERT INTO items VALUES (?1, ?2)", (k, k * k))?;
                tx.commit()?;
            }
            if phase == "pending" {
                let tx = db.transaction()?;
                tx.execute("INSERT INTO items VALUES (?1, ?2)", (N + 1, 12345))?;
                ack_and_wait()?;
                tx.rollback()?;
            } else {
                ack_and_wait()?;
            }
        }
        _ => return Err("unknown engine".into()),
    }
    Ok(())
}
fn recover(engine: &str, path: &Path) -> Result<Vec<(u64, u64)>> {
    let mut rows = Vec::new();
    if engine == "redb" {
        let db = Database::open(path)?;
        let tx = db.begin_read()?;
        for row in tx.open_table(ITEMS)?.iter()? {
            let (k, v) = row?;
            rows.push((k.value(), v.value()));
        }
    } else {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let mut stmt = db.prepare("SELECT k,v FROM items ORDER BY k")?;
        for row in stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))? {
            rows.push(row?);
        }
    }
    Ok(rows)
}
fn snapshot(
    rows: impl IntoIterator<Item = (u64, u64)>,
) -> std::collections::BTreeMap<String, Vec<u8>> {
    rows.into_iter()
        .map(|(k, v)| (k.to_string(), v.to_le_bytes().to_vec()))
        .collect()
}

fn verify(rows: &[(u64, u64)]) -> bool {
    let expected = snapshot((1..=N).map(|k| (k, k * k)));
    let actual = snapshot(rows.iter().copied());
    rows.len() == actual.len() && crash_atlas::compare_recovery(&expected, &actual).is_empty()
}
fn trial(engine: &str, phase: &str) -> Result<bool> {
    let dir = tempfile::tempdir()?;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["writer", engine, phase])
        .current_dir(dir.path())
        .stdout(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()?;
    let mut line = String::new();
    io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)?;
    if line.trim() != "ready" {
        let _ = child.kill();
        child.wait()?;
        return Err("writer failed before barrier".into());
    }
    if phase == "clean" {
        writeln!(child.stdin.take().unwrap(), "close")?;
        if !child.wait()?.success() {
            return Err("writer failed on close".into());
        }
    } else {
        child.kill()?;
        let status = child.wait()?;
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if status.signal() != Some(9) {
                return Err("unexpected writer exit".into());
            }
        }
        #[cfg(not(unix))]
        if status.success() {
            return Err("unexpected clean exit".into());
        }
    }
    Ok(verify(&recover(engine, &dir.path().join("scratch.db"))?))
}
#[derive(Serialize)]
struct Report {
    engine: &'static str,
    phase: &'static str,
    trials: u32,
    passed: u32,
    commits_per_trial: u64,
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() == 4 && args[1] == "writer" {
        return writer(&args[2], &args[3]);
    }
    let mut reports = Vec::new();
    for engine in ["redb", "sqlite"] {
        for phase in ["clean", "committed", "pending"] {
            let trials = 10;
            let mut passed = 0;
            for _ in 0..trials {
                if trial(engine, phase)? {
                    passed += 1;
                }
            }
            reports.push(Report {
                engine,
                phase,
                trials,
                passed,
                commits_per_trial: N,
            });
        }
    }
    println!("{}", serde_json::to_string_pretty(&reports)?);
    if reports.iter().any(|r| r.passed != r.trials) {
        return Err("mismatch in recovered rows".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oracle_rejects_wrong_missing_and_extra_rows() {
        let mut rows: Vec<_> = (1..=N).map(|n| (n, n * n)).collect();
        assert!(verify(&rows));
        rows.push((N + 1, 12345));
        assert!(!verify(&rows));
        rows.pop();
        rows[0].1 += 1;
        assert!(!verify(&rows));
        rows[0].1 -= 1;
        rows.pop();
        assert!(!verify(&rows));
    }
}
