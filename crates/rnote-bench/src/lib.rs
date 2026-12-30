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

/// The text that the app bench's agent replaces, once in the long note.
pub const AGENT_OLD: &str = "Agent target line.";
/// What the agent writes in its place; the app waits for it.
pub const AGENT_NEW: &str = "Agent edited line.";

/// A note of exactly `lines` lines, in paragraphs of four lines, with `AGENT_OLD` once
/// near the top, so an edit there and one in the middle are in different blocks.
pub fn long_note(lines: usize) -> String {
    let mut text = format!("# Long note\n\n{AGENT_OLD}\n\n");
    for i in 4..lines {
        if i % 5 == 4 {
            text.push('\n');
        } else {
            text.push_str(&format!(
                "Line {i} of a long note, with **marks** and a [[n{i}]].\n"
            ));
        }
    }
    text
}

/// [`long_note`] with a canvas block of `marks` marks every 40 lines. A script draws the
/// marks of every second block.
pub fn plot_note(lines: usize, marks: usize) -> String {
    let block = |draw: &str| {
        format!(
            "\n```canvas\n\
             const rows = Array.from({{ length: {marks} }}, (_, i) => \
             ({{ x: i % 200, y: Math.floor(i / 200), v: Math.sin(i) }}));\n\
             canvas.plot(rect(rows, {{ x: \"x\", y: \"y\", fill: \"v\"{draw} }}));\n```\n"
        )
    };
    let plain = block("");
    let own = block(
        ", *draw(box) { yield shape(box, { fill: gradient(box.color, \"#page\"), round: 2 }); }",
    );
    let mut text = String::new();
    for (i, line) in long_note(lines).lines().enumerate() {
        text.push_str(line);
        text.push('\n');
        if i % 40 == 24 {
            text.push_str(if i % 80 == 24 { &own } else { &plain });
        }
    }
    text
}

/// The equations and the `query` tables of [`blocks_note`].
pub const EQUATIONS: usize = 30;
pub const TABLES: usize = 3;

/// A note of [`EQUATIONS`] closed `$$` blocks and [`TABLES`] `query` tables. The lines to
/// type at start with `Line `.
pub fn blocks_note() -> String {
    let every = EQUATIONS / TABLES;
    let mut text = String::from("# Blocks\n\n");
    for i in 0..EQUATIONS {
        text.push_str(&format!(
            "Line {i} of a note with **blocks**.\n\n\
             $$\n\\frac{{a_{{{i}}} + b^2}}{{\\sqrt{{c}}}} = \\sum_{{k=1}}^{{n}} x_k^{{{i}}}\n$$\n\n"
        ));
        if i % every == every / 2 {
            text.push_str(&format!(
                "```query\ntag:t{}\ncolumns: title\nlimit: 4\n```\n\n",
                i / every
            ));
        }
    }
    text
}

/// One list of `items` items, five levels deep.
pub fn list_note(items: usize) -> String {
    let item = |i: usize| format!("{}- Item {i} with [[Link {i}]]\n", "  ".repeat(i % 5));
    (0..items).map(item).collect()
}

/// [`long_note`] with one secret part in the middle, which nothing opens.
pub fn secret_note(lines: usize) -> String {
    let armor = include_str!("../../rnote-seal/tests/armor_scrypt.txt");
    let mut text = String::new();
    for (i, line) in long_note(lines).lines().enumerate() {
        if i == lines / 2 {
            text.push_str(&format!("\n```secret\n{}\n```\n\n", armor.trim_end()));
        }
        text.push_str(line);
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blocks_note_closes_its_blocks() {
        let t = blocks_note();
        assert_eq!(t.lines().filter(|l| *l == "$$").count(), 2 * EQUATIONS);
        assert_eq!(t.matches("```query\n").count(), TABLES);
        assert_eq!(t.lines().filter(|l| *l == "```").count(), TABLES);
    }

    #[test]
    fn the_secret_note_has_one_valid_part() {
        assert_eq!(rnote_core::secret_parts(&secret_note(10_000)).len(), 1);
    }

    #[test]
    fn the_long_note_has_its_lines_and_one_target() {
        let t = long_note(10_000);
        assert_eq!(t.lines().count(), 10_000);
        assert_eq!(t.matches(AGENT_OLD).count(), 1);
        assert!(t.contains("\n\nLine 5 "));
    }
}
