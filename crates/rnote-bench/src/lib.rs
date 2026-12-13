//! Shared parts of the rnote benchmarks: a vault generator.

use std::fs;
use std::io;
use std::path::Path;

const WORDS: &[&str] = &[
    "alpha",
    "beta",
    "gamma",
    "delta",
    "storage",
    "metadata",
    "burst",
    "buffer",
    "checkpoint",
    "aggregation",
    "stall",
    "bandwidth",
    "trace",
    "kernel",
    "page",
    "cache",
    "write",
    "read",
    "latency",
    "queue",
    "node",
    "rank",
    "file",
    "open",
    "close",
    "sync",
    "flush",
    "lock",
];

/// A small fixed-seed generator, so every run builds the same vault.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Writes `n` notes of about 1.75 KB each in 100 folders, with links and tags.
pub fn gen_vault(root: &Path, n: usize) -> io::Result<()> {
    let mut rng = Lcg(42);
    let mut text = String::with_capacity(4096);
    for i in 0..n {
        let dir = root.join(format!("f{:03}", i % 100));
        if i < 100 {
            fs::create_dir_all(&dir)?;
        }
        text.clear();
        text.push_str(&format!("---\ntags: [t{}]\n---\n# Note {i}\n\n", i % 50));
        for line in 0..20 {
            for _ in 0..12 {
                text.push_str(WORDS[rng.below(WORDS.len())]);
                text.push(' ');
            }
            if line % 5 == 0 {
                text.push_str(&format!("[[n{}]] #topic/{}", rng.below(n), rng.below(30)));
            }
            text.push('\n');
        }
        fs::write(dir.join(format!("n{i}.md")), &text)?;
    }
    Ok(())
}
