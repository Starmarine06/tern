//! Indexes real drives and times some searches. Prints counts and times only,
//! never file names.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::Instant;

use tern_core::search::{Index, Query};

fn main() {
    let roots: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let file = std::env::temp_dir().join("tern-bench-index.bin");
    for round in 1..=1 {
        let start = Instant::now();
        let index = Index::build(&roots, &AtomicUsize::new(0), &AtomicBool::new(false));
        println!(
            "round {round}: {} items in {:.1?}, {} MB",
            index.len(),
            start.elapsed(),
            index.bytes() >> 20
        );
        let start = Instant::now();
        index.save(&file).unwrap();
        let written = std::fs::metadata(&file).unwrap().len() >> 20;
        println!("saved {written} MB in {:.2?}", start.elapsed());
        let start = Instant::now();
        let index = Index::load(&file).unwrap();
        println!("loaded {} items in {:.2?}", index.len(), start.elapsed());
        std::fs::remove_file(&file).unwrap();
        if round == 1 {
            for text in ["report", "a", "ext:pdf", "cargo toml", "zzzznothing"] {
                let query = Query::parse(text).unwrap();
                let start = Instant::now();
                let found = index.find(&query, false, None, 1000);
                println!(
                    "  {text:<12} {:>4} results in {:.1?}",
                    found.len(),
                    start.elapsed()
                );
            }
        }
    }
}
