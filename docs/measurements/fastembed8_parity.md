# fastembed 7.8.2 → 8.0.0 embedding parity and benchmark (issue #160)

Measured 2026-12-17 on an AMD Ryzen 9 7950X (16 cores, 32 threads) with
`tools/embed-parity` of knot 1.29 to 1.40, which can be run again from there
(it has since moved on to the next upgrade, `fastembed82_batches.md`). One
binary links both releases:

- old: fastembed 7.8.2 with tokenizers 0.23.2, BGE's special tokens
  re-registered the way knot 1.28 did it (`add_special_tokens`);
- new: fastembed 8.0.0 with tokenizers 1.0.0, loaded through knot's own
  `text_init_options` and `with_legacy_tokenization`.

Both releases pin `ort` 2.0.0-rc.15, so they run in one ONNX Runtime
environment and load the models from the same cache
(`~/.cache/knot/fastembed_cache`). Any difference comes from tokenization or
from fastembed itself.

Corpus: `tools/embed-parity/corpus.jsonl`, 625 texts.
- 600 real texts: the distinct `embed_text` values knot indexes for its own
  repository at commit 947ec20, the first 600 by entity UUID. They cover Rust
  sources, the test fixtures in a dozen languages, and Markdown docs.
- 25 synthetic texts: non-Latin scripts, emoji, combining marks, full-width
  forms, control characters, the five BERT special tokens in upper, lower and
  mixed case, and a text far beyond the 512-token truncation.

## Parity

Every text is tokenized and embedded as a passage and as a query (BGE queries
carry `BGE_QUERY_PREFIX`). Retrieval: every real text is used as a query
against the 600 real passages, and its top 10 is compared in order. The mixed
collection has every other passage re-embedded by the new release, as an
incremental run leaves one.

| Model | Token IDs differing | Max abs. component diff (passages / queries) | Min cosine | Top-10 identical, old passages | Top-10 identical, mixed passages |
|---|---|---|---|---|---|
| AllMiniLML6V2 | 0 / 625 | 0 / 0 | 1.00000000 | 600 / 600 | 600 / 600 |
| BGEBaseENV15 | 0 / 625 | 0 / 0 | 1.00000000 | 600 / 600 | 600 / 600 |

The vectors are bit-identical: with the same token IDs and the same ONNX
Runtime, the model gets the same inputs. The gate's tolerance (component
diff ≤ 1e-5, cosine ≥ 0.99999, every top 10 identical) is met with margin.

**Negative control.** Without knot's fix-up on the new side
(`parity --without-legacy-tokens`), BGEBaseENV15 differs on 3 of 625 texts:
the lower-case, mixed-case and in-code forms of the special tokens (`[sep]`,
`[Sep]`, `values[mask]`). The vectors then differ by up to 9.8e-2 per
component, down to a cosine of 0.80, while every top 10 still matches. A
top-10 check alone would not have caught it, as in #65.

tokenizers 1.0 builds a read-only tokenizer, so knot can no longer call
`add_special_tokens` on it. It serializes the tokenizer, sets
`normalized: true` on BGE's five special tokens, and loads the JSON back
(`with_normalized_special_tokens`); IDs, padding and truncation stay as
fastembed set them.

**Result:** existing indexes stay valid for both models. No re-index and no
embedding-revision marker are needed.

## Benchmark

`embed-parity bench 5`: same binary, models, cache and corpus. The old and
new sides run interleaved, 5 runs per measure, after one warm-up batch each.
Times are the median (min–max) in ms. Ratio is old / new; above 1 the new
release is faster.

| Model | Measure | fastembed 7.8.2 (tokenizers 0.23) | fastembed 8.0.0 (tokenizers 1.0) | Ratio |
|---|---|---|---|---|
| AllMiniLML6V2 | tokenize corpus, one batch | 23.9 (20.8–28.0) | 3.4 (3.2–5.8) | 7.04× |
| AllMiniLML6V2 | tokenize corpus, text by text | 81.9 (79.3–84.2) | 17.3 (17.0–17.9) | 4.73× |
| AllMiniLML6V2 | embed corpus as passages | 14353.3 (14086.3–14649.4) | 14285.5 (14255.1–15126.7) | 1.00× |
| AllMiniLML6V2 | single query p50 (200 queries) | 7.80 | 7.75 | 1.01× |
| AllMiniLML6V2 | single query p95 (200 queries) | 13.27 | 14.10 | 0.94× |
| BGEBaseENV15 | tokenize corpus, one batch | 22.0 (21.5–23.6) | 3.3 (3.1–4.1) | 6.70× |
| BGEBaseENV15 | tokenize corpus, text by text | 86.1 (85.1–89.8) | 17.6 (17.4–21.3) | 4.89× |
| BGEBaseENV15 | embed corpus as passages | 54953.4 (52904.2–61211.5) | 55878.9 (53893.3–58815.6) | 0.98× |
| BGEBaseENV15 | single query p50 (200 queries) | 30.63 | 30.74 | 1.00× |
| BGEBaseENV15 | single query p95 (200 queries) | 57.09 | 56.84 | 1.00× |

Tokenization is 4.7–7× faster, in line with upstream's claim. It was already
a small share of the work: about 22 ms of the 14–55 s it takes to embed the
corpus, under 0.2%. ONNX inference takes the rest, so batch embedding (the
indexer's embed stage) and single-query embedding (each `knot search` /
`search_hybrid_context`) are unchanged within run-to-run noise. Indexing
throughput and search latency also include parsing, Qdrant and Neo4j, which
this upgrade does not touch, so they were not measured separately.

**Result:** the upgrade is maintenance, with no measurable gain for users.
It keeps knot on the maintained fastembed line and drops the Oniguruma
option.
