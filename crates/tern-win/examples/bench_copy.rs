//! Times Windows' copy engine against the parallel copier on many small files.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::Instant;

use tern_win::ops::{self, Op};

fn tree(root: &Path, files: usize, bytes: usize) {
    for i in 0..files {
        let dir = root.join(format!("d{}", i % 20));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("f{i}.bin")), vec![i as u8; bytes]).unwrap();
    }
}

fn main() {
    let root = std::env::temp_dir().join(format!("tern-bench-{}", std::process::id()));
    for (files, bytes) in [(3000, 4096), (8, 32 << 20)] {
        let source = root.join("source");
        tree(&source, files, bytes);
        for round in 1..=2 {
            let (a, b) = (
                root.join(format!("win{round}")),
                root.join(format!("tern{round}")),
            );
            fs::create_dir_all(&a).unwrap();
            fs::create_dir_all(&b).unwrap();

            let start = Instant::now();
            let op = Op::Copy {
                items: vec![source.clone()],
                into: a.clone(),
            };
            assert!(ops::run(&op, 0, true).unwrap().finished);
            let windows = start.elapsed();

            let start = Instant::now();
            let plan = tern_core::fastcopy::plan(std::slice::from_ref(&source), &b).unwrap();
            tern_core::fastcopy::run(&plan, &AtomicUsize::new(0), &AtomicBool::new(false)).unwrap();
            let tern = start.elapsed();

            println!(
                "{files} x {} KB, round {round}: Windows {windows:.2?}  Tern {tern:.2?}",
                bytes / 1024
            );
            fs::remove_dir_all(&a).unwrap();
            fs::remove_dir_all(&b).unwrap();
        }
        fs::remove_dir_all(&source).unwrap();
    }
    fs::remove_dir_all(&root).unwrap();
}
