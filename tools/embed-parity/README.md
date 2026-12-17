# embed-parity

Parity gate and benchmark for a fastembed upgrade (issue #160). One binary
links the previous release, fastembed 7.8.2 with tokenizers 0.23 and knot
1.28's tokenizer fix-up, next to the fastembed knot builds with now. knot's
side is loaded through knot's own `text_init_options` and
`with_legacy_tokenization`. Both releases pin `ort` 2.0.0-rc.15, so they run
in one ONNX Runtime environment: any difference comes from tokenization or
from fastembed itself.

It is its own Cargo workspace, never built by knot's `cargo build` or
`cargo test`.

## Run

```bash
cd tools/embed-parity
cargo run --release -- parity        # the gate: exit 1 outside the tolerance
cargo run --release -- bench 5       # timings, 5 interleaved runs per measure
```

Both read the models from `KNOT_FASTEMBED_CACHE_DIR` (default
`~/.cache/knot/fastembed_cache`, the layout both releases share) and download
what is missing. `parity --models BGEBaseENV15` checks one model.
`parity --without-legacy-tokens` skips knot's fix-up on the new side: this
negative control must fail for BGEBaseENV15, which shows the gate sees
token drift.

## The gate

For AllMiniLML6V2 and BGEBaseENV15, over every text of `corpus.jsonl`:

- the token IDs of both sides are identical;
- passage and query vectors (BGE queries with knot's instruction prefix)
  agree within 1e-5 per component, at a cosine of at least 0.99999;
- with every real text used as a query, the new side's top 10 is identical
  in order to the old side's, both against passages the old side embedded
  and against a collection in which every other passage was re-embedded by
  the new side, as incremental runs leave one.

A top-10 check alone is not enough: in #65 it stayed at 100% while three
BGE texts changed their token IDs.

## The corpus

`corpus.jsonl` holds one JSON object per line (`source`, `label`, `text`):

- 600 real texts: the distinct `embed_text` values knot indexes for knot's
  own repository at commit 947ec20, the first 600 by entity UUID. They cover
  Rust sources, the test fixtures in a dozen languages, and Markdown docs.
- 25 synthetic texts: accented Latin, CJK, Cyrillic, Arabic, Thai and
  Devanagari, emoji and ZWJ sequences, combining marks, full-width forms,
  control and whitespace characters, code in several languages, the five
  BERT special tokens in upper, lower and mixed case, glued and inside code,
  and a text far beyond the 512-token truncation.

Regenerate it from a checkout with `cargo run --release -- corpus <repo> 600 > corpus.jsonl`.
