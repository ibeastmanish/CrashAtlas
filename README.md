# CrashAtlas

Compare recovered key/value rows with the acknowledged snapshot. The reference log explicitly shows the difference between detecting damage and recovering a lost record.

## Run the five local file checks

```sh
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
cargo run --locked -- --out-dir ./sample-report
```

Open `sample-report/report.html` or read `report.json` for key-level differences. The CLI writes reports even when a scenario fails. For automation, use `CrashReport::all_passed()` or inspect each JSON result. Each run creates a fresh subdirectory inside `work/`. Reports at the same output path are overwritten. Use a dedicated temporary directory.

| Scenario | Operation on a disposable log after closing the writer | Expected reference result |
|---|---|---|
| CleanShutdown | Reopen unchanged | Pass |
| TornTailWrite | Append a short synthetic fragment | Pass |
| BitFlipLastFrame | Flip one bit in committed data | Fail, last acknowledged row missing |
| TrailingZeroPad | Append zero bytes | Pass |
| CorruptUnackedAppend | Append nonzero garbage | Pass |

The reference CRC detects a damaged record and discards the unreadable tail. Without redundancy it cannot repair it. A **4/5 result** here exposes real data loss under deliberate corruption. The runner never excuses a missing acknowledged key. Invalid offsets and missing injection files return errors. The fragment and garbage tests use synthetic suffixes, not actual partly completed transactions. No test simulates a physical loss of power.

## Two-engine process check

From the repository checkout with a current stable Rust toolchain, run

```sh
cargo test --locked --manifest-path external-check/Cargo.toml
cargo run --locked --manifest-path external-check/Cargo.toml > engine-results.json
```

This separate development harness links CrashAtlas via a path dependency. It exercises redb and SQLite (rusqlite with bundled SQLite, WAL and FULL synchronous writes) using their own transaction APIs. At a pipe barrier after eight acknowledged commits, a parent process either allows clean exit, terminates the writer, or terminates it while a ninth write is still uncommitted. Each of the six combinations runs ten times in separate temporary directories. The parent checks every recovered key and value via `crash_atlas::compare_recovery`. Missing, altered and unexpected rows fail the run. The helper exits unsuccessfully on any mismatch or engine error. Run it through the commands above, never by calling its private writer mode yourself.

These are deterministic checkpoints, not random crashes during commit, physical power cuts or proof of durability. Exact snapshot comparison is valid only when the commit boundary is known. The harness lives in the repository so downstream users of the crate do not need either engine.

## Integrate another engine

For file mutation tests implement `StorageEngine` with `name`, `open`, `put_ack`, `primary_log_path` and `recover_all`. Use only a dedicated file beneath the provided run directory. Choose scenarios appropriate for that file format. Run `CrashRunner::run_suite::<YourEngine>(&dir, config)`. For process-level checks use the standalone harness pattern and the shared snapshot comparison instead. Never point a probe at live data.

## License

MIT OR Apache-2.0
