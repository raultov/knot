//! Criterion benchmarks for token_tree nested macro extraction performance.
//!
//! These benchmarks verify the O(N) Substring Skipping optimization for deeply nested
//! token_tree nodes. Without the optimization, extraction time grows exponentially with
//! nesting depth due to redundant string allocations and `::` pattern matching.
//!
//! Run with: cargo bench --bench token_tree_bench

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use knot::pipeline::parser::{ParseConfig, parse_files};
use std::hint::black_box;
use std::path::PathBuf;

fn generate_nested_macro_code(depth: usize) -> String {
    let mut code = String::from("fn test() {\n    ");
    let mut current = String::from("MyType::new()");
    for _ in 0..depth {
        current = format!("vec![{}]", current);
    }
    code.push_str(&current);
    code.push_str(";\n}\n");
    code
}

fn criterion_benchmark(c: &mut Criterion) {
    let mut group = c.benchmark_group("token_tree_nested");

    let depths: Vec<usize> = vec![1, 5, 10, 20, 50, 100];
    let dir = tempfile::tempdir().expect("temporary directory");
    let config = ParseConfig {
        repo_root: dir.path().to_path_buf(),
        ..ParseConfig::default()
    };

    for depth in depths {
        let file: PathBuf = dir.path().join(format!("nested_{depth}.rs"));
        std::fs::write(&file, generate_nested_macro_code(depth)).expect("write the source");
        group.bench_with_input(BenchmarkId::from_parameter(depth), &depth, |b, _| {
            b.iter(|| parse_files(black_box(std::slice::from_ref(&file)), &config));
        });
    }

    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default().sample_size(20);
    targets = criterion_benchmark
}
criterion_main!(benches);
