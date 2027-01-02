//! The gate: knot's vectors at the shapes that ship on each side.

use anyhow::{Context, Result, bail, ensure};
use knot::pipeline::runner::MAX_INFERENCE_BATCH;

use crate::models::{CALL, MAX_TEXT_TOKENS, MODELS, Pair, SHIPPED, Variant, Vectors, load_pair};
use crate::workloads::{self, SIZES};

const TOP_K: usize = 10;
/// The declared tolerance: token IDs equal for every text, each vector
/// component within `MAX_ABS_DIFF`, each pair of vectors at a cosine of at
/// least `MIN_COSINE`, and every top 10 identical in order.
const MAX_ABS_DIFF: f32 = 1e-5;
const MIN_COSINE: f32 = 0.99999;

struct Options {
    models: Vec<&'static str>,
    variants: Vec<Variant>,
    /// Whether to show how the old side compares with itself.
    control: bool,
    legacy_tokens: bool,
}

impl Options {
    fn read(args: &[&str]) -> Result<Self> {
        let mut options = Self {
            models: MODELS.to_vec(),
            variants: vec![Variant::New(MAX_INFERENCE_BATCH)],
            control: false,
            legacy_tokens: true,
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match *arg {
                "--without-legacy-tokens" => options.legacy_tokens = false,
                "--all-shapes" => {
                    let old = [CALL, 64, 32, 1].map(Variant::Old);
                    options.variants = [&old[..], &SIZES.map(Variant::New)].concat();
                    options.control = true;
                }
                "--models" => {
                    let wanted = args.next().context("--models needs a list")?;
                    options
                        .models
                        .retain(|m| wanted.split(',').any(|w| w == *m));
                }
                other => bail!("unknown parity argument {other}"),
            }
        }
        Ok(options)
    }
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (norm(a) * norm(b))
}

/// `(max abs component diff, min cosine)` between paired vectors. One that
/// is missing or not finite is an error: the maximum would leave it out.
fn vector_agreement(old: &Vectors, new: &Vectors) -> Result<(f32, f32)> {
    ensure!(
        !old.is_empty() && old.len() == new.len(),
        "{} vectors against {}",
        old.len(),
        new.len()
    );
    let (mut diff, mut cos) = (0.0f32, 1.0f32);
    for (a, b) in old.iter().zip(new) {
        ensure!(
            a.len() == b.len() && a.iter().chain(b).all(|x| x.is_finite()),
            "a vector has another length or a value that is not finite"
        );
        diff = a.iter().zip(b).fold(diff, |d, (x, y)| d.max((x - y).abs()));
        cos = cos.min(cosine(a, b));
    }
    Ok((diff, cos))
}

/// The `TOP_K` passages closest to `query` with their scores, closest first.
fn top_k(query: &[f32], passages: &[Vec<f32>]) -> Vec<(usize, f32)> {
    let mut scored: Vec<(usize, f32)> = passages
        .iter()
        .enumerate()
        .map(|(i, p)| (i, cosine(query, p)))
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    scored.truncate(TOP_K);
    scored
}

/// How the top 10 of the queries compares with the old side's.
struct Retrieval {
    identical: usize,
    /// The widest gap between the old scores of two passages that changed
    /// places: near 0, they were a tie.
    widest_gap: f32,
}

fn compare_top_k(
    queries: &[Vec<f32>],
    passages: &[Vec<f32>],
    old_queries: &[Vec<f32>],
    old_passages: &[Vec<f32>],
) -> Retrieval {
    let mut result = Retrieval {
        identical: 0,
        widest_gap: 0.0,
    };
    for (query, old_query) in queries.iter().zip(old_queries) {
        let new = top_k(query, passages);
        let old = top_k(old_query, old_passages);
        let moved: Vec<f32> = new
            .iter()
            .zip(&old)
            .filter(|(n, o)| n.0 != o.0)
            .map(|(n, o)| (cosine(old_query, &old_passages[n.0]) - o.1).abs())
            .collect();
        if moved.is_empty() {
            result.identical += 1;
        }
        result.widest_gap = moved.into_iter().fold(result.widest_gap, f32::max);
    }
    result
}

/// What each model embeds: the texts of the corpus as passages and as
/// queries, and the captured batches.
struct Texts {
    labels: Vec<String>,
    /// The passages of the corpus, the real texts first.
    passages: Vec<String>,
    /// How many of them are real texts.
    real: usize,
    batches: Vec<Vec<String>>,
}

impl Texts {
    fn read() -> Result<Self> {
        let corpus = crate::read_corpus()?;
        Ok(Self {
            labels: corpus.iter().map(|e| e.label.clone()).collect(),
            real: corpus.iter().filter(|e| e.source == "real").count(),
            passages: corpus.into_iter().map(|e| e.text).collect(),
            batches: workloads::read()?
                .into_iter()
                .flat_map(|workload| workload.batches)
                .map(|(_, texts)| texts)
                .collect(),
        })
    }

    fn count(&self) -> usize {
        self.passages.len() + self.batches.iter().map(Vec::len).sum::<usize>()
    }

    /// The labels of the texts whose token IDs differ between the sides.
    fn differing_ids(&self, pair: &Pair) -> Result<Vec<&str>> {
        let corpus = self.labels.iter().map(String::as_str).zip(&self.passages);
        let captured = self.batches.iter().flatten();
        let mut differing = Vec::new();
        for (label, text) in corpus.chain(captured.map(|text| ("a text of a call", text))) {
            if pair.old_ids(text)? != pair.new_ids(text)? {
                differing.push(label);
            }
        }
        Ok(differing)
    }

    /// Fails unless a call holds so many long texts that the new side splits
    /// what the old one runs together: else the gate would not see a text that
    /// gets the vector of another.
    fn ensure_a_long_call(&self, pair: &Pair) -> Result<()> {
        for call in &self.batches {
            let distinct: std::collections::BTreeSet<&String> = call.iter().collect();
            let lengths = pair.token_lengths(&pair.passages(call))?;
            if distinct.len() == call.len() && lengths.iter().all(|&l| l == MAX_TEXT_TOKENS) {
                let [old, new] = [SHIPPED, Variant::New(MAX_INFERENCE_BATCH)]
                    .map(|variant| variant.batches(&lengths).len());
                ensure!(new > old, "the long texts run in {new} batches, as before");
                return Ok(());
            }
        }
        bail!("no call of distinct texts of {MAX_TEXT_TOKENS} tokens each")
    }
}

/// The vectors of the captured batches, each given in one call.
fn embed_batches(pair: &mut Pair, variant: Variant, batches: &[Vec<String>]) -> Result<Vectors> {
    let mut vectors = Vec::new();
    for batch in batches {
        let batch = pair.passages(batch);
        vectors.extend(pair.embed(variant, &batch)?);
    }
    Ok(vectors)
}

/// The comparison of one model: the old side's vectors, at the shape knot
/// 1.41 shipped, and the new side's queries.
struct Check<'a> {
    name: &'a str,
    texts: &'a Texts,
    differing_ids: usize,
    old_passages: Vectors,
    old_batches: Vectors,
    old_queries: Vectors,
    new_queries: Vectors,
}

impl<'a> Check<'a> {
    fn new(pair: &mut Pair, name: &'a str, texts: &'a Texts, differing_ids: usize) -> Result<Self> {
        // One query at a time, as every search embeds it.
        let queries: Vec<String> = texts.passages.iter().map(|t| pair.query(t)).collect();
        let mut embed_queries = |variant| -> Result<Vectors> {
            let mut vectors = Vec::with_capacity(queries.len());
            for query in &queries {
                vectors.extend(pair.embed(variant, std::slice::from_ref(query))?);
            }
            Ok(vectors)
        };
        let old_queries = embed_queries(Variant::Old(1))?;
        let new_queries = embed_queries(Variant::New(1))?;
        let passages = pair.passages(&texts.passages);
        Ok(Self {
            name,
            texts,
            differing_ids,
            old_passages: pair.embed_in_calls(SHIPPED, &passages)?,
            old_batches: embed_batches(pair, SHIPPED, &texts.batches)?,
            old_queries,
            new_queries,
        })
    }

    /// The top 10 of every real text, as one of `queries`, in `passages`
    /// against that of the old side.
    fn retrieve(&self, queries: &Vectors, passages: &[Vec<f32>]) -> Retrieval {
        let n = self.texts.real;
        compare_top_k(
            &queries[..n],
            &passages[..n],
            &self.old_queries[..n],
            &self.old_passages[..n],
        )
    }

    /// Prints the row of `variant` and returns what fails the gate.
    fn compare(&self, pair: &mut Pair, variant: Variant) -> Result<Vec<String>> {
        // The queries of an old way are the old side's own.
        let (queries, ids) = match variant {
            Variant::New(_) => (&self.new_queries, self.differing_ids),
            _ => (&self.old_queries, 0),
        };
        let texts = pair.passages(&self.texts.passages);
        let passages = pair.embed_in_calls(variant, &texts)?;
        let batches = embed_batches(pair, variant, &self.texts.batches)?;
        let (diff_p, cos_p) = vector_agreement(&self.old_passages, &passages)?;
        let (diff_b, cos_b) = vector_agreement(&self.old_batches, &batches)?;
        let (diff_q, cos_q) = vector_agreement(&self.old_queries, queries)?;
        let (diff, cos) = (diff_p.max(diff_b).max(diff_q), cos_p.min(cos_b).min(cos_q));

        // Mixed: every other passage re-embedded, as an incremental run
        // leaves a collection.
        let mixed: Vectors = (0..self.texts.real)
            .map(|i| [&passages, &self.old_passages][i % 2][i].clone())
            .collect();
        let in_old = self.retrieve(queries, &self.old_passages);
        let in_mixed = self.retrieve(queries, &mixed);
        let (name, n) = (self.name, self.texts.real);
        println!(
            "| {name} | {variant} | {ids} / {} | {diff_p:.1e} / {diff_b:.1e} / {diff_q:.1e} | {cos:.8} | {} / {n} | {} / {n} |",
            self.texts.count(),
            in_old.identical,
            in_mixed.identical
        );

        let mut failures = Vec::new();
        if diff > MAX_ABS_DIFF || cos < MIN_COSINE {
            failures.push(format!(
                "{name}, {variant}: vectors differ beyond the tolerance ({diff:.1e} > {MAX_ABS_DIFF:.0e} or cosine {cos} < {MIN_COSINE})"
            ));
        }
        if in_old.identical != n || in_mixed.identical != n {
            let gap = in_old.widest_gap.max(in_mixed.widest_gap);
            failures.push(format!(
                "{name}, {variant}: a top 10 changed (scores up to {gap:.1e} apart)"
            ));
        }
        Ok(failures)
    }

    /// Prints how the old side compares with itself when the corpus comes in
    /// reverse order: each text then shares its batch with others, as an
    /// entity does from one run to the next.
    fn print_control(&self, pair: &mut Pair) -> Result<()> {
        let reversed: Vec<&String> = self.texts.passages.iter().rev().collect();
        let mut again = pair.embed_in_calls(SHIPPED, &pair.passages(&reversed))?;
        again.reverse();
        let (diff, cos) = vector_agreement(&self.old_passages, &again)?;
        println!(
            "| {} | {SHIPPED}, corpus reversed (control) | – | {diff:.1e} / – / – | {cos:.8} | {} / {} | – |",
            self.name,
            self.retrieve(&self.old_queries, &again).identical,
            self.texts.real
        );
        Ok(())
    }
}

pub fn run(args: &[&str]) -> Result<()> {
    let options = Options::read(args)?;
    let cache = crate::cache_dir()?;
    let environment = ort::init().build()?;
    let texts = Texts::read()?;
    println!(
        "Passages: {} texts ({} real, {} synthetic) in calls of {CALL}, and {} calls of their own. Queries: the {} texts, one at a time.\n",
        texts.passages.len(),
        texts.real,
        texts.passages.len() - texts.real,
        texts.batches.len(),
        texts.passages.len()
    );
    println!(
        "| Model | Against {SHIPPED} | Token IDs differing | Max abs. component diff (corpus / calls / queries) | Min cosine | Top-10 identical, old passages | Top-10 identical, mixed passages |"
    );
    println!("|---|---|---|---|---|---|---|");
    let mut failures = Vec::new();
    for name in options.models {
        let mut pair = load_pair(name, &cache, &environment, options.legacy_tokens)?;
        texts.ensure_a_long_call(&pair)?;
        let differing = texts.differing_ids(&pair)?;
        if !differing.is_empty() {
            failures.push(format!(
                "{name}: token IDs differ for {}",
                differing.join("; ")
            ));
        }
        let check = Check::new(&mut pair, name, &texts, differing.len())?;
        if options.control {
            check.print_control(&mut pair)?;
        }
        for &variant in &options.variants {
            failures.extend(check.compare(&mut pair, variant)?);
        }
    }
    println!(
        "\nTolerance: identical token IDs, component diff <= {MAX_ABS_DIFF:.0e}, cosine >= {MIN_COSINE}, every top {TOP_K} identical."
    );
    if failures.is_empty() {
        println!("PARITY: PASS");
        return Ok(());
    }
    for failure in &failures {
        println!("FAIL: {failure}");
    }
    bail!("parity failed")
}
