//! Stage 4 — Embed: vector generation via fastembed.
//!
//! Uses the `fastembed` crate (pure-Rust ONNX inference) to embed the
//! `embed_text` of every [`ParsedEntity`] into a high-dimensional vector.
//!
//! The model is selectable via `KNOT_EMBED_MODEL` (see [`model`]); the
//! default is `AllMiniLML6V2` (384-dim, symmetric), and `BGEBaseENV15`
//! (768-dim) is asymmetric — the query carries BAAI's instruction prefix,
//! the passage does not. For instruction-aware
//! models, knot applies the asymmetric retrieval prefixes itself — see the
//! `model` module doc for why (`TextEmbedding::embed` takes texts verbatim).
//!
//! All entities are embedded in a single batched call to maximize throughput.

use anyhow::Result;
use tracing::{debug, info};

use crate::models::{EmbeddedEntity, ParsedEntity};

use anyhow::Context;

use fastembed::{TextEmbedding, TextInitOptions};
use tokenizers::Tokenizer;

mod download;
pub mod model;
pub mod runtime;

pub use model::{DEFAULT_EMBED_MODEL, EmbedModelChoice};

/// Load `choice` from `cache_dir` with the tokenization the existing indexes
/// were built with: see [`EmbedModelChoice::legacy_normalized_special_tokens`].
/// What the cache lacks is downloaded, again with the certificates of the system
/// when that of the server is from none of Mozilla's authorities.
fn load_model(
    choice: &EmbedModelChoice,
    cache_dir: &std::path::Path,
    show_download_progress: bool,
) -> Result<TextEmbedding> {
    let load =
        || TextEmbedding::try_new(text_init_options(choice, cache_dir, show_download_progress));
    let model = match load() {
        Err(error) if download::distrusts_certificate(&error) => {
            let error = anyhow::Error::from(error);
            info!("{error:#}. Trying again with the certificates of the system…");
            download::fetch_with_system_certificates(choice, cache_dir, show_download_progress)?;
            load()
        }
        loaded => loaded,
    };
    let model = model.context("Failed to initialise fastembed TextEmbedding model")?;
    with_legacy_tokenization(model, choice)
}

/// The options knot loads `choice` with from `cache_dir`.
///
/// The threads of ONNX Runtime sleep as soon as they have nothing to do.
/// fastembed has them spin between two operators since 9.0, for a short text not
/// to wait for them: on 16 cores a full index then takes up to twice the time,
/// and a query no less (issue #319, `docs/measurements/fastembed9_batches.md`).
///
/// Public, as [`with_legacy_tokenization`], for the parity harness of
/// `tools/embed-parity`, which loads knot's model next to the previous
/// fastembed release's in one ONNX Runtime environment.
pub fn text_init_options(
    choice: &EmbedModelChoice,
    cache_dir: &std::path::Path,
    show_download_progress: bool,
) -> TextInitOptions {
    TextInitOptions::new(choice.model.clone())
        .with_cache_dir(cache_dir.to_path_buf())
        .with_show_download_progress(show_download_progress)
        .with_session_config("session.intra_op.allow_spinning", "0")
}

/// `model` with the tokenization the existing indexes of `choice` were
/// built with: see [`EmbedModelChoice::legacy_normalized_special_tokens`].
pub fn with_legacy_tokenization(
    mut model: TextEmbedding,
    choice: &EmbedModelChoice,
) -> Result<TextEmbedding> {
    if !choice.legacy_normalized_special_tokens.is_empty() {
        model.tokenizer = with_normalized_special_tokens(
            &model.tokenizer,
            choice.legacy_normalized_special_tokens,
        )?;
    }
    Ok(model)
}

/// `tokenizer` with the added tokens of `contents` matched on normalized
/// text (`normalized: true`), as fastembed 6 registered them: BGE's
/// lowercasing normalizer then makes `[sep]` its `[SEP]` token. A tokenizer
/// is read-only since tokenizers 1.0, so it is serialized, the flag set on
/// those entries, and the JSON loaded back; every ID, the padding and the
/// truncation stay as fastembed set them.
fn with_normalized_special_tokens(tokenizer: &Tokenizer, contents: &[&str]) -> Result<Tokenizer> {
    let json = tokenizers::to_json(tokenizer)
        .map_err(|e| anyhow::anyhow!("Failed to serialize the tokenizer: {e}"))?;
    let mut json: serde_json::Value =
        serde_json::from_str(&json).context("Failed to read the serialized tokenizer")?;
    let mut missing: Vec<&str> = contents.to_vec();
    for token in json["added_tokens"].as_array_mut().into_iter().flatten() {
        if let Some(content) = token["content"].as_str()
            && let Some(at) = missing.iter().position(|wanted| *wanted == content)
        {
            missing.remove(at);
            token["normalized"] = serde_json::Value::Bool(true);
        }
    }
    if !missing.is_empty() {
        anyhow::bail!(
            "Failed to register the special tokens: the tokenizer has no added token {}",
            missing.join(", ")
        );
    }
    tokenizers::from_json(&json.to_string())
        .map_err(|e| anyhow::anyhow!("Failed to register the special tokens: {e}"))
}

/// Wrapper around the fastembed [`TextEmbedding`] model.
pub struct Embedder {
    model: TextEmbedding,
    cache_dir: std::path::PathBuf,
    choice: EmbedModelChoice,
}

impl Embedder {
    pub fn cache_dir_path(p: &std::path::Path) -> std::path::PathBuf {
        p.to_path_buf()
    }

    pub fn reinit(&mut self) -> Result<()> {
        let fresh = load_model(&self.choice, &self.cache_dir, false)
            .context("Failed to reinit fastembed TextEmbedding model")?;
        self.model = fresh;
        Ok(())
    }

    /// Initialize the embedding model resolved from the environment
    /// (`KNOT_EMBED_MODEL`, defaulting to `DEFAULT_EMBED_MODEL`).
    ///
    /// Signature kept binary-compatible for library consumers (knot-server
    /// holds `Embedder::init(cache_dir)` from the published crate).
    ///
    /// On first run this will download the ONNX model weights (~440 MB for
    /// the opt-in BGEBaseENV15, ~23 MB for the default AllMiniLML6V2) and
    /// cache them locally. Subsequent runs load from cache.
    pub fn init(cache_dir: std::path::PathBuf) -> Result<Self> {
        let choice = EmbedModelChoice::from_env()
            .map_err(|e| anyhow::anyhow!("Invalid KNOT_EMBED_MODEL: {e}"))?;
        Self::init_with_model(cache_dir, choice)
    }

    /// Initialize with an explicit model choice (used by tests and callers
    /// that already resolved configuration).
    pub fn init_with_model(
        cache_dir: std::path::PathBuf,
        choice: EmbedModelChoice,
    ) -> Result<Self> {
        info!(
            "Initialising fastembed model ({} dim {}) in {}…",
            choice.model,
            choice.dim,
            cache_dir.display()
        );

        // Before any model download: a dynamic build without a usable ONNX
        // Runtime fails here with a message naming ORT_DYLIB_PATH (#54).
        runtime::ensure_loaded()?;

        std::fs::create_dir_all(&cache_dir).context("Failed to create fastembed cache dir")?;

        let model = load_model(&choice, &cache_dir, true)?;

        info!("Embedding model ready");
        Ok(Self {
            model,
            cache_dir,
            choice,
        })
    }

    /// The resolved model's native vector dimension (for config validation).
    pub fn dim(&self) -> u64 {
        self.choice.dim
    }

    /// The resolved model's wire name (query-time guard reports).
    pub fn model_name(&self) -> &'static str {
        EmbedModelChoice::supported()
            .iter()
            .find(|(_, c)| c == &self.choice)
            .map(|(name, _)| *name)
            .unwrap_or("unknown")
    }

    /// Embed a batch of [`ParsedEntity`] records and return [`EmbeddedEntity`] values.
    ///
    /// `batch_size` controls how many texts are passed to the ONNX runtime at once.
    /// Tuning this trades memory usage against throughput.
    pub fn embed(
        &mut self,
        entities: Vec<ParsedEntity>,
        batch_size: usize,
    ) -> Result<Vec<EmbeddedEntity>> {
        if entities.is_empty() {
            return Ok(vec![]);
        }

        let repo_name = entities[0].repo_name.clone();

        // Passages carry the model's passage prefix; symmetric models keep
        // the texts byte-identical to the pre-change embed_text so existing
        // vector semantics are untouched.
        let passages: Vec<String>;
        let texts: Vec<&str> = if self.choice.passage_prefix.is_empty() {
            entities.iter().map(|e| e.embed_text.as_str()).collect()
        } else {
            passages = entities
                .iter()
                .map(|e| format!("{}{}", self.choice.passage_prefix, e.embed_text))
                .collect();
            passages.iter().map(String::as_str).collect()
        };

        debug!(
            "[{repo_name}] Embedding {} entities (batch_size={})…",
            texts.len(),
            batch_size
        );

        let vectors = self
            .model
            .embed(texts, Some(batch_size))
            .context("fastembed embedding failed")?;

        let embedded = pair_vectors(entities, vectors, &repo_name)?;

        debug!(
            "[{repo_name}] Embedding complete — {} vectors produced",
            embedded.len()
        );
        Ok(embedded)
    }

    /// Embed a single text query and return the vector.
    ///
    /// This is used by the MCP server for runtime query embedding.
    ///
    /// For asymmetric models the query carries the model's query prefix
    /// (`query: `, `Represent this sentence…`, `search_query: `). It is
    /// applied here, not by fastembed's `query_embed`, whose prompts could
    /// change with a release: the vectors must stay compatible with the
    /// existing indexes (see the `model` module doc).
    pub fn embed_query(&mut self, query: &str) -> Result<Vec<f32>> {
        let text = if self.choice.query_prefix.is_empty() {
            query.to_owned()
        } else {
            format!("{}{}", self.choice.query_prefix, query)
        };

        let vectors = self
            .model
            .embed(vec![&text], Some(1))
            .context("fastembed query embedding failed")?;

        vectors
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("No vector returned for query"))
    }
}

/// Each entity with its vector, in order. A count mismatch is an error, in
/// release builds too: zipping would silently drop the entities left without
/// a vector, from both stores, while the index state still records their
/// files as indexed (issue #93).
fn pair_vectors(
    entities: Vec<ParsedEntity>,
    vectors: Vec<Vec<f32>>,
    repo_name: &str,
) -> Result<Vec<EmbeddedEntity>> {
    anyhow::ensure!(
        vectors.len() == entities.len(),
        "[{repo_name}] the embedding model returned {} vector(s) for {} entities",
        vectors.len(),
        entities.len()
    );
    Ok(entities
        .into_iter()
        .zip(vectors)
        .map(|(entity, vector)| EmbeddedEntity { entity, vector })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{EntityKind, ParsedEntity};
    use crate::pipeline::runner::MAX_INFERENCE_BATCH;
    use std::str::FromStr;

    /// The token IDs `tokenizer` gives `text`, special tokens added, as
    /// fastembed encodes it.
    fn encoded_ids(tokenizer: &Tokenizer, text: &str) -> Vec<u32> {
        let encodings = tokenizer
            .encode(text, &tokenizers::EncodeOptions::default())
            .wait()
            .expect("encode");
        encodings[0].ids().to_vec()
    }

    /// A BERT-style tokenizer: lowercasing normalizer, special tokens
    /// matched on raw text (`normalized: false`), as BGE's `tokenizer.json`.
    const MINI_BERT: &str = r###"{
      "version": "1.0", "truncation": null, "padding": null,
      "added_tokens": [
        {"id": 0, "content": "[PAD]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true},
        {"id": 1, "content": "[UNK]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true},
        {"id": 2, "content": "[CLS]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true},
        {"id": 3, "content": "[SEP]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true},
        {"id": 4, "content": "[MASK]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true}
      ],
      "normalizer": {"type": "BertNormalizer", "clean_text": true, "handle_chinese_chars": true, "strip_accents": null, "lowercase": true},
      "pre_tokenizer": {"type": "BertPreTokenizer"},
      "post_processor": {
        "type": "TemplateProcessing",
        "single": [{"SpecialToken": {"id": "[CLS]", "type_id": 0}}, {"Sequence": {"id": "A", "type_id": 0}}, {"SpecialToken": {"id": "[SEP]", "type_id": 0}}],
        "pair": [{"SpecialToken": {"id": "[CLS]", "type_id": 0}}, {"Sequence": {"id": "A", "type_id": 0}}, {"SpecialToken": {"id": "[SEP]", "type_id": 0}}, {"Sequence": {"id": "B", "type_id": 1}}, {"SpecialToken": {"id": "[SEP]", "type_id": 1}}],
        "special_tokens": {
          "[CLS]": {"id": "[CLS]", "ids": [2], "tokens": ["[CLS]"]},
          "[SEP]": {"id": "[SEP]", "ids": [3], "tokens": ["[SEP]"]}
        }
      },
      "decoder": {"type": "WordPiece", "prefix": "##", "cleanup": true},
      "model": {
        "type": "WordPiece", "unk_token": "[UNK]", "continuing_subword_prefix": "##", "max_input_chars_per_word": 100,
        "vocab": {"[PAD]": 0, "[UNK]": 1, "[CLS]": 2, "[SEP]": 3, "[MASK]": 4, "a": 5, "b": 6, "[": 7, "]": 8, "sep": 9, "mask": 10, "values": 11}
      }
    }"###;

    /// Issue #160: on the read-only tokenizers 1.0 tokenizer, BGE's special
    /// tokens still match in any case once re-registered, under the IDs
    /// they had; a token the tokenizer lacks is an error, not a silent skip.
    #[test]
    fn normalized_special_tokens_match_in_any_case_and_keep_their_ids() {
        let tokenizer = tokenizers::from_str(MINI_BERT).expect("tokenizer");
        assert_eq!(encoded_ids(&tokenizer, "a [SEP] b"), [2, 5, 3, 6, 3]);
        assert_eq!(encoded_ids(&tokenizer, "a [sep] b"), [2, 5, 7, 9, 8, 6, 3]);

        let legacy = with_normalized_special_tokens(
            &tokenizer,
            &["[CLS]", "[MASK]", "[PAD]", "[SEP]", "[UNK]"],
        )
        .expect("re-registered");
        for text in ["a [SEP] b", "a [sep] b", "a [Sep] b"] {
            assert_eq!(encoded_ids(&legacy, text), [2, 5, 3, 6, 3], "{text}");
        }
        assert_eq!(encoded_ids(&legacy, "values[Mask]"), [2, 11, 4, 3]);
        assert_eq!(legacy.get_vocab_size(true), tokenizer.get_vocab_size(true));

        let error = with_normalized_special_tokens(&tokenizer, &["[SEP]", "[NOPE]"])
            .err()
            .expect("a missing token is an error");
        assert!(error.to_string().contains("[NOPE]"), "{error}");
    }

    /// Issue #319: fastembed has the idle threads of ONNX Runtime spin unless
    /// told otherwise, and a full index on 16 cores then took twice the time.
    #[test]
    fn no_model_is_loaded_with_threads_that_spin() {
        for (name, choice) in EmbedModelChoice::supported() {
            let options = text_init_options(choice, std::path::Path::new("cache"), false);
            let spinning: Vec<&str> = options
                .session_config
                .iter()
                .filter(|(key, _)| key == "session.intra_op.allow_spinning")
                .map(|(_, value)| value.as_str())
                .collect();
            assert_eq!(spinning, ["0"], "{name}");
        }
    }

    fn entities(names: &[&str]) -> Vec<ParsedEntity> {
        names
            .iter()
            .map(|&name| {
                ParsedEntity::new(
                    name,
                    EntityKind::Function,
                    name,
                    None,
                    None,
                    "python",
                    "app.py",
                    1,
                    2,
                    None,
                    "demo-repo",
                )
            })
            .collect()
    }

    /// Issue #93: a vector count other than the entity count is an error
    /// naming the repository and both counts.
    #[test]
    fn pair_vectors_rejects_a_count_mismatch() {
        for vectors in [0, 1, 3] {
            let error = pair_vectors(entities(&["a", "b"]), vec![vec![0.0]; vectors], "demo-repo")
                .expect_err("count mismatch");
            assert_eq!(
                error.to_string(),
                format!(
                    "[demo-repo] the embedding model returned {vectors} vector(s) for 2 entities"
                )
            );
        }
    }

    #[test]
    fn pair_vectors_keeps_the_order() {
        let embedded = pair_vectors(
            entities(&["a", "b"]),
            vec![vec![1.0], vec![2.0]],
            "demo-repo",
        )
        .expect("equal counts");
        let pairs: Vec<(&str, f32)> = embedded
            .iter()
            .map(|e| (e.entity.name.as_str(), e.vector[0]))
            .collect();
        assert_eq!(pairs, vec![("a", 1.0), ("b", 2.0)]);
    }

    #[ignore = "Downloads ONNX model (~23MB) and requires significant memory/CPU"]
    #[test]
    fn test_embedder_init_and_embed_basic() {
        let temp_dir = tempfile::tempdir().unwrap();
        let mut embedder =
            Embedder::init(temp_dir.path().to_path_buf()).expect("Failed to init embedder");

        let entity = ParsedEntity::new(
            "TestClass",
            EntityKind::Class,
            "TestClass",
            None,
            None,
            "java",
            "Test.java",
            1,
            10,
            None,
            "test-repo",
        );

        let mut entities = vec![entity];
        entities[0].embed_text = "[class] TestClass\nFile: Test.java:1".to_string();

        let results = embedder.embed(entities, 1).expect("Failed to embed");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].vector.len(), 384); // AllMiniLML6V2 produces 384-dim vectors
    }

    /// The widest difference between two components of `a` and `b`.
    fn max_component_diff(a: &[f32], b: &[f32]) -> f32 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max)
    }

    /// Issue #306: the model runs a batch in groups of texts of like length,
    /// not in the order given, and each entity must still get the vector it
    /// has alone: `pair_vectors` checks the count, not the order. Set
    /// `KNOT_FASTEMBED_CACHE_DIR` to reuse a downloaded model.
    #[ignore = "Downloads ONNX model (~23MB) and requires significant memory/CPU"]
    #[test]
    fn short_and_long_entities_keep_the_vectors_they_have_alone() {
        let temp_dir = tempfile::tempdir().unwrap();
        let cache = std::env::var_os("KNOT_FASTEMBED_CACHE_DIR")
            .map_or_else(|| temp_dir.path().to_path_buf(), Into::into);
        let choice = EmbedModelChoice::from_str(DEFAULT_EMBED_MODEL).expect("default model");
        let mut embedder = Embedder::init_with_model(cache, choice).expect("init");

        let names: Vec<String> = (0..3 * MAX_INFERENCE_BATCH + 5)
            .map(|i| format!("step_{i}"))
            .collect();
        let mut batch = entities(&names.iter().map(String::as_str).collect::<Vec<_>>());
        for (i, entity) in batch.iter_mut().enumerate() {
            let sentences = [1, 60, 7][i % 3];
            entity.embed_text = format!("{} reads table {i}. ", entity.name).repeat(sentences);
        }
        let alone: Vec<Vec<f32>> = batch
            .iter()
            .map(|entity| {
                let embedded = embedder.embed(vec![entity.clone()], 1).expect("one entity");
                embedded[0].vector.clone()
            })
            .collect();
        let together = embedder.embed(batch, MAX_INFERENCE_BATCH).expect("batch");

        assert_eq!(together.len(), names.len());
        for (i, embedded) in together.iter().enumerate() {
            assert_eq!(embedded.entity.name, names[i]);
            for (j, vector) in alone.iter().enumerate() {
                let diff = max_component_diff(&embedded.vector, vector);
                assert_eq!(
                    diff <= 1e-5,
                    i == j,
                    "entity {i} against {j} alone: {diff:e}"
                );
            }
        }
    }

    #[ignore = "Downloads ONNX model (~23MB) and requires significant memory/CPU"]
    #[test]
    fn test_embedder_embed_query() {
        let temp_dir = tempfile::tempdir().unwrap();
        let mut embedder =
            Embedder::init(temp_dir.path().to_path_buf()).expect("Failed to init embedder");
        let vector = embedder
            .embed_query("How to implement a singleton in Java?")
            .expect("Failed to embed query");

        assert_eq!(vector.len(), 384);
    }

    /// Asymmetric-prefix proof: for BGE the query embeds with the
    /// instruction prefix and the passage without it, so identical input
    /// text takes two different vectors. Pinned here (behind the ignore)
    /// because the prefix band is glued into `embed_query`/`embed`.
    /// Issue #65: fastembed 7 stopped matching `[sep]` as BGE's `[SEP]`
    /// token; knot registers the special tokens again so the token IDs, and
    /// so the vectors, stay those fastembed 6 produced. Set
    /// `KNOT_FASTEMBED_CACHE_DIR` to reuse a downloaded model.
    #[ignore = "Downloads the BGEBaseENV15 ONNX model and requires network"]
    #[test]
    fn bge_matches_special_tokens_in_any_case_like_fastembed_6() {
        let temp_dir = tempfile::tempdir().unwrap();
        let cache = std::env::var_os("KNOT_FASTEMBED_CACHE_DIR")
            .map_or_else(|| temp_dir.path().to_path_buf(), Into::into);
        let choice = EmbedModelChoice::from_str("BGEBaseENV15").expect("known model");
        let mut embedder = Embedder::init_with_model(cache, choice).expect("BGE init");

        for _ in 0..2 {
            let tokenizer = &embedder.model.tokenizer;
            let ids = |text: &str| encoded_ids(tokenizer, text);
            let sep = tokenizer.token_to_id("[SEP]").expect("[SEP] id");
            let mask = tokenizer.token_to_id("[MASK]").expect("[MASK] id");
            assert_eq!(ids("a [sep] b"), ids("a [SEP] b"));
            assert_eq!(ids("a [sep] b").iter().filter(|&&id| id == sep).count(), 2);
            assert!(ids("values[Mask]").contains(&mask));
            // The re-initialised model keeps the same tokenization.
            embedder.reinit().expect("reinit");
        }
    }

    #[ignore = "Downloads the BGEBaseENV15 ONNX model and requires network"]
    #[test]
    fn bge_query_and_passage_vectors_differ_by_prefix() {
        let temp_dir = tempfile::tempdir().unwrap();
        let choice = EmbedModelChoice::from_str("BGEBaseENV15").expect("known model");
        assert_eq!(choice.passage_prefix, "", "BGE recipe: query-side only");
        let mut embedder =
            Embedder::init_with_model(temp_dir.path().to_path_buf(), choice).expect("BGE init");

        let query_a = embedder.embed_query("acquire a connection").unwrap();
        // Same text passed as a "passage" via the indexed-text path: build a
        // minimal entity whose embed_text is the same string.
        let mut entity = ParsedEntity::new(
            "get_connection",
            EntityKind::RustFunction,
            "get_connection",
            None,
            None,
            "rust",
            "src/db.rs",
            1,
            5,
            None,
            "test",
        );
        entity.embed_text = "acquire a connection".to_string();
        let embedded = embedder.embed(vec![entity], 1).expect("passage embed");
        let passage_vec = &embedded[0].vector;

        let query_b = embedder.embed_query("acquire a connection").unwrap();
        assert_eq!(query_a.len(), 768);
        assert_eq!(query_a, query_b, "query prefix must be deterministic");
        assert_ne!(
            query_a, *passage_vec,
            "BGE query vector must differ from the same text embedded as a passage"
        );
    }
}

pub fn needs_reset(batch_count: usize, interval: usize) -> bool {
    interval > 0 && batch_count > 0 && batch_count.is_multiple_of(interval)
}

#[cfg(test)]
mod reset_tests {
    use super::*;
    #[test]
    fn test_needs_reset_disabled_when_interval_zero() {
        assert!(!needs_reset(500, 0));
        assert!(!needs_reset(1000, 0));
    }
    #[test]
    fn test_needs_reset_true_exactly_at_interval() {
        assert!(needs_reset(500, 500));
        assert!(needs_reset(1000, 500));
        assert!(needs_reset(250, 250));
    }
    #[test]
    fn test_needs_reset_false_before_interval() {
        assert!(!needs_reset(499, 500));
        assert!(!needs_reset(1, 500));
    }
    #[test]
    fn test_needs_reset_false_between_intervals() {
        assert!(!needs_reset(501, 500));
        assert!(!needs_reset(999, 500));
    }
    #[test]
    fn test_needs_reset_multiples_of_interval() {
        for multiplier in 1..=10 {
            assert!(needs_reset(500 * multiplier, 500));
        }
    }
    #[test]
    fn test_needs_reset_batch_count_zero_never_resets() {
        assert!(!needs_reset(0, 500));
        assert!(!needs_reset(0, 1));
    }
}
