use crash_atlas::{CrashRunner, ReferenceWalEngine, SuiteConfig};
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let mut out_dir = PathBuf::from("crash-atlas-report");
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--out-dir" {
            if let Some(val) = args.next() {
                out_dir = PathBuf::from(val);
            }
        }
    }

    let work_dir = out_dir.join("work");
    let report = CrashRunner::run_suite::<ReferenceWalEngine>(&work_dir, SuiteConfig::default())
        .expect("CrashAtlas suite failed");

    fs::create_dir_all(&out_dir).expect("failed to create output directory");
    let json_path = out_dir.join("report.json");
    let html_path = out_dir.join("report.html");
    fs::write(&json_path, serde_json::to_string_pretty(&report).unwrap())
        .expect("failed to write report.json");
    fs::write(&html_path, report.render_html()).expect("failed to write report.html");

    println!(
        "CrashAtlas finished: {}/{} scenarios passed -> {}",
        report.results.iter().filter(|r| r.passed).count(),
        report.results.len(),
        html_path.display()
    );
}
