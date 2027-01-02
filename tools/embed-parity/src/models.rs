//! The two sides, loaded in one ONNX Runtime environment, and the ways to
//! embed a batch of the runner that are compared.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use knot::pipeline::embed::{EmbedModelChoice, text_init_options, with_legacy_tokenization};
use knot::pipeline::runner::MAX_INFERENCE_BATCH;
use ort::environment::Environment;
use tokenizers::{EncodeOptions, Tokenizer};

pub const MODELS: [&str; 2] = ["AllMiniLML6V2", "BGEBaseENV15"];
/// The entities knot embeds in one call: its default `--batch-size`.
pub const CALL: usize = 128;
/// The most tokens of a text that both models read.
pub const MAX_TEXT_TOKENS: usize = 512;
/// What knot 1.41 ships: fastembed 8.2.0, 16 texts of a call at a time.
pub const SHIPPED: Variant = Variant::Old(16);

/// How many inference batches both releases sort by length at a time
/// (`SORT_WINDOW_BATCHES` in the sources of fastembed).
const SORT_WINDOW_BATCHES: usize = 8;
/// The most padded tokens fastembed 9.0.0 puts in an inference batch, but for
/// a longer text, which runs alone (`MAX_BATCH_TOKENS` in its `src/common.rs`).
const MAX_BATCH_TOKENS: usize = 2048;

/// The special tokens of BGE that knot 1.41 matched in any case, kept here so
/// that the old side does not follow a change of knot's.
const SHIPPED_BGE_TOKENS: [&str; 5] = ["[CLS]", "[MASK]", "[PAD]", "[SEP]", "[UNK]"];

pub type Vectors = Vec<Vec<f32>>;

/// Both sides of one model.
pub struct Pair {
    pub choice: EmbedModelChoice,
    old: fastembed82::TextEmbedding,
    new: fastembed::TextEmbedding,
    /// The new side with threads that spin between operators, for `bench`.
    spinning: Option<fastembed::TextEmbedding>,
}

/// A way to embed the texts of one call. The number is the most texts of an
/// inference batch, which is padded to its longest one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// fastembed 8.2.0.
    Old(usize),
    /// The fastembed knot builds with now.
    New(usize),
    /// The same with the threads that fastembed has spin between operators, and
    /// knot does not.
    Spinning(usize),
}

impl std::fmt::Display for Variant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Old(size) if *self == SHIPPED => write!(f, "8.2.0, {size} (knot 1.41)"),
            Self::Old(1) => write!(f, "8.2.0, one by one"),
            Self::Old(size) => write!(f, "8.2.0, {size}"),
            Self::New(MAX_INFERENCE_BATCH) => write!(f, "9.0.0, {MAX_INFERENCE_BATCH} (now)"),
            Self::New(size) => write!(f, "9.0.0, {size}"),
            Self::Spinning(size) => write!(f, "9.0.0, {size}, spinning"),
        }
    }
}

impl Variant {
    /// The tokens the model computes in each inference batch of a call with
    /// texts of `lengths` tokens: every text of a batch as long as its longest.
    pub fn batches(self, lengths: &[usize]) -> Vec<usize> {
        let (Self::Old(size) | Self::New(size) | Self::Spinning(size)) = self;
        let windows = lengths.chunks(size * SORT_WINDOW_BATCHES);
        let batches = windows.flat_map(|window| {
            let mut window = window.to_vec();
            window.sort_unstable();
            match self {
                Self::Old(_) => window.chunks(size).map(padded).collect(),
                _ => within_budget(&window, size),
            }
        });
        batches.collect()
    }
}

/// The tokens of a batch of texts of `lengths`, in order.
fn padded(lengths: &[usize]) -> usize {
    lengths.len() * lengths.last().unwrap_or(&0)
}

/// The batches fastembed 9.0.0 cuts a window of texts of `lengths`, in order,
/// into: `size` texts each, fewer when they pass [`MAX_BATCH_TOKENS`]. One of
/// less than `size` goes first when that pads less than leaving it for the end
/// (`batch_sizes` in its `src/common.rs`).
fn within_budget(lengths: &[usize], size: usize) -> Vec<usize> {
    let cut = |first: usize| {
        let (mut batches, mut rest, mut most) = (Vec::new(), lengths, first);
        while !rest.is_empty() {
            let fits = |&texts: &usize| texts == 1 || padded(&rest[..texts]) <= MAX_BATCH_TOKENS;
            let texts = (1..=most.min(rest.len())).take_while(fits).count();
            let (batch, others) = rest.split_at(texts);
            batches.push(padded(batch));
            (rest, most) = (others, size);
        }
        batches
    };
    let full_first = cut(size);
    match lengths.len() % size {
        0 => full_first,
        partial => {
            let partial_first = cut(partial);
            let tokens = |batches: &[usize]| batches.iter().sum::<usize>();
            let is_better = partial_first.len() <= full_first.len()
                && tokens(&partial_first) <= tokens(&full_first);
            if is_better { partial_first } else { full_first }
        }
    }
}

pub fn load_pair(
    name: &str,
    cache: &Path,
    environment: &Environment,
    legacy_tokens: bool,
) -> Result<Pair> {
    let choice: EmbedModelChoice = name.parse().map_err(|e| anyhow!("{e}"))?;
    let (old_model, old_tokens) = match name {
        "AllMiniLML6V2" => (fastembed82::EmbeddingModel::AllMiniLML6V2, &[][..]),
        "BGEBaseENV15" => (
            fastembed82::EmbeddingModel::BGEBaseENV15,
            &SHIPPED_BGE_TOKENS[..],
        ),
        _ => bail!("no fastembed 8.2.0 model for {name}"),
    };
    // knot 1.41's `load_model`, but for the environment.
    let mut old = fastembed82::TextEmbedding::try_new(
        fastembed82::TextInitOptions::new(old_model)
            .with_cache_dir(cache.to_path_buf())
            .with_show_download_progress(false)
            .with_environment(environment.clone()),
    )?;
    if !old_tokens.is_empty() {
        old.tokenizer = with_normalized_special_tokens(&old.tokenizer, old_tokens)?;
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
    Ok(Pair {
        choice,
        old,
        new,
        spinning: None,
    })
}

/// knot 1.41's fix-up of BGE's special tokens (issues #65, #160), kept here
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
    /// Loads the new side again, with threads that spin between operators.
    pub fn load_spinning(&mut self, cache: &Path, environment: &Environment) -> Result<()> {
        // The last entry of a name is the one that counts.
        let options = text_init_options(&self.choice, cache, false)
            .with_environment(environment.clone())
            .with_session_config("session.intra_op.allow_spinning", "1");
        let model = fastembed::TextEmbedding::try_new(options)?;
        self.spinning = Some(with_legacy_tokenization(model, &self.choice)?);
        Ok(())
    }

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
            Variant::New(size) => Ok(self.new.embed(texts, Some(size))?),
            Variant::Spinning(size) => {
                let model = self.spinning.as_ref().context("not loaded")?;
                Ok(model.embed(texts, Some(size))?)
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Both releases run like lengths together, and the new one stops at 2,048
    /// padded tokens: 8 texts of 256 tokens, 4 of 512. What is less than a batch
    /// goes first when the short texts are the ones left alone.
    #[test]
    fn a_call_is_cut_into_the_batches_of_each_release() {
        let long = [512; 32];
        assert_eq!(Variant::Old(16).batches(&long), [8192; 2]);
        assert_eq!(Variant::New(16).batches(&long), [2048; 8]);
        assert_eq!(Variant::New(16).batches(&[4096, 10]), [10, 4096]);

        let mixed = [[512, 10].repeat(8), vec![256; 16]].concat();
        assert_eq!(Variant::Old(16).batches(&mixed), [16 * 256, 16 * 512]);
        let new = [8 * 10, 8 * 256, 8 * 256, 4 * 512, 4 * 512];
        assert_eq!(Variant::New(16).batches(&mixed), new);

        let partial = [vec![20; 4], vec![100; 16]].concat();
        assert_eq!(Variant::Old(16).batches(&partial), [16 * 100, 4 * 100]);
        assert_eq!(Variant::New(16).batches(&partial), [4 * 20, 16 * 100]);
    }
}
