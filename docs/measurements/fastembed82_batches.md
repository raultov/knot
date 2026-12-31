# fastembed 8.0.0 → 8.2.0 and the size of the inference batches (issue #306)

Measured 2026-12-31 on an AMD Ryzen 9 7950X (16 cores, 32 threads) with
`tools/embed-parity`, which is committed and can be run again.

- old: knot 1.40.0, fastembed 8.0.0. A call of 128 entities (`--batch-size`)
  is one inference batch, in the order the entities arrive;
- new: fastembed 8.2.0. A call still has 128 entities, and the model runs 16
  of them at a time (`MAX_INFERENCE_BATCH` in `src/pipeline/runner.rs`),
  which fastembed groups by token length.

**Result**

| | knot 1.40.0 | new |
|---|---|---|
| Tokens computed that are padding, full index of knot | 63% | 15% |
| Full index of 1,942 entities, MiniLM: time (8 cores of a busy machine) | 217 s | 83 s |
| Full index of 1,942 entities, MiniLM: peak memory | 4.3 GiB | 1.3 GiB |
| Token IDs, vectors and top 10s of both models | | identical |

Existing indexes stay valid for both models: no re-index is needed. A search
embeds one query at a time and does not get faster.

## What changes in fastembed

Read in the sources of 8.0.0, 8.1.0 to 8.1.2 and 8.2.0:

- **Dependencies**: `ort` =2.0.0-rc.15, `tokenizers` 1.0 and Rust 1.88, as
  8.0.0. ONNX Runtime does not move, nor does the version documented for
  `ort-load-dynamic`.
- **8.1.x** adds EmbeddingGemma 2 behind a feature knot does not enable.
- **Batches by length** (8.2.0): `embed` encodes the texts without padding,
  sorts them by token count, runs them `batch_size` at a time and puts each
  vector back at the place of its text. It sorts 8 batches at a time, not the
  whole call: the 128 entities of a call are sorted together at 16, but not
  below, nor with a `--batch-size` above 128.
- **The tokenizer** is still the public field, and the new batching reads its
  padding and truncation there, so BGE's tokens as fastembed 6 matched them
  (issue #65) are kept.
- **Defaults**: the same but for a new `sessions`, 1, which leaves the threads
  as they were.

The upgrade alone brings knot nothing: one inference batch holds the whole
call, so there is nothing to group.

## Padding

A model computes every text of an inference batch at the length of the
longest one, up to 512 tokens. Real tokens, and tokens computed in each way,
for the captured calls of `tools/embed-parity/batches.jsonl` (`embed-parity
tokens`, AllMiniLML6V2; the counts of BGE differ by less than 0.1%):

| Calls | Tokens of a text: median (min–max) | Real tokens | 8.0.0, 128 (knot 1.40) | 8.0.0, 64 | 8.0.0, 32 | 8.0.0, 16 | 8.2.0, 64 | 8.2.0, 32 | 8.2.0, 16 (now) |
|---|---|---|---|---|---|---|---|---|---|
| Whole run | – | 1,559,510 | 4,194,560 (63%) | 3,743,360 (58%) | 3,242,941 (52%) | 2,810,149 (45%) | 2,805,376 (44%) | 2,140,576 (27%) | 1,824,720 (15%) |
| Mixed, call 10 | 166 (64–512) | 25,509 | 65,536 (61%) | 56,384 (55%) | 54,912 (54%) | 47,456 (46%) | 43,200 (41%) | 32,992 (23%) | 28,704 (11%) |
| Mixed, call 70 | 82 (34–512) | 13,477 | 65,536 (79%) | 43,072 (69%) | 32,416 (58%) | 24,144 (44%) | 37,824 (64%) | 23,936 (44%) | 17,440 (23%) |
| Similar | 60 (50–70) | 7,579 | 8,960 (15%) | 8,960 (15%) | 8,928 (15%) | 8,832 (14%) | 8,256 (8%) | 7,872 (4%) | 7,712 (2%) |

*Whole run*: the 75 calls of a full index of knot at v1.40.0, 9,587 entities.
*Mixed*: two calls of that run with code and Markdown sections. *Similar*: a
call filled with the texts of 50 to 70 tokens only, the case against small
batches: little padding to save, and little work in each to share between the
cores.

A sort is what makes small batches pay: at 16 texts in order of arrival, 45%
of the tokens are still padding.

## Parity

The gate compares what each side ships: 128 passages per call, one inference
batch on 8.0.0 and batches of 16 on 8.2.0, and queries one at a time. The
texts are the 625 of `corpus.jsonl` and the 384 of `batches.jsonl`; each of
the 600 real texts of the corpus is a query against all of them. In the mixed
collection the new side re-embedded every other passage, as an incremental
run leaves one.

| Model | Against 8.0.0 at 128 | Token IDs differing | Max abs. component diff (corpus / captured / queries) | Min cosine | Top-10 identical, old passages | Top-10 identical, mixed passages |
|---|---|---|---|---|---|---|
| AllMiniLML6V2 | 8.2.0, 16 | 0 / 1009 | 0.0e0 / 0.0e0 / 0.0e0 | 1.00000000 | 600 / 600 | 600 / 600 |
| BGEBaseENV15 | 8.2.0, 16 | 0 / 1009 | 0.0e0 / 0.0e0 / 0.0e0 | 1.00000000 | 600 / 600 | 600 / 600 |

The difference is exactly 0, well within the tolerance (component diff
≤ 1e-5, cosine ≥ 0.99999, every top 10 identical). So is that of all the
other ways of the tables below for AllMiniLML6V2 (`parity --all-shapes`): on
this processor, neither the padding nor the number of texts changes a
component of a vector. This was not measured on processors with other
instruction sets, where a rounding difference is possible. knot 1.40.0 would
have it as well: the texts that share a batch change from one run to the
next with the order in which the files are parsed.

**Negative control.** Without knot's fix-up of the tokenizer on the new side
(`parity --models BGEBaseENV15 --without-legacy-tokens`), the gate fails:
the token IDs differ for 3 of the 1,009 texts, the lower-case, mixed-case and
in-code forms of BGE's special tokens. Their vectors differ by up to 9.8e-2
per component, down to a cosine of 0.80, while every top 10 still matches.

An ignored unit test embeds 53 short and long entities in one call and checks
each vector against the one the entity has alone
(`short_and_long_entities_keep_the_vectors_they_have_alone`), and the index
lifecycle E2E suite compares the vectors of an index made in batches of 8
with those of one made in batches of 16.

## Time per call

Each round embeds one captured call of 128 texts in every way, one after
another, so that a change of the machine's load falls on all of them. *8.0.0
sorted* includes the count of the tokens, the sort and the restoring of the
order. BGE-base leaves it out, to save time.

<!-- timings: begin -->
`taskset -c 8-15 embed-parity bench 1`: on 8 cores, while other programs were
using the machine.

8 threads. Each round embeds one call of 128 texts in every way, interleaved; median (min–max) of the rounds. The last column divides the time of each round by that of the first way in the same round: below 1 is faster.

### AllMiniLML6V2, mixed (batch 10, 128 texts, 25509 tokens), 3 rounds

| Way | Padded tokens (padding) | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.0.0, 128 (knot 1.40) | 65536 (61%) | 67.27 (66.17–71.39) | 131 | 1.00 (1.00–1.00) |
| 8.0.0, 64 | 56384 (55%) | 49.74 (29.20–50.55) | 113 | 0.70 (0.43–0.76) |
| 8.0.0, 32 | 54912 (54%) | 46.41 (39.51–49.51) | 108 | 0.69 (0.59–0.70) |
| 8.0.0, 16 | 47456 (46%) | 40.38 (22.68–40.93) | 109 | 0.57 (0.34–0.62) |
| 8.0.0 sorted, 64 | 43200 (41%) | 38.91 (25.14–43.54) | 115 | 0.54 (0.37–0.66) |
| 8.0.0 sorted, 32 | 32992 (23%) | 26.29 (23.63–26.98) | 102 | 0.37 (0.35–0.41) |
| 8.0.0 sorted, 16 | 28704 (11%) | 20.12 (19.69–23.16) | 90 | 0.30 (0.28–0.34) |
| 8.2.0, 128 | 65536 (61%) | 65.20 (62.63–66.95) | 127 | 0.95 (0.91–1.00) |
| 8.2.0, 64 | 43200 (41%) | 36.75 (36.04–37.72) | 109 | 0.55 (0.50–0.57) |
| 8.2.0, 32 | 32992 (23%) | 23.45 (23.39–25.82) | 91 | 0.35 (0.33–0.39) |
| 8.2.0, 16 | 28704 (11%) | 18.72 (17.80–19.00) | 83 | 0.28 (0.25–0.28) |
| 8.0.0, one by one | 25509 (0%) | 13.02 (12.81–13.12) | 65 | 0.19 (0.18–0.20) |

### AllMiniLML6V2, similar (batch 1, 128 texts, 7579 tokens), 3 rounds

| Way | Padded tokens (padding) | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.0.0, 128 (knot 1.40) | 8960 (15%) | 4.31 (3.96–5.50) | 62 | 1.00 (1.00–1.00) |
| 8.0.0, 64 | 8960 (15%) | 4.02 (3.98–4.59) | 57 | 0.92 (0.83–1.02) |
| 8.0.0, 32 | 8928 (15%) | 3.85 (3.59–4.01) | 55 | 0.89 (0.65–1.01) |
| 8.0.0, 16 | 8832 (14%) | 3.41 (3.38–3.88) | 49 | 0.79 (0.62–0.98) |
| 8.0.0 sorted, 64 | 8256 (8%) | 3.96 (3.36–4.01) | 61 | 0.78 (0.72–1.01) |
| 8.0.0 sorted, 32 | 7872 (4%) | 3.43 (3.05–3.74) | 56 | 0.71 (0.62–0.94) |
| 8.0.0 sorted, 16 | 7712 (2%) | 3.13 (3.02–3.57) | 52 | 0.70 (0.57–0.90) |
| 8.2.0, 128 | 8960 (15%) | 4.92 (4.14–5.29) | 70 | 0.96 (0.90–1.34) |
| 8.2.0, 64 | 8256 (8%) | 3.50 (3.36–3.88) | 54 | 0.78 (0.64–0.98) |
| 8.2.0, 32 | 7872 (4%) | 3.13 (2.84–3.54) | 51 | 0.66 (0.57–0.89) |
| 8.2.0, 16 | 7712 (2%) | 2.87 (2.72–3.61) | 48 | 0.67 (0.50–0.91) |
| 8.0.0, one by one | 7579 (0%) | 4.85 (4.61–5.24) | 82 | 1.07 (0.95–1.23) |

### BGEBaseENV15, mixed (batch 10, 128 texts, 25509 tokens), 3 rounds

| Way | Padded tokens (padding) | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.0.0, 128 (knot 1.40) | 65536 (61%) | 200.87 (183.83–201.99) | 392 | 1.00 (1.00–1.00) |
| 8.0.0, 64 | 56384 (55%) | 171.65 (155.64–175.00) | 390 | 0.85 (0.85–0.87) |
| 8.0.0, 32 | 54912 (54%) | 148.95 (146.77–159.60) | 347 | 0.74 (0.73–0.87) |
| 8.0.0, 16 | 47456 (46%) | 129.68 (99.24–170.16) | 350 | 0.71 (0.49–0.84) |
| 8.2.0, 128 | 65536 (61%) | 191.16 (167.50–331.03) | 373 | 0.95 (0.91–1.64) |
| 8.2.0, 64 | 43200 (41%) | 108.93 (99.53–197.48) | 323 | 0.54 (0.54–0.98) |
| 8.2.0, 32 | 32992 (23%) | 89.65 (65.47–130.96) | 348 | 0.45 (0.36–0.65) |
| 8.2.0, 16 | 28704 (11%) | 68.21 (53.23–102.57) | 304 | 0.34 (0.29–0.51) |
| 8.0.0, one by one | 25509 (0%) | 44.84 (43.77–92.19) | 225 | 0.24 (0.22–0.46) |

### BGEBaseENV15, similar (batch 1, 128 texts, 7579 tokens), 3 rounds

| Way | Padded tokens (padding) | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.0.0, 128 (knot 1.40) | 8960 (15%) | 21.99 (16.81–25.05) | 314 | 1.00 (1.00–1.00) |
| 8.0.0, 64 | 8960 (15%) | 17.76 (16.43–23.53) | 254 | 0.94 (0.81–0.98) |
| 8.0.0, 32 | 8928 (15%) | 19.92 (19.51–67.40) | 286 | 1.16 (0.91–2.69) |
| 8.0.0, 16 | 8832 (14%) | 19.96 (13.18–20.42) | 289 | 0.82 (0.78–0.91) |
| 8.2.0, 128 | 8960 (15%) | 17.11 (15.50–19.97) | 244 | 0.91 (0.68–0.92) |
| 8.2.0, 64 | 8256 (8%) | 12.94 (12.48–18.80) | 201 | 0.77 (0.50–0.86) |
| 8.2.0, 32 | 7872 (4%) | 12.56 (12.54–16.27) | 204 | 0.74 (0.50–0.75) |
| 8.2.0, 16 | 7712 (2%) | 18.72 (11.09–20.60) | 311 | 0.75 (0.66–0.94) |
| 8.0.0, one by one | 7579 (0%) | 31.07 (22.39–105.14) | 525 | 1.85 (1.02–4.20) |

### One query at a time (200 queries), ms

| Model | 8.0.0 p50 | 8.2.0 p50 | 8.0.0 p95 | 8.2.0 p95 |
|---|---|---|---|---|
| AllMiniLML6V2 | 9.25 | 9.18 | 19.44 | 19.55 |
| BGEBaseENV15 | 70.52 | 69.86 | 991.09 | 849.32 |
<!-- timings: end -->

- **The upgrade alone** (*8.2.0, 128*) changes nothing, as expected.
- **Smaller batches** save time on 8.0.0 too: less padding, and less time for
  each token computed.
- **The sort** gives most of the rest: at 16, the mixed call takes about half
  the time it takes in order of arrival. Its cost is within the noise. Made by
  fastembed 8.2.0 it is worth what it is made by knot on 8.0.0, so knot
  leaves it to fastembed.
- **Similar lengths** are no slower in small batches: 16 is faster than 128
  even with little padding to save.
- **A search**, one query at a time, takes the same time.

## Full index

Full `knot-indexer --clean` runs of 1,942 entities (part of knot's own
sources and docs), both builds alternating against the same databases; peak
memory is the maximum resident set of the indexer (`/usr/bin/time`). The time
includes the parsing and the writes to Qdrant and Neo4j.

<!-- full index: begin -->
Full index of 1942 entities, AllMiniLML6V2, 3 runs of each, alternating, on 8 CPUs; load average before the end: 193.75 174.83 127.61

| | Wall time in s: median (min–max) | Peak memory in MiB: median (min–max) |
|---|---|---|
| knot 1.40.0 (fastembed 8.0.0, batches of 128) | 216.9 (140.4–235.1) | 4378 (4341–4407) |
| this change (fastembed 8.2.0, batches of 16) | 83.2 (80.0–164.4) | 1293 (1280–1297) |
| new / old, pair by pair | 0.59 (0.37–0.70) | 0.29 (0.29–0.30) |
<!-- full index: end -->

## Why 16

- **Not 32 or more**: more of what the model computes is padding (27% at 32
  in the whole run, 15% at 16), and the memory grows with the batch.
- **Not one by one**: there is no padding at all, and the mixed call is
  faster still. But a short text is too little work to share between the
  cores: the similar call gains nothing over knot 1.40.0. Many repositories
  hold mostly short entities, and the more cores, the less a single text
  keeps them busy. At 16 both calls are faster than before.
- **Not between the two**: fastembed sorts 8 inference batches at a time, so
  16 is the least that sorts the 128 entities of a call together.

The cap is a constant, not an option: `--batch-size` still sets how many
entities a call holds, a smaller one is used as it is, and the batches
written to the databases do not change.

## Not covered

- Other processors: see *Parity* for the vectors. The times are of one
  machine.
- `Embedder::embed` is public and keeps `batch_size` as the caller's choice:
  a library user who calls it with 128 has the old batches.
