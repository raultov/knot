//! The benchmark: a call of each workload, replayed in every way compared.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use knot::pipeline::runner::MAX_INFERENCE_BATCH;

use crate::models::{CALL, MODELS, Pair, SHIPPED, Variant, load_pair};
use crate::workloads::{self, SIZES, Workload, padding_share};

pub const DEFAULT_MINUTES: f64 = 11.0;
/// The fewest rounds a median is taken from, whatever the time given.
const MIN_ROUNDS: usize = 3;
/// Queries timed one at a time.
const SINGLE_QUERIES: usize = 200;
/// Long enough for the threads of a session to stop spinning: what is timed
/// next would share the cores with them.
const QUIET: Duration = Duration::from_millis(50);

/// What a model replays, and its share of the time given: BGE-base takes
/// about four times as long per text.
struct Plan {
    model: &'static str,
    ways: Vec<Variant>,
    share: f64,
}

fn plans() -> [Plan; 2] {
    // Today's way first: the others are compared with it.
    let ways = [
        &[SHIPPED, Variant::Old(32)][..],
        &SIZES.map(Variant::New),
        &[Variant::Spinning(MAX_INFERENCE_BATCH)],
        &[Variant::Old(1)],
    ]
    .concat();
    let [small, large] = MODELS;
    let plan = |model, share| Plan {
        model,
        ways: ways.clone(),
        share,
    };
    [plan(small, 0.25), plan(large, 0.75)]
}

/// The share of a model's time each workload gets, in the order of
/// [`workloads::read`]: a round of the mixed one takes the longest.
const WORKLOAD_SHARES: [f64; 3] = [0.5, 0.15, 0.35];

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
    std::thread::sleep(QUIET);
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
    // The arena of each session grows to its largest shape first.
    let start = Instant::now();
    for variant in [Variant::Old(32), Variant::New(CALL), Variant::Spinning(32)] {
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
        "| Way | Padded tokens (padding), batches | ms per text | µs per padded token | Time against today's, by round |"
    );
    println!("|---|---|---|---|---|");
    for (way, samples) in plan.ways.iter().zip(&times) {
        let batches = way.batches(&lengths);
        let padded = batches.iter().sum();
        let (mid, low, high) = spread(samples);
        let per_text = |seconds: f64| seconds * 1e3 / batch.len() as f64;
        let ratios: Vec<f64> = samples
            .iter()
            .zip(&times[0])
            .map(|(time, today)| time / today)
            .collect();
        let (ratio, best, worst) = spread(&ratios);
        println!(
            "| {way} | {padded} ({:.0}%), {} | {:.2} ({:.2}–{:.2}) | {:.0} | {ratio:.2} ({best:.2}–{worst:.2}) |",
            padding_share(real, padded),
            batches.len(),
            per_text(mid),
            per_text(low),
            per_text(high),
            mid * 1e6 / padded as f64,
        );
    }
    Ok(())
}

/// The ways a search embeds its query.
const QUERY_WAYS: [Variant; 3] = [Variant::Old(1), Variant::New(1), Variant::Spinning(1)];

/// One query at a time, as every search embeds it: the ms of each way, sorted.
fn time_queries(pair: &mut Pair, queries: &[String]) -> Result<[Vec<f64>; 3]> {
    let mut times = [const { Vec::new() }; 3];
    for query in queries {
        for (way, times) in QUERY_WAYS.into_iter().zip(&mut times) {
            times.push(seconds(pair, way, std::slice::from_ref(query))? * 1000.0);
        }
    }
    for times in &mut times {
        times.sort_by(f64::total_cmp);
    }
    Ok(times)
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
        "{threads} threads. Each round embeds one call in every way, interleaved; median (min–max) of the rounds. The last column divides the time of each round by that of the first way in the same round: below 1 is faster."
    );
    let mut single = Vec::new();
    for plan in plans() {
        if !only.is_empty() && !only.contains(&plan.model) {
            continue;
        }
        let mut pair = load_pair(plan.model, &cache, &environment, true)?;
        pair.load_spinning(&cache, &environment)?;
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
    println!("\n### One query at a time ({SINGLE_QUERIES} queries), ms: p50 / p95\n");
    println!("| Model | 8.2.0 | 9.0.0 | 9.0.0, spinning |\n|---|---|---|---|");
    for (model, times) in &single {
        print!("| {model} |");
        for times in times {
            let [p50, p95] = [0.5, 0.95].map(|p| percentile(times, p));
            print!(" {p50:.2} / {p95:.2} |");
        }
        println!();
    }
    Ok(())
}
