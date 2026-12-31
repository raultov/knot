//! The benchmark: a captured batch of each workload, replayed in every way
//! compared.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};

use crate::models::{CALL, MODELS, Pair, Variant, load_pair};
use crate::workloads::{self, SIZES, Workload, padding_share};

pub const DEFAULT_MINUTES: f64 = 11.0;
/// The fewest rounds a median is taken from, whatever the time given.
const MIN_ROUNDS: usize = 3;
/// Queries timed one at a time.
const SINGLE_QUERIES: usize = 200;

/// What a model replays, and its share of the time given: BGE-base takes
/// about four times as long per text, so it leaves out the sort on 8.0.0,
/// which gives the model the batches of 8.2.0.
struct Plan {
    model: &'static str,
    ways: Vec<Variant>,
    share: f64,
}

fn plans() -> [Plan; 2] {
    // Today's way first: the others are compared with it.
    let old = SIZES.map(Variant::Old);
    // A call holds one batch of 128: nothing to sort at that size.
    let sorted = [64, 32, 16].map(Variant::OldSorted);
    let new = SIZES.map(Variant::New);
    let alone = [Variant::Old(1)];
    [
        Plan {
            model: MODELS[0],
            ways: [&old[..], &sorted, &new, &alone].concat(),
            share: 0.25,
        },
        Plan {
            model: MODELS[1],
            ways: [&old[..], &new, &alone].concat(),
            share: 0.75,
        },
    ]
}

/// The share of a model's time each workload gets, in the order of the
/// file: a round of the mixed one takes about four times as long.
const WORKLOAD_SHARES: [f64; 2] = [0.8, 0.2];

/// `(median, minimum, maximum)`.
fn spread(samples: &[f64]) -> (f64, f64, f64) {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    (
        percentile(&sorted, 0.5),
        sorted[0],
        sorted[sorted.len() - 1],
    )
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() as f64 - 1.0) * p).round() as usize]
}

fn seconds(pair: &mut Pair, variant: Variant, texts: &[String]) -> Result<f64> {
    let start = Instant::now();
    let vectors = pair.embed(variant, texts)?;
    let elapsed = start.elapsed().as_secs_f64();
    drop(vectors);
    Ok(elapsed)
}

/// The seconds each way took in each round: `[way][round]`.
///
/// A round embeds the batch in every way, one after another, so that a
/// change of the machine's load falls on all of them. Each round starts with
/// the next one, so that none always follows the same.
fn time_rounds(
    pair: &mut Pair,
    ways: &[Variant],
    batch: &[String],
    budget: Duration,
) -> Result<Vec<Vec<f64>>> {
    // The arena of each side grows to its largest shape first.
    let start = Instant::now();
    for variant in [Variant::Old(CALL), Variant::New(CALL)] {
        seconds(pair, variant, batch)?;
    }
    let budget = budget.saturating_sub(start.elapsed());
    let mut times = vec![Vec::new(); ways.len()];
    let start = Instant::now();
    for round in 1.. {
        for step in 0..ways.len() {
            let at = (round + step) % ways.len();
            times[at].push(seconds(pair, ways[at], batch)?);
        }
        let next_ends = start.elapsed().mul_f64((round + 1) as f64 / round as f64);
        if round >= MIN_ROUNDS && next_ends > budget {
            break;
        }
    }
    Ok(times)
}

/// Times the first batch of `workload`, one call of the runner.
fn bench_workload(
    pair: &mut Pair,
    plan: &Plan,
    workload: &Workload,
    budget: Duration,
) -> Result<()> {
    let (number, texts) = workload
        .batches
        .first()
        .context("a workload without batches")?;
    let batch = pair.passages(texts);
    let lengths = pair.token_lengths(&batch)?;
    let real: usize = lengths.iter().sum();
    let times = time_rounds(pair, &plan.ways, &batch, budget)?;
    println!(
        "\n### {}, {} (batch {number}, {} texts, {real} tokens), {} rounds\n",
        plan.model,
        workload.name,
        batch.len(),
        times[0].len()
    );
    println!(
        "| Way | Padded tokens (padding) | ms per text | µs per padded token | Time against today's, by round |"
    );
    println!("|---|---|---|---|---|");
    for (way, samples) in plan.ways.iter().zip(&times) {
        let padded = way.padded_tokens(&lengths);
        let (mid, low, high) = spread(samples);
        let per_text = |seconds: f64| seconds * 1e3 / batch.len() as f64;
        let ratios: Vec<f64> = samples
            .iter()
            .zip(&times[0])
            .map(|(time, today)| time / today)
            .collect();
        let (ratio, best, worst) = spread(&ratios);
        println!(
            "| {way} | {padded} ({:.0}%) | {:.2} ({:.2}–{:.2}) | {:.0} | {ratio:.2} ({best:.2}–{worst:.2}) |",
            padding_share(real, padded),
            per_text(mid),
            per_text(low),
            per_text(high),
            mid * 1e6 / padded as f64,
        );
    }
    Ok(())
}

/// One query at a time, as every search embeds it: `(old, new)` in ms.
fn time_queries(pair: &mut Pair, queries: &[String]) -> Result<(Vec<f64>, Vec<f64>)> {
    let (mut old, mut new) = (Vec::new(), Vec::new());
    for query in queries {
        let one = std::slice::from_ref(query);
        old.push(seconds(pair, Variant::Old(1), one)? * 1000.0);
        new.push(seconds(pair, Variant::New(1), one)? * 1000.0);
    }
    old.sort_by(f64::total_cmp);
    new.sort_by(f64::total_cmp);
    Ok((old, new))
}

/// Times the models of `only`, both when it is empty, for about `minutes`
/// when both.
pub fn run(minutes: f64, only: &[&str]) -> Result<()> {
    let cache = crate::cache_dir()?;
    let environment = ort::init().build()?;
    let workloads = workloads::read()?;
    ensure!(
        workloads.len() == WORKLOAD_SHARES.len(),
        "{} workloads instead of {}",
        workloads.len(),
        WORKLOAD_SHARES.len()
    );
    let queries = crate::read_corpus()?;
    let threads = std::thread::available_parallelism()?;
    println!(
        "{threads} threads. Each round embeds one call of {CALL} texts in every way, interleaved; median (min–max) of the rounds. The last column divides the time of each round by that of the first way in the same round: below 1 is faster."
    );
    let mut single = Vec::new();
    for plan in plans() {
        if !only.is_empty() && !only.contains(&plan.model) {
            continue;
        }
        let mut pair = load_pair(plan.model, &cache, &environment, true)?;
        for (workload, share) in workloads.iter().zip(WORKLOAD_SHARES) {
            let budget = Duration::from_secs_f64(minutes * 60.0 * plan.share * share);
            bench_workload(&mut pair, &plan, workload, budget)?;
        }
        let texts: Vec<String> = queries
            .iter()
            .take(SINGLE_QUERIES)
            .map(|entry| pair.query(&entry.text))
            .collect();
        single.push((plan.model, time_queries(&mut pair, &texts)?));
    }
    println!("\n### One query at a time ({SINGLE_QUERIES} queries), ms\n");
    println!("| Model | 8.0.0 p50 | 8.2.0 p50 | 8.0.0 p95 | 8.2.0 p95 |");
    println!("|---|---|---|---|---|");
    for (model, (old, new)) in &single {
        println!(
            "| {model} | {:.2} | {:.2} | {:.2} | {:.2} |",
            percentile(old, 0.5),
            percentile(new, 0.5),
            percentile(old, 0.95),
            percentile(new, 0.95)
        );
    }
    Ok(())
}
