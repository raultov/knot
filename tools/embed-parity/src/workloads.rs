//! The calls embedded as they are: those captured, what the runner passed to
//! the embedder in the order the parser delivered the entities and with their
//! duplicates, and one of long texts.

use std::path::Path;

use anyhow::{Context, Result, anyhow};
use knot::models::ParsedEntity;
use serde_json::json;

use crate::models::{CALL, MAX_TEXT_TOKENS, MODELS, Pair, SHIPPED, Variant, load_pair};

/// Calls of one kind.
pub struct Workload {
    pub name: String,
    /// The number of each batch in its run, and its texts.
    pub batches: Vec<(u64, Vec<String>)>,
}

/// The inference batches compared.
pub const SIZES: [usize; 4] = [CALL, 64, 32, 16];
/// The texts of the call of long ones: two batches of what knot 1.41 ran.
const LONG_TEXTS: usize = 32;

pub fn read() -> Result<Vec<Workload>> {
    let mut workloads: Vec<Workload> = Vec::new();
    for line in crate::read_lines(&crate::data_path("EMBED_PARITY_BATCHES", "batches.jsonl"))? {
        if let Some(text) = line.as_str() {
            let batch = workloads.last_mut().and_then(|w| w.batches.last_mut());
            batch
                .context("a text before any batch")?
                .1
                .push(text.to_owned());
            continue;
        }
        let name = crate::field(&line, "workload")?;
        let number = line["batch"].as_u64().context("a line without `batch`")?;
        if workloads.last().is_none_or(|w| w.name != name) {
            workloads.push(Workload {
                name,
                batches: Vec::new(),
            });
        }
        let workload = workloads.last_mut().context("no workload")?;
        workload.batches.push((number, Vec::new()));
    }
    workloads.push(Workload {
        name: "long".to_string(),
        batches: vec![(1, long_texts())],
    });
    Ok(workloads)
}

/// Distinct texts that both models truncate: each fills the tokens of the
/// longest input, whatever the words.
fn long_texts() -> Vec<String> {
    (0..LONG_TEXTS)
        .map(|text| {
            let words = (0..MAX_TEXT_TOKENS).map(|word| format!("step {text} reads {word}"));
            words.collect::<Vec<_>>().join("; ")
        })
        .collect()
}

/// The entities of `repo` in the order the runner receives them: that in
/// which the parsing threads end, near the order of the paths.
pub fn parse(repo: &Path, threads: usize) -> Result<Vec<ParsedEntity>> {
    use knot::pipeline::parser::{ParseConfig, parse_files_stream};
    let repo_str = repo.to_str().context("the repository path is not UTF-8")?;
    let files = knot::pipeline::input::discover_files(repo_str, false)?;
    let cfg = ParseConfig {
        repo_root: repo.to_path_buf(),
        repo_name: "knot".to_string(),
        repo_path: Some(repo_str.to_string()),
        ..ParseConfig::default()
    };
    // The stream sends once every file is parsed: drain it meanwhile.
    let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
    let drain = std::thread::spawn(move || {
        let mut entities = Vec::new();
        while let Some(entity) = rx.blocking_recv() {
            entities.push(entity);
        }
        entities
    });
    parse_files_stream(&files, &cfg, tx, threads, None);
    let mut entities = drain
        .join()
        .map_err(|_| anyhow!("the drain thread panicked"))?;
    knot::pipeline::prepare::prepare_entities(&mut entities);
    Ok(entities)
}

/// Prints the batches of a full run on `repo` as the workload `name`: for
/// each a line with its number, then its texts. With `tokens`, only the
/// texts of so many tokens fill them.
///
/// No two captures are the same: the parsing threads end in another order.
pub fn print(repo: &Path, name: &str, tokens: Option<(usize, usize)>) -> Result<()> {
    let threads = std::thread::available_parallelism()?.get();
    let mut texts: Vec<String> = parse(repo, threads)?
        .into_iter()
        .map(|entity| entity.embed_text)
        .collect();
    if let Some((min, max)) = tokens {
        let environment = ort::init().build()?;
        let pair = load_pair(MODELS[0], &crate::cache_dir()?, &environment, true)?;
        let mut lengths = pair.token_lengths(&texts)?.into_iter();
        texts.retain(|_| lengths.next().is_some_and(|l| (min..=max).contains(&l)));
    }
    for (at, batch) in texts.chunks(CALL).enumerate() {
        println!("{}", json!({"workload": name, "batch": at + 1}));
        for text in batch {
            println!("{}", json!(text));
        }
    }
    Ok(())
}

/// The share of `padded` tokens that are padding.
pub fn padding_share(real: usize, padded: usize) -> f64 {
    100.0 * (1.0 - real as f64 / padded as f64)
}

/// Prints the real and the padded tokens of every call, and its inference
/// batches. The two models share a vocabulary, but knot has BGE match `[sep]` and the like as
/// one token, so their counts differ a little.
pub fn print_tokens() -> Result<()> {
    let environment = ort::init().build()?;
    let workloads = read()?;
    for model in MODELS {
        let pair = load_pair(model, &crate::cache_dir()?, &environment, true)?;
        for workload in &workloads {
            println!("### {model}, {}\n", workload.name);
            print_workload_tokens(&pair, workload)?;
        }
    }
    Ok(())
}

fn print_workload_tokens(pair: &Pair, workload: &Workload) -> Result<()> {
    let variants = [&[SHIPPED][..], &SIZES.map(Variant::New)].concat();
    print!("| Call | Tokens of a text: median (min–max) | Real tokens |");
    for variant in &variants {
        print!(" {variant} |");
    }
    println!("\n|---|---|---|{}", "---|".repeat(variants.len()));
    let print_row = |label: &str, real: usize, batches: &[Vec<usize>]| {
        print!("| {label} | {real} |");
        for batches in batches {
            let padded = batches.iter().sum();
            let share = padding_share(real, padded);
            print!(" {padded} ({share:.0}%) in {} |", batches.len());
        }
        println!();
    };
    let mut real_total = 0;
    let mut totals = vec![Vec::new(); variants.len()];
    for (number, texts) in &workload.batches {
        let lengths = pair.token_lengths(&pair.passages(texts))?;
        let real: usize = lengths.iter().sum();
        let batches: Vec<Vec<usize>> = variants.iter().map(|v| v.batches(&lengths)).collect();
        print_row(&format!("{number} | {}", spread(&lengths)), real, &batches);
        real_total += real;
        for (total, batches) in totals.iter_mut().zip(batches) {
            total.extend(batches);
        }
    }
    print_row("all | ", real_total, &totals);
    println!();
    Ok(())
}

fn spread(lengths: &[usize]) -> String {
    let mut sorted = lengths.to_vec();
    sorted.sort_unstable();
    format!(
        "{} ({}–{})",
        sorted[sorted.len() / 2],
        sorted[0],
        sorted[sorted.len() - 1]
    )
}
