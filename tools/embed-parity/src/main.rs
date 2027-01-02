//! Parity gate and benchmark of knot's embeddings across a fastembed upgrade
//! (issues #160, #306, #319): fastembed 8.2.0, the release knot 1.41 shipped,
//! against the fastembed knot builds with now, loaded through knot's own
//! options and tokenizer fix-up. Both releases pin `ort` 2.0.0-rc.15, so one
//! ONNX Runtime environment, created here and handed to both (each refuses
//! to start in an environment another created), serves the two sides of this
//! binary.
//!
//! ```text
//! embed-parity parity [--models A,B] [--all-shapes] [--without-legacy-tokens]
//!                                     compare token IDs, vectors and top-10 retrieval at
//!                                     the shapes that ship; exit 1 outside the tolerance.
//!                                     The second flag compares every shape of `bench`; the
//!                                     last skips knot's tokenizer fix-up on the new side: a
//!                                     negative control, which must fail for BGEBaseENV15
//! embed-parity tokens                 real and padded tokens of the captured batches
//! embed-parity bench [minutes [MODEL…]]
//!                                     time the ways to embed a captured batch of each
//!                                     workload, for about so long (11) with both models
//! embed-parity corpus <repo> [count]  print a corpus: `count` (600) real embed_text
//!                                     values of <repo>, then the synthetic texts
//! embed-parity batches <repo> <workload> [<min> <max>]
//!                                     print the batches a full run on <repo> gives the
//!                                     embedder, in order of arrival; with two numbers,
//!                                     filled with the texts of <min> to <max> tokens only
//! ```
//!
//! `KNOT_FASTEMBED_CACHE_DIR` names the model cache (default
//! `~/.cache/knot/fastembed_cache`), `EMBED_PARITY_CORPUS` the corpus (default
//! `corpus.jsonl` next to this crate's `Cargo.toml`) and `EMBED_PARITY_BATCHES`
//! the captured batches (`batches.jsonl` there).

mod bench;
mod models;
mod parity;
mod workloads;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

struct Entry {
    source: String,
    label: String,
    text: String,
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["parity", ..] => parity::run(&args[1..]),
        ["tokens"] => workloads::print_tokens(),
        ["bench"] => bench::run(bench::DEFAULT_MINUTES, &[]),
        ["bench", minutes, ref models @ ..] => bench::run(minutes.parse()?, models),
        ["corpus", repo] => print_corpus(Path::new(repo), 600),
        ["corpus", repo, count] => print_corpus(Path::new(repo), count.parse()?),
        ["batches", repo, name] => workloads::print(Path::new(repo), name, None),
        ["batches", repo, name, min, max] => {
            let tokens = (min.parse()?, max.parse()?);
            workloads::print(Path::new(repo), name, Some(tokens))
        }
        _ => bail!(
            "usage: embed-parity parity [--models A,B] [--all-shapes] [--without-legacy-tokens] | tokens | bench [minutes [MODEL…]] | corpus <repo> [count] | batches <repo> <workload> [<min> <max>]"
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

/// The file `variable` names, else `name` next to this crate's `Cargo.toml`.
fn data_path(variable: &str, name: &str) -> PathBuf {
    std::env::var_os(variable).map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join(name),
        PathBuf::from,
    )
}

/// The objects of a file with one per line.
fn read_lines(path: &Path) -> Result<Vec<Value>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(Into::into))
        .collect()
}

fn field(line: &Value, name: &str) -> Result<String> {
    line[name]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("a line without `{name}`: {line}"))
}

fn read_corpus() -> Result<Vec<Entry>> {
    read_lines(&data_path("EMBED_PARITY_CORPUS", "corpus.jsonl"))?
        .iter()
        .map(|line| {
            Ok(Entry {
                source: field(line, "source")?,
                label: field(line, "label")?,
                text: field(line, "text")?,
            })
        })
        .collect()
}

/// The real texts: the `embed_text` knot indexes for the entities of
/// `repo`, distinct, the first `count` by UUID (a stable, unbiased order).
fn print_corpus(repo: &Path, count: usize) -> Result<()> {
    let mut entities = workloads::parse(repo, 8)?;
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
