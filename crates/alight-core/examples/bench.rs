//! Index a folder into a throwaway library and print stage timings.
//! Usage: cargo run --release --example bench -- <media dir> <library dir> [--twice]

use std::path::PathBuf;

use alight_core::library::Library;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let media = PathBuf::from(&args[1]);
    let lib_dir = PathBuf::from(&args[2]);
    let runs = if args.iter().any(|a| a == "--twice") { 2 } else { 1 };
    let lib = Library::open(&lib_dir)?;
    if lib.roots()?.is_empty() {
        lib.add_root(&media)?;
    }
    for run in 0..runs {
        let started = std::time::Instant::now();
        assert!(lib.progress.try_start());
        lib.run_pipeline()?;
        lib.progress.finish();
        let snap = lib.progress.snapshot();
        println!("--- run {} ({:.1}s)", run + 1, started.elapsed().as_secs_f64());
        for l in snap.log {
            println!("{l}");
        }
        if let Some(e) = snap.last_error {
            println!("last error: {e}");
        }
    }
    Ok(())
}
