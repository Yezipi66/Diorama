//! What placeholder rendering costs, measured rather than argued.
//!
//! Run it:
//!
//! ```text
//! cargo run --release --example placeholder_bench -p dio_core
//! ```
//!
//! # Why this exists
//!
//! The worry it answers is a real one: a long-running save accumulates a very
//! large memory base, and nobody wants recall to stall while it renders. The
//! answer this example is built to make visible is that rendering is not
//! proportional to the size of that base at all -- it happens *after* recall,
//! so its input is the recall window (the prompt's character-memory slot),
//! not the library.
//!
//! That is an argument. This file replaces it with a number.
//!
//! # What it does not measure
//!
//! - **Loading the cast.** [`dio_app::cards::CardLibrary::load_dir`] reads a
//!   directory and parses every card. That is real I/O and it must happen
//!   once per session, never per turn. This example holds one cast for the
//!   whole run, which is exactly the discipline the wiring has to follow.
//! - **Re-embedding.** Changing a name or the tombstone word invalidates
//!   vectors, and rebuilding them *is* proportional to the whole library.
//!   That is a batch job, and it is not this code path.
//!
//! # How to read it
//!
//! `N` is how many memories are rendered in one pass. The honest number for
//! a single conversational turn is the smallest one; the larger passes exist
//! to show the cost is linear and to leave room for the slot budget to grow.
//! Each figure is the best of several passes -- the fastest run is the one
//! least polluted by whatever else the machine was doing.

use std::collections::BTreeMap;
use std::hint::black_box;
use std::time::{Duration, Instant};

use dio_core::placeholder::{expand, mentions, stripped_len};
use dio_core::{CharacterId, NameSource};

/// How many characters exist on file. A cast is hundreds, not millions:
/// lookup is `O(log cast)` and this is the log that gets taken.
const CAST_SIZE: usize = 200;

/// Passes per measurement. The best one is reported.
const PASSES: usize = 5;

/// A cast held in memory, which is the only way it should ever be consulted.
struct Cast {
    names: BTreeMap<CharacterId, String>,
}

impl NameSource for Cast {
    fn name_of(&self, id: &CharacterId) -> Option<&str> {
        self.names.get(id).map(String::as_str)
    }
}

fn build_cast(size: usize) -> Cast {
    // Two- and three-character names, because name length is part of the
    // output length and the output length is part of the cost.
    let surnames = ["苏", "陆", "林", "沈", "顾", "谢", "江", "温"];
    let givens = ["晚", "迟", "遥", "岸", "知许", "长安"];
    let names = (0..size)
        .map(|i| {
            let id = CharacterId::new(format!("char_{i:08}"));
            let name = format!(
                "{}{}",
                surnames[i % surnames.len()],
                givens[i % givens.len()]
            );
            (id, name)
        })
        .collect();
    Cast { names }
}

/// Memories shaped like the ones this project actually stores: short prose,
/// several identities, no first or second person.
fn corpus(n: usize) -> Vec<String> {
    // Two- and three-character names, because name length is part of the
    // output length and the output length is part of the cost. The same
    // table `build_cast` uses, so the name in a body is the name the cast
    // holds.
    let surnames = ["苏", "陆", "林", "沈", "顾", "谢", "江", "温"];
    let givens = ["晚", "迟", "遥", "岸", "知许", "长安"];
    let name_of = |i: usize| {
        format!(
            "{}{}",
            surnames[i % surnames.len()],
            givens[i % givens.len()]
        )
    };
    (0..n)
        .map(|i| {
            let a = i % CAST_SIZE;
            let b = (i * 7 + 3) % CAST_SIZE;
            let c = (i * 13 + 5) % CAST_SIZE;
            let d = (i * 29 + 11) % CAST_SIZE;
            // The one spelling: id first, the name beside it. The name is
            // the cast's, and it is what the reader resolves by — so the
            // benchmark measures the same shape a real body has.
            format!(
                "{{{{char_{a:08}:{}}}}}在{{{{char_{b:08}:{}}}}}的院子里，\
当着{{{{char_{c:08}:{}}}}}的面，把{{{{char_{d:08}:{}}}}}那年冬天说过的话又说了一遍。",
                name_of(a),
                name_of(b),
                name_of(c),
                name_of(d),
            )
        })
        .collect()
}

/// The same bodies with no placeholders at all: isolates the scan from the
/// substitution, so a slow result can be blamed on the right half.
fn plain_corpus(n: usize) -> Vec<String> {
    (0..n)
        .map(|i| {
            format!("苏晚在陆迟的院子里，当着林遥的面，把顾岸那年冬天说过的话又说了一遍。（{i}）")
        })
        .collect()
}

fn best_of<F: FnMut() -> usize>(mut pass: F) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..PASSES {
        let start = Instant::now();
        let sink = pass();
        let elapsed = start.elapsed();
        black_box(sink);
        if elapsed < best {
            best = elapsed;
        }
    }
    best
}

fn report(label: &str, n: usize, elapsed: Duration) {
    let total_ms = elapsed.as_secs_f64() * 1_000.0;
    let each_us = elapsed.as_secs_f64() * 1_000_000.0 / n as f64;
    println!("  {label:<28} N={n:<6}  总计 {total_ms:>9.3} ms   单条 {each_us:>8.3} µs");
}

fn main() {
    if cfg!(debug_assertions) {
        println!(
            "⚠ 这是 debug 构建，数字没有意义。\
             请用: cargo run --release --example placeholder_bench -p dio_core\n"
        );
    }

    let cast = build_cast(CAST_SIZE);
    let empty = Cast {
        names: BTreeMap::new(),
    };
    let target = CharacterId::new("char_00000007");

    println!("placeholder bench — 渲染成本，量出来的");
    println!("cast {CAST_SIZE} 张卡；每条记忆 4 个占位符；每项取 {PASSES} 次中最快的一次\n");

    println!("渲染（expand，全员在册）—— 这是召回后进 prompt 的那一步:");
    for n in [80usize, 800, 8_000, 80_000] {
        let bodies = corpus(n);
        let elapsed = best_of(|| {
            bodies
                .iter()
                .map(|b| expand(b, &cast).expect("bench corpus is well formed").len())
                .sum()
        });
        report("expand", n, elapsed);
    }

    println!("\n渲染（expand，全员墓碑）—— 卡全撕了的最坏情况:");
    for n in [80usize, 8_000] {
        let bodies = corpus(n);
        let elapsed = best_of(|| {
            bodies
                .iter()
                .map(|b| {
                    expand(b, &empty)
                        .expect("bench corpus is well formed")
                        .len()
                })
                .sum()
        });
        report("expand/tombstoned", n, elapsed);
    }

    println!("\n扫描（无占位符）—— 把扫描和替换分开看:");
    for n in [80usize, 8_000] {
        let bodies = plain_corpus(n);
        let elapsed = best_of(|| {
            bodies
                .iter()
                .map(|b| expand(b, &cast).expect("plain text is well formed").len())
                .sum()
        });
        report("expand/no-placeholders", n, elapsed);
    }

    println!("\n删除预览用的两个判据 —— 它们跑在 LIKE 命中集上，不是全库:");
    for n in [80usize, 8_000] {
        let bodies = corpus(n);
        let elapsed = best_of(|| {
            bodies
                .iter()
                .map(|b| {
                    let short = stripped_len(b).expect("well formed") < 10;
                    let hit = mentions(b, &target).expect("well formed");
                    usize::from(short && hit)
                })
                .sum()
        });
        report("stripped_len + mentions", n, elapsed);
    }

    println!(
        "\n参照：一次 LLM 调用通常在 200–2000 ms。渲染要成为瓶颈，\n\
         得先比这条线慢，而这份输出说了它慢没慢。"
    );
}
