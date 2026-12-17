//! Parity gate and benchmark of knot's embeddings across a fastembed upgrade
//! (issue #160): fastembed 7.8.2 (tokenizers 0.23), the release knot 1.28
//! shipped, against the fastembed knot builds with now, loaded through
//! knot's own options and tokenizer fix-up. Both releases pin `ort`
//! 2.0.0-rc.15, so one ONNX Runtime environment, created here and handed
//! to both (each refuses to start in an environment another created),
//! serves the two sides of this binary.
//!
//! ```text
//! embed-parity corpus <repo> [count]  print a corpus: `count` (600) real embed_text
//!                                     values of <repo>, then the synthetic texts
//! embed-parity parity [--models A,B] [--without-legacy-tokens]
//!                                     compare token IDs, vectors and top-10 retrieval;
//!                                     exit 1 outside the tolerance. The second flag skips
//!                                     knot's tokenizer fix-up on the new side: a negative
//!                                     control, which must fail for BGEBaseENV15
//! embed-parity bench [runs]           time tokenization, batch and single-query embedding
//! ```
//!
//! `KNOT_FASTEMBED_CACHE_DIR` names the model cache (default
//! `~/.cache/knot/fastembed_cache`), `EMBED_PARITY_CORPUS` the corpus (default
//! `corpus.jsonl` next to this crate's `Cargo.toml`).

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use knot::pipeline::embed::{EmbedModelChoice, text_init_options, with_legacy_tokenization};
use ort::environment::Environment;
use serde_json::json;

const MODELS: [&str; 2] = ["AllMiniLML6V2", "BGEBaseENV15"];
/// knot's default `--batch-size` of embedded texts per call is larger; any
/// fixed size gives both sides the same padding.
const BATCH_SIZE: usize = 32;
const TOP_K: usize = 10;
/// The declared tolerance: token IDs equal for every text, each vector
/// component within `MAX_ABS_DIFF`, each pair of vectors at a cosine of at
/// least `MIN_COSINE`, and every top 10 identical in order.
const MAX_ABS_DIFF: f32 = 1e-5;
const MIN_COSINE: f32 = 0.99999;
/// Queries timed one at a time by `bench`.
const SINGLE_QUERIES: usize = 200;

struct Entry {
    source: String,
    label: String,
    text: String,
}

/// Both sides of one model.
struct Pair {
    choice: EmbedModelChoice,
    old: fastembed7::TextEmbedding,
    new: fastembed::TextEmbedding,
}

type Vectors = Vec<Vec<f32>>;

/// A timed measure: its label, then the old and the new side's samples.
type Measure = (&'static str, Vec<f64>, Vec<f64>);

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("corpus") => {
            let repo = args
                .get(1)
                .context("usage: embed-parity corpus <repo> [count]")?;
            let count = args.get(2).map_or(Ok(600), |n| n.parse())?;
            print_corpus(Path::new(repo), count)
        }
        Some("parity") => parity(&args[1..]),
        Some("bench") => bench(args.get(1).map_or(Ok(5), |n| n.parse())?),
        _ => bail!(
            "usage: embed-parity corpus <repo> [count] | parity [--models A,B] [--without-legacy-tokens] | bench [runs]"
        ),
    }
}

fn cache_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("KNOT_FASTEMBED_CACHE_DIR") {
        return Ok(dir.into());
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".cache/knot/fastembed_cache"))
}

fn corpus_path() -> PathBuf {
    std::env::var_os("EMBED_PARITY_CORPUS").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("corpus.jsonl"),
        PathBuf::from,
    )
}

fn read_corpus() -> Result<Vec<Entry>> {
    let path = corpus_path();
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read the corpus {}", path.display()))?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let value: serde_json::Value = serde_json::from_str(line)?;
            let field = |name: &str| {
                value[name]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| anyhow!("corpus line without `{name}`: {line}"))
            };
            Ok(Entry {
                source: field("source")?,
                label: field("label")?,
                text: field("text")?,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Corpus
// ---------------------------------------------------------------------------

/// The real texts: the `embed_text` knot indexes for the entities of
/// `repo`, distinct, the first `count` by UUID (a stable, unbiased order).
fn print_corpus(repo: &Path, count: usize) -> Result<()> {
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
    parse_files_stream(&files, &cfg, tx, 8, None);
    let mut entities = drain
        .join()
        .map_err(|_| anyhow!("the drain thread panicked"))?;
    knot::pipeline::prepare::prepare_entities(&mut entities);
    entities.sort_by_key(|e| e.uuid);
    let mut seen = std::collections::HashSet::new();
    let real = entities
        .iter()
        .filter(|e| !e.embed_text.trim().is_empty() && seen.insert(e.embed_text.clone()))
        .take(count)
        .map(|e| {
            (
                "real",
                format!("{}:{}", e.file_path, e.start_line),
                e.embed_text.clone(),
            )
        });
    let synthetic = synthetic_texts()
        .into_iter()
        .map(|(label, text)| ("synthetic", label.to_string(), text));
    for (source, label, text) in real.chain(synthetic) {
        println!(
            "{}",
            json!({"source": source, "label": label, "text": text})
        );
    }
    Ok(())
}

/// Texts no index of code holds much of, where tokenizers differ first.
fn synthetic_texts() -> Vec<(&'static str, String)> {
    let long: Vec<String> = (0..400)
        .map(|i| format!("step{i} handles the request"))
        .collect();
    [
        ("accented latin", "Café naïve résumé — señor Ærøskøbing"),
        ("uppercase accents", "ÀÉÎÕÜ uppercase accents under BGE's lowercasing"),
        ("cjk", "検索インデックスを構築する関数 / 构建索引的函数"),
        ("cyrillic", "Функция строит индекс кода"),
        ("arabic", "دالة تبني فهرس الشيفرة"),
        ("thai and devanagari", "ฟังก์ชันสร้างดัชนี / सूचकांक बनाने वाला फ़ंक्शन"),
        ("emoji", "Emoji 🚀🔥 in a docstring 👍🏽 and a ZWJ family 👨‍👩‍👧"),
        ("combining marks", "e\u{301}cole n\u{303}andu\u{301} a\u{30a}"),
        ("full-width", "ＦＵＬＬＷＩＤＴＨ ｆｏｒｍｓ １２３"),
        ("whitespace", "tabs\tand\nnewlines\r\n\tindented  twice"),
        ("control characters", "null\u{0}byte and bell\u{7} here"),
        ("whitespace only", " "),
        (
            "rust generics",
            "fn map<K: Hash + Eq, V>(m: &HashMap<K, Vec<Option<V>>>) -> impl Iterator<Item = (&K, &V)> + '_",
        ),
        ("java annotations", "@Override public void save(@NonNull User u) throws IOException"),
        ("python dunder", "def __init__(self, *args, **kwargs) -> None: ..."),
        ("sql", "SELECT * FROM users WHERE id = $1 -- sql in a string"),
        ("url", "https://example.com/api/v1/users?id=42&sort=desc#top"),
        ("numbers", "3.14159 0xDEADBEEF 1e-9 1_000_000 -0.0"),
        ("wordpiece prefix", "a##b ## ##ing ###"),
        ("special tokens upper", "[CLS] [SEP] [PAD] [UNK] [MASK] upper case special tokens"),
        ("special tokens lower", "[cls] [sep] [pad] [unk] [mask] lower case special tokens"),
        ("special tokens mixed", "[Sep] mixed case and x[mask] indexing"),
        ("special tokens in code", "masked = values[mask]; tokens[sep]"),
        ("special tokens glued", "[MASK]ed[SEP]glued[CLS]"),
    ]
    .into_iter()
    .map(|(label, text)| (label, text.to_string()))
    .chain([("beyond truncation", long.join(" "))])
    .collect()
}

// ---------------------------------------------------------------------------
// Models
// ---------------------------------------------------------------------------

fn load_pair(
    name: &'static str,
    cache: &Path,
    environment: &Environment,
    legacy_tokens: bool,
) -> Result<Pair> {
    let choice: EmbedModelChoice = name.parse().map_err(|e| anyhow!("{e}"))?;
    let old_model = match name {
        "AllMiniLML6V2" => fastembed7::EmbeddingModel::AllMiniLML6V2,
        "BGEBaseENV15" => fastembed7::EmbeddingModel::BGEBaseENV15,
        _ => bail!("no fastembed 7 model for {name}"),
    };
    // knot 1.28's `load_model`, verbatim but for the crate names.
    let mut old = fastembed7::TextEmbedding::try_new(
        fastembed7::TextInitOptions::new(old_model)
            .with_cache_dir(cache.to_path_buf())
            .with_show_download_progress(false)
            .with_environment(environment.clone()),
    )?;
    let legacy = choice
        .legacy_normalized_special_tokens
        .iter()
        .map(|content| tokenizers023::AddedToken {
            content: (*content).to_owned(),
            special: true,
            ..tokenizers023::AddedToken::default()
        });
    old.tokenizer
        .add_special_tokens(legacy)
        .map_err(|e| anyhow!("Failed to register the special tokens: {e}"))?;
    // knot's `load_model`, but for the environment.
    let new = fastembed::TextEmbedding::try_new(
        text_init_options(&choice, cache, false).with_environment(environment.clone()),
    )?;
    let new = if legacy_tokens {
        with_legacy_tokenization(new, &choice)?
    } else {
        new
    };
    Ok(Pair { choice, old, new })
}

impl Pair {
    fn old_ids(&self, text: &str) -> Result<Vec<u32>> {
        let encoding = self
            .old
            .tokenizer
            .encode(text, true)
            .map_err(|e| anyhow!("{e}"))?;
        Ok(encoding.get_ids().to_vec())
    }

    fn new_ids(&self, text: &str) -> Result<Vec<u32>> {
        let encodings = self
            .new
            .tokenizer
            .encode(text, &tokenizers::EncodeOptions::default())
            .wait()
            .map_err(|e| anyhow!("{e}"))?;
        Ok(encodings[0].ids().to_vec())
    }

    fn queries(&self, texts: &[&str]) -> Vec<String> {
        texts
            .iter()
            .map(|text| format!("{}{text}", self.choice.query_prefix))
            .collect()
    }

    fn passages(&self, texts: &[&str]) -> Vec<String> {
        texts
            .iter()
            .map(|text| format!("{}{text}", self.choice.passage_prefix))
            .collect()
    }

    fn embed_old(&mut self, texts: &[String]) -> Result<Vectors> {
        Ok(self.old.embed(texts, Some(BATCH_SIZE))?)
    }

    fn embed_new(&mut self, texts: &[String]) -> Result<Vectors> {
        Ok(self.new.embed(texts, Some(BATCH_SIZE))?)
    }
}

// ---------------------------------------------------------------------------
// Parity
// ---------------------------------------------------------------------------

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (norm(a) * norm(b))
}

/// `(max abs component diff, min cosine)` between paired vectors.
fn vector_agreement(old: &Vectors, new: &Vectors) -> (f32, f32) {
    old.iter()
        .zip(new)
        .fold((0.0f32, 1.0f32), |(diff, cos), (a, b)| {
            let d = a
                .iter()
                .zip(b)
                .map(|(x, y)| (x - y).abs())
                .fold(0.0f32, f32::max);
            (diff.max(d), cos.min(cosine(a, b)))
        })
}

/// The indices of the `TOP_K` passages closest to `query`, closest first.
fn top_k(query: &[f32], passages: &Vectors) -> Vec<usize> {
    let mut scored: Vec<(usize, f32)> = passages
        .iter()
        .enumerate()
        .map(|(i, p)| (i, cosine(query, p)))
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    scored.into_iter().take(TOP_K).map(|(i, _)| i).collect()
}

/// How many `queries` rank `passages` with the same top 10 as
/// `reference_queries` against `reference_passages`.
fn identical_top_k(
    queries: &Vectors,
    passages: &Vectors,
    reference_queries: &Vectors,
    reference_passages: &Vectors,
) -> usize {
    queries
        .iter()
        .zip(reference_queries)
        .filter(|(q, r)| top_k(q, passages) == top_k(r, reference_passages))
        .count()
}

fn parity(args: &[String]) -> Result<()> {
    let mut models: Vec<&'static str> = MODELS.to_vec();
    let mut legacy_tokens = true;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--without-legacy-tokens" => legacy_tokens = false,
            "--models" => {
                let wanted = args.next().context("--models needs a list")?;
                models.retain(|m| wanted.split(',').any(|w| w == *m));
            }
            other => bail!("unknown parity argument {other}"),
        }
    }
    let cache = cache_dir()?;
    let environment = ort::init().build()?;
    let corpus = read_corpus()?;
    let texts: Vec<&str> = corpus.iter().map(|e| e.text.as_str()).collect();
    let real: Vec<&str> = corpus
        .iter()
        .filter(|e| e.source == "real")
        .map(|e| e.text.as_str())
        .collect();
    println!(
        "Corpus: {} texts ({} real, {} synthetic), {}\n",
        corpus.len(),
        real.len(),
        corpus.len() - real.len(),
        corpus_path().display()
    );
    println!(
        "| Model | Token IDs differing | Max abs. component diff (passages / queries) | Min cosine | Top-10 identical, old passages | Top-10 identical, mixed passages |"
    );
    println!("|---|---|---|---|---|---|");
    let mut failures = Vec::new();
    for name in models {
        let mut pair = load_pair(name, &cache, &environment, legacy_tokens)?;
        let mut differing = Vec::new();
        for entry in &corpus {
            if pair.old_ids(&entry.text)? != pair.new_ids(&entry.text)? {
                differing.push(entry.label.clone());
            }
        }
        let passages = pair.passages(&texts);
        let queries = pair.queries(&texts);
        let (old_p, new_p) = (pair.embed_old(&passages)?, pair.embed_new(&passages)?);
        let (old_q, new_q) = (pair.embed_old(&queries)?, pair.embed_new(&queries)?);
        let (diff_p, cos_p) = vector_agreement(&old_p, &new_p);
        let (diff_q, cos_q) = vector_agreement(&old_q, &new_q);
        let min_cos = cos_p.min(cos_q);

        // Retrieval over the real texts: each is a query against all of
        // them as passages. Mixed: every other passage re-embedded by the
        // new side, as an incremental run leaves a collection.
        let n = real.len();
        let real_queries = |v: &Vectors| v[..n].to_vec();
        let (old_rq, new_rq) = (real_queries(&old_q), real_queries(&new_q));
        let old_rp = old_p[..n].to_vec();
        let mixed_rp: Vectors = (0..n)
            .map(|i| {
                if i % 2 == 0 {
                    new_p[i].clone()
                } else {
                    old_p[i].clone()
                }
            })
            .collect();
        let same_old = identical_top_k(&new_rq, &old_rp, &old_rq, &old_rp);
        let same_mixed = identical_top_k(&new_rq, &mixed_rp, &old_rq, &old_rp);

        println!(
            "| {name} | {} / {} | {diff_p:.1e} / {diff_q:.1e} | {min_cos:.8} | {same_old} / {n} | {same_mixed} / {n} |",
            differing.len(),
            corpus.len()
        );
        if !differing.is_empty() {
            failures.push(format!(
                "{name}: token IDs differ for {}",
                differing.join("; ")
            ));
        }
        if diff_p.max(diff_q) > MAX_ABS_DIFF || min_cos < MIN_COSINE {
            failures.push(format!(
                "{name}: vectors differ beyond the tolerance ({:.1e} > {MAX_ABS_DIFF:.0e} or cosine {min_cos} < {MIN_COSINE})",
                diff_p.max(diff_q)
            ));
        }
        if same_old != n || same_mixed != n {
            failures.push(format!("{name}: a top 10 changed"));
        }
        drop(pair);
    }
    println!(
        "\nTolerance: identical token IDs, component diff <= {MAX_ABS_DIFF:.0e}, cosine >= {MIN_COSINE}, every top {TOP_K} identical."
    );
    if failures.is_empty() {
        println!("PARITY: PASS");
        Ok(())
    } else {
        for failure in &failures {
            println!("FAIL: {failure}");
        }
        bail!("parity failed")
    }
}

// ---------------------------------------------------------------------------
// Benchmark
// ---------------------------------------------------------------------------

/// Median, minimum and maximum of `samples`, in milliseconds.
fn summary(samples: &mut [f64]) -> String {
    samples.sort_by(f64::total_cmp);
    format!(
        "{:.1} ({:.1}–{:.1})",
        samples[samples.len() / 2],
        samples[0],
        samples[samples.len() - 1]
    )
}

fn percentile(samples: &mut [f64], p: f64) -> f64 {
    samples.sort_by(f64::total_cmp);
    let rank = ((samples.len() as f64 - 1.0) * p).round() as usize;
    samples[rank]
}

fn time_ms(run: impl FnOnce() -> Result<()>) -> Result<f64> {
    let start = Instant::now();
    run()?;
    Ok(start.elapsed().as_secs_f64() * 1000.0)
}

fn bench(runs: usize) -> Result<()> {
    let cache = cache_dir()?;
    let environment = ort::init().build()?;
    let corpus = read_corpus()?;
    let texts: Vec<&str> = corpus.iter().map(|e| e.text.as_str()).collect();
    println!(
        "Corpus: {} texts, {runs} runs per measure, old and new interleaved; median (min–max) in ms.\n",
        texts.len()
    );
    println!(
        "| Model | Measure | fastembed 7.8.2 (tokenizers 0.23) | fastembed 8.0.0 (tokenizers 1.0) | Ratio |"
    );
    println!("|---|---|---|---|---|");
    for name in MODELS {
        let mut pair = load_pair(name, &cache, &environment, true)?;
        let passages = pair.passages(&texts);
        let queries = pair.queries(&texts);
        // Warm both sides once.
        pair.embed_old(&passages[..BATCH_SIZE])?;
        pair.embed_new(&passages[..BATCH_SIZE])?;

        let mut rows: Vec<Measure> = vec![
            ("tokenize corpus, one batch", Vec::new(), Vec::new()),
            ("tokenize corpus, text by text", Vec::new(), Vec::new()),
            ("embed corpus as passages", Vec::new(), Vec::new()),
        ];
        for _ in 0..runs {
            rows[0].1.push(time_ms(|| {
                pair.old
                    .tokenizer
                    .encode_batch(passages.clone(), true)
                    .map_err(|e| anyhow!("{e}"))?;
                Ok(())
            })?);
            rows[0].2.push(time_ms(|| {
                pair.new
                    .tokenizer
                    .encode(passages.clone(), &tokenizers::EncodeOptions::default())
                    .wait()
                    .map_err(|e| anyhow!("{e}"))?;
                Ok(())
            })?);
            rows[1].1.push(time_ms(|| {
                for text in &queries {
                    pair.old_ids(text)?;
                }
                Ok(())
            })?);
            rows[1].2.push(time_ms(|| {
                for text in &queries {
                    pair.new_ids(text)?;
                }
                Ok(())
            })?);
            rows[2]
                .1
                .push(time_ms(|| pair.embed_old(&passages).map(drop))?);
            rows[2]
                .2
                .push(time_ms(|| pair.embed_new(&passages).map(drop))?);
        }
        for (measure, mut old, mut new) in rows {
            let ratio = percentile(&mut old, 0.5) / percentile(&mut new, 0.5);
            println!(
                "| {name} | {measure} | {} | {} | {ratio:.2}× |",
                summary(&mut old),
                summary(&mut new)
            );
        }

        // One query at a time, as `embed_query` does for every search.
        let (mut old, mut new) = (Vec::new(), Vec::new());
        for query in queries.iter().take(SINGLE_QUERIES) {
            let one = std::slice::from_ref(query);
            old.push(time_ms(|| {
                pair.old.embed(one, Some(1)).map(drop).map_err(Into::into)
            })?);
            new.push(time_ms(|| {
                pair.new.embed(one, Some(1)).map(drop).map_err(Into::into)
            })?);
        }
        for (label, p) in [("single query p50", 0.5), ("single query p95", 0.95)] {
            let (o, n) = (percentile(&mut old, p), percentile(&mut new, p));
            println!(
                "| {name} | {label} ({} queries) | {o:.2} | {n:.2} | {:.2}× |",
                old.len(),
                o / n
            );
        }
    }
    println!("\nRatio: old / new; above 1 the new release is faster.");
    Ok(())
}
