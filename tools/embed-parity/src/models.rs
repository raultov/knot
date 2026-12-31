//! The two sides, loaded in one ONNX Runtime environment, and the ways to
//! embed a batch of the runner that are compared.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use knot::pipeline::embed::{EmbedModelChoice, text_init_options, with_legacy_tokenization};
use ort::environment::Environment;
use tokenizers::{EncodeOptions, Tokenizer};

pub const MODELS: [&str; 2] = ["AllMiniLML6V2", "BGEBaseENV15"];
/// The entities knot embeds in one call: its default `--batch-size`.
pub const CALL: usize = 128;
/// How many inference batches fastembed 8.2.0 sorts by length at a time
/// (`SORT_WINDOW_BATCHES` in its `src/text_embedding/impl.rs`).
const SORT_WINDOW_BATCHES: usize = 8;

pub type Vectors = Vec<Vec<f32>>;

/// Both sides of one model.
pub struct Pair {
    pub choice: EmbedModelChoice,
    old: fastembed800::TextEmbedding,
    new: fastembed::TextEmbedding,
}

/// A way to embed the texts of one call. The number is the texts of an
/// inference batch, padded to its longest one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// fastembed 8.0.0, in order of arrival.
    Old(usize),
    /// fastembed 8.0.0 after a sort by token length. The count of the
    /// tokens, the sort and the restoring of the order are part of it.
    OldSorted(usize),
    /// The fastembed knot builds with now, which sorts by itself.
    New(usize),
}

impl std::fmt::Display for Variant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Old(CALL) => write!(f, "8.0.0, {CALL} (knot 1.40)"),
            Self::Old(1) => write!(f, "8.0.0, one by one"),
            Self::Old(size) => write!(f, "8.0.0, {size}"),
            Self::OldSorted(size) => write!(f, "8.0.0 sorted, {size}"),
            Self::New(size) => write!(f, "8.2.0, {size}"),
        }
    }
}

impl Variant {
    /// The tokens the model computes for a call with texts of `lengths`
    /// tokens: each inference batch is as long as its longest text.
    pub fn padded_tokens(self, lengths: &[usize]) -> usize {
        let (size, window) = match self {
            Self::Old(size) => (size, size),
            Self::OldSorted(size) => (size, lengths.len().max(1)),
            Self::New(size) => (size, size * SORT_WINDOW_BATCHES),
        };
        lengths
            .chunks(window)
            .flat_map(|window| {
                let mut window = window.to_vec();
                if !matches!(self, Self::Old(_)) {
                    window.sort_unstable();
                }
                let padded = |batch: &[usize]| batch.len() * batch.iter().max().unwrap_or(&0);
                window.chunks(size).map(padded).collect::<Vec<_>>()
            })
            .sum()
    }
}

pub fn load_pair(
    name: &str,
    cache: &Path,
    environment: &Environment,
    legacy_tokens: bool,
) -> Result<Pair> {
    let choice: EmbedModelChoice = name.parse().map_err(|e| anyhow!("{e}"))?;
    let old_model = match name {
        "AllMiniLML6V2" => fastembed800::EmbeddingModel::AllMiniLML6V2,
        "BGEBaseENV15" => fastembed800::EmbeddingModel::BGEBaseENV15,
        _ => bail!("no fastembed 8.0.0 model for {name}"),
    };
    // knot 1.40's `load_model`, but for the environment.
    let mut old = fastembed800::TextEmbedding::try_new(
        fastembed800::TextInitOptions::new(old_model)
            .with_cache_dir(cache.to_path_buf())
            .with_show_download_progress(false)
            .with_environment(environment.clone()),
    )?;
    if !choice.legacy_normalized_special_tokens.is_empty() {
        old.tokenizer = with_normalized_special_tokens(
            &old.tokenizer,
            choice.legacy_normalized_special_tokens,
        )?;
    }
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

/// knot 1.40's fix-up of BGE's special tokens (issues #65, #160), kept here
/// so that the old side does not follow a change of knot's.
fn with_normalized_special_tokens(tokenizer: &Tokenizer, contents: &[&str]) -> Result<Tokenizer> {
    let json = tokenizers::to_json(tokenizer).map_err(|e| anyhow!("{e}"))?;
    let mut json: serde_json::Value = serde_json::from_str(&json)?;
    let tokens = json["added_tokens"]
        .as_array_mut()
        .context("a tokenizer without added tokens")?;
    let mut found = 0;
    for token in tokens {
        if token["content"]
            .as_str()
            .is_some_and(|c| contents.contains(&c))
        {
            token["normalized"] = true.into();
            found += 1;
        }
    }
    anyhow::ensure!(found == contents.len(), "a special token is missing");
    tokenizers::from_json(&json.to_string()).map_err(|e| anyhow!("{e}"))
}

/// The token IDs of `text`, special tokens added and truncated, as both
/// releases encode it.
fn ids(tokenizer: &Tokenizer, text: &str) -> Result<Vec<u32>> {
    let encodings = tokenizer
        .encode(text, &EncodeOptions::default())
        .wait()
        .map_err(|e| anyhow!("{e}"))?;
    Ok(encodings[0].ids().to_vec())
}

impl Pair {
    pub fn old_ids(&self, text: &str) -> Result<Vec<u32>> {
        ids(&self.old.tokenizer, text)
    }

    pub fn new_ids(&self, text: &str) -> Result<Vec<u32>> {
        ids(&self.new.tokenizer, text)
    }

    pub fn query(&self, text: &str) -> String {
        format!("{}{text}", self.choice.query_prefix)
    }

    pub fn passages<S: AsRef<str>>(&self, texts: &[S]) -> Vec<String> {
        texts
            .iter()
            .map(|text| format!("{}{}", self.choice.passage_prefix, text.as_ref()))
            .collect()
    }

    /// The tokens of each text, truncated as the model gets it.
    pub fn token_lengths(&self, texts: &[String]) -> Result<Vec<usize>> {
        // The tokenizer pads a batch to its longest text: the mask tells the
        // tokens of the text.
        let encodings = self
            .old
            .tokenizer
            .encode(texts.to_vec(), &EncodeOptions::default())
            .wait()
            .map_err(|e| anyhow!("{e}"))?;
        Ok(encodings
            .iter()
            .map(|encoding| match encoding.attention_mask() {
                Some(mask) => mask.iter().map(|&m| usize::from(m)).sum(),
                None => encoding.len(),
            })
            .collect())
    }

    /// The vectors of one call of the runner, in the order of `texts`.
    pub fn embed(&mut self, variant: Variant, texts: &[String]) -> Result<Vectors> {
        match variant {
            Variant::Old(size) => Ok(self.old.embed(texts, Some(size))?),
            Variant::OldSorted(size) => self.embed_old_sorted(texts, size),
            Variant::New(size) => Ok(self.new.embed(texts, Some(size))?),
        }
    }

    fn embed_old_sorted(&mut self, texts: &[String], size: usize) -> Result<Vectors> {
        let lengths = self.token_lengths(texts)?;
        let mut order: Vec<usize> = (0..texts.len()).collect();
        order.sort_by_key(|&at| lengths[at]);
        let sorted: Vec<&str> = order.iter().map(|&at| texts[at].as_str()).collect();
        let mut vectors = vec![Vec::new(); texts.len()];
        for (at, vector) in order.into_iter().zip(self.old.embed(sorted, Some(size))?) {
            vectors[at] = vector;
        }
        Ok(vectors)
    }

    /// The vectors of `texts`, given to `variant` in calls of [`CALL`].
    pub fn embed_in_calls(&mut self, variant: Variant, texts: &[String]) -> Result<Vectors> {
        let mut vectors = Vec::with_capacity(texts.len());
        for call in texts.chunks(CALL) {
            vectors.extend(self.embed(variant, call)?);
        }
        Ok(vectors)
    }
}
