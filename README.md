# CrashAtlas

**CrashAtlas** is an open-source crash-consistency and recovery testing platform for storage engines, write-ahead logs (WALs), and embedded key-value stores.

> **Scope & Limitations (Transparent):** CrashAtlas simulates process termination, torn writes, trailing garbage, and mid-record corruption at the file/byte-image level in userspace. It does **not** replace kernel-level block-layer fault injection (e.g. `dm-flakey` / QEMU power-cut) for testing hardware disk-controller reordering.

## What CrashAtlas Tests

1. **Acknowledged-Write Durability:** Any write acknowledged before a simulated crash MUST survive recovery intact.
2. **Atomic Prefix Recovery:** Unacknowledged / in-flight writes may either succeed completely or be rolled back cleanly, but MUST NEVER produce half-written/corrupted state.
3. **Fault Injection Matrix:**
   - `CleanShutdown` — baseline recovery after normal close
   - `TornTailWrite { keep_bytes }` — power loss mid-append leaving a truncated frame
   - `BitFlipCorruption { offset_from_end }` — silent storage corruption in the last record
   - `TrailingZeroPad { zero_bytes }` — pre-allocated unwritten blocks after crash
   - `OutOfOrderDoubleCrash` — crash during recovery itself
4. **Reproducible Reports:** Outputs machine-readable JSON (`CrashReport`) and a self-contained HTML visualization (`render_html_report`) with pass/fail matrix, durability metrics, and exact seed/scenario parameters.

## Testing Your Own Storage Engine

Implement the `StorageEngine` trait (3 methods: `open`, `put_ack`, `recover_all`) and pass it to `CrashRunner::run_suite`:

```rust
use crash_atlas::{CrashRunner, ReferenceWalEngine, SuiteConfig};

let dir = std::env::temp_dir().join("crash_atlas_doc");
let report = CrashRunner::run_suite::<ReferenceWalEngine>(&dir, SuiteConfig::default()).unwrap();
assert!(report.all_passed());
let _ = std::fs::remove_dir_all(&dir);
```

## CLI Usage

```bash
cargo run -- --out-dir ./crash-atlas-report
```

Generates `report.json` and `report.html` in `./crash-atlas-report`.

## License

Dual-licensed under `MIT OR Apache-2.0`.
