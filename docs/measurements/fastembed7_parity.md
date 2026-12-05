# fastembed 6.0.3 → 7.8.0 embedding parity (issue #65)

Measured 2026-12-05 with a throwaway harness, built once per fastembed
version (the two `ort` versions cannot link into one binary), loading
both models from the same cached artifacts
(`~/.cache/knot/fastembed_cache`, the hf-hub layout both versions read).

Corpus: 617 texts.
- 600 real `embed_text` values, the first by UUID among the 82,216 of the
  local dev index.
- 17 synthetic texts: accented Latin, CJK, Cyrillic, Arabic, emoji,
  combining characters, full-width forms, tabs and newlines, Rust generics,
  the five BERT special tokens in upper, lower and mixed case, and a text
  longer than the 512-token truncation.

For each text, both versions produced the token IDs and the passage and
query vectors (BGE queries carry `BGE_QUERY_PREFIX`). Retrieval: every real
text is used as a query against the 600 real passages embedded by 6.0.3,
and its top 10 is compared.

| 7.8.0 build | Model | Token IDs differing | Min cosine (same IDs) | Max abs. component diff | Top-10 identical |
|---|---|---|---|---|---|
| Oniguruma | AllMiniLML6V2 | 0 / 617 | 1.00000000 | 1.7e-7 | 100% |
| Oniguruma | BGEBaseENV15 | 3 / 617 | 1.00000000 | 3.6e-7 | 100% |
| Oniguruma + special tokens re-registered | BGEBaseENV15 | 0 / 617 | 1.00000000 | 3.6e-7 | 100% |
| fancy-regex | AllMiniLML6V2 | 0 / 617 | 1.00000000 | 1.7e-7 | 100% |
| fancy-regex | BGEBaseENV15 | 3 / 617 | 1.00000000 | 3.6e-7 | 100% |
| fancy-regex + special tokens re-registered | BGEBaseENV15 | 0 / 617 | 1.00000000 | 3.6e-7 | 100% |

The three BGE texts whose token IDs differ are synthetic: `[cls] [sep] [pad]
[unk] [mask] …`, `[Sep] mixed case and x[mask] indexing` and
`masked = values[mask]; tokens[sep]` (cosine down to 0.81). fastembed 6
registered the special tokens that BGE's `special_tokens_map.json` lists
as plain strings again with the default `normalized: true` flag, so their
lower- and mixed-case forms matched too; fastembed 7.7.1 keeps the
`normalized: false` of `tokenizer.json`. MiniLM's map already says
`normalized: false`, so it is unaffected. None of the 82,216 indexed texts
contains such a form.

knot 1.18.0 ships 7.8.0 with `fancy-regex` and registers BGE's special
tokens again (`EmbedModelChoice::legacy_normalized_special_tokens`): token IDs
are identical to 6.0.3 for every text, and vectors differ by float noise
from the ONNX Runtime 1.28 → 1.31 move only. Existing indexes need no
re-index, and no embedding-revision marker is needed.
