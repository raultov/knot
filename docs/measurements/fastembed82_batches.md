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
| Full index of 1,942 entities, AllMiniLML6V2 | 62 s, 8.3 GiB | 18 s, 1.2 GiB |
| The same on 8 cores | 76 s, 8.1 GiB | 20 s, 1.1 GiB |
| The same on 8 cores, BGEBaseENV15 | 329 s, 8.9 GiB | 101 s, 1.6 GiB |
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
order. It is left out for BGE-base, to save time.

<!-- timings: begin -->
`embed-parity bench`, one model after the other, on an idle machine.

32 threads. Each round embeds one call of 128 texts in every way, interleaved; median (min–max) of the rounds. The last column divides the time of each round by that of the first way in the same round: below 1 is faster.

### AllMiniLML6V2, mixed (batch 10, 128 texts, 25509 tokens), 3 rounds

| Way | Padded tokens (padding) | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.0.0, 128 (knot 1.40) | 65536 (61%) | 31.54 (30.91–32.40) | 62 | 1.00 (1.00–1.00) |
| 8.0.0, 64 | 56384 (55%) | 23.25 (22.91–23.47) | 53 | 0.74 (0.72–0.74) |
| 8.0.0, 32 | 54912 (54%) | 20.82 (20.46–20.83) | 49 | 0.66 (0.64–0.66) |
| 8.0.0, 16 | 47456 (46%) | 16.46 (16.09–16.48) | 44 | 0.51 (0.51–0.53) |
| 8.0.0 sorted, 64 | 43200 (41%) | 17.40 (17.26–17.67) | 52 | 0.55 (0.54–0.57) |
| 8.0.0 sorted, 32 | 32992 (23%) | 10.81 (10.69–10.97) | 42 | 0.34 (0.34–0.35) |
| 8.0.0 sorted, 16 | 28704 (11%) | 8.26 (8.20–8.37) | 37 | 0.26 (0.26–0.27) |
| 8.2.0, 128 | 65536 (61%) | 31.16 (30.94–31.60) | 61 | 1.00 (0.96–1.00) |
| 8.2.0, 64 | 43200 (41%) | 17.30 (17.26–18.56) | 51 | 0.56 (0.55–0.57) |
| 8.2.0, 32 | 32992 (23%) | 10.78 (10.77–11.07) | 42 | 0.34 (0.34–0.35) |
| 8.2.0, 16 | 28704 (11%) | 8.44 (8.18–8.51) | 38 | 0.26 (0.26–0.27) |
| 8.0.0, one by one | 25509 (0%) | 9.01 (8.92–9.23) | 45 | 0.28 (0.28–0.29) |

### AllMiniLML6V2, similar (batch 1, 128 texts, 7579 tokens), 8 rounds

| Way | Padded tokens (padding) | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.0.0, 128 (knot 1.40) | 8960 (15%) | 2.07 (2.02–2.12) | 30 | 1.00 (1.00–1.00) |
| 8.0.0, 64 | 8960 (15%) | 1.91 (1.85–1.99) | 27 | 0.93 (0.90–0.97) |
| 8.0.0, 32 | 8928 (15%) | 1.83 (1.74–1.85) | 26 | 0.88 (0.85–0.91) |
| 8.0.0, 16 | 8832 (14%) | 1.96 (1.89–2.04) | 28 | 0.96 (0.92–0.97) |
| 8.0.0 sorted, 64 | 8256 (8%) | 1.75 (1.72–1.82) | 27 | 0.86 (0.83–0.88) |
| 8.0.0 sorted, 32 | 7872 (4%) | 1.65 (1.60–1.73) | 27 | 0.81 (0.76–0.84) |
| 8.0.0 sorted, 16 | 7712 (2%) | 1.78 (1.74–1.80) | 30 | 0.86 (0.83–0.89) |
| 8.2.0, 128 | 8960 (15%) | 2.05 (1.99–2.08) | 29 | 1.00 (0.95–1.02) |
| 8.2.0, 64 | 8256 (8%) | 1.76 (1.73–1.80) | 27 | 0.86 (0.82–0.89) |
| 8.2.0, 32 | 7872 (4%) | 1.64 (1.58–1.69) | 27 | 0.80 (0.76–0.81) |
| 8.2.0, 16 | 7712 (2%) | 1.78 (1.75–1.85) | 30 | 0.88 (0.84–0.89) |
| 8.0.0, one by one | 7579 (0%) | 4.51 (4.43–4.58) | 76 | 2.18 (2.15–2.26) |

### BGEBaseENV15, mixed (batch 10, 128 texts, 25509 tokens), 3 rounds

| Way | Padded tokens (padding) | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.0.0, 128 (knot 1.40) | 65536 (61%) | 124.00 (123.84–124.71) | 242 | 1.00 (1.00–1.00) |
| 8.0.0, 64 | 56384 (55%) | 91.57 (91.46–100.53) | 208 | 0.74 (0.74–0.81) |
| 8.0.0, 32 | 54912 (54%) | 80.38 (80.20–84.98) | 187 | 0.65 (0.65–0.68) |
| 8.0.0, 16 | 47456 (46%) | 64.19 (64.14–68.31) | 173 | 0.52 (0.52–0.55) |
| 8.2.0, 128 | 65536 (61%) | 124.17 (123.86–124.53) | 243 | 1.00 (1.00–1.00) |
| 8.2.0, 64 | 43200 (41%) | 70.00 (69.94–71.92) | 207 | 0.56 (0.56–0.58) |
| 8.2.0, 32 | 32992 (23%) | 44.98 (44.76–46.41) | 175 | 0.36 (0.36–0.37) |
| 8.2.0, 16 | 28704 (11%) | 36.21 (36.05–36.28) | 161 | 0.29 (0.29–0.29) |
| 8.0.0, one by one | 25509 (0%) | 36.50 (36.30–36.61) | 183 | 0.29 (0.29–0.29) |

### BGEBaseENV15, similar (batch 1, 128 texts, 7579 tokens), 3 rounds

| Way | Padded tokens (padding) | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.0.0, 128 (knot 1.40) | 8960 (15%) | 10.25 (10.08–10.34) | 146 | 1.00 (1.00–1.00) |
| 8.0.0, 64 | 8960 (15%) | 9.89 (9.85–9.91) | 141 | 0.97 (0.95–0.98) |
| 8.0.0, 32 | 8928 (15%) | 9.61 (9.51–9.62) | 138 | 0.93 (0.93–0.95) |
| 8.0.0, 16 | 8832 (14%) | 9.54 (9.32–9.93) | 138 | 0.93 (0.92–0.96) |
| 8.2.0, 128 | 8960 (15%) | 10.46 (10.27–10.51) | 149 | 1.03 (0.99–1.04) |
| 8.2.0, 64 | 8256 (8%) | 9.14 (9.13–9.22) | 142 | 0.90 (0.88–0.91) |
| 8.2.0, 32 | 7872 (4%) | 8.87 (8.59–8.93) | 144 | 0.86 (0.84–0.89) |
| 8.2.0, 16 | 7712 (2%) | 8.61 (8.49–8.84) | 143 | 0.83 (0.83–0.88) |
| 8.0.0, one by one | 7579 (0%) | 16.06 (16.04–16.14) | 271 | 1.56 (1.56–1.59) |

### One query at a time (200 queries), ms

| Model | 8.0.0 p50 | 8.2.0 p50 | 8.0.0 p95 | 8.2.0 p95 |
|---|---|---|---|---|
| AllMiniLML6V2 | 7.22 | 7.18 | 11.57 | 12.08 |
| BGEBaseENV15 | 28.09 | 28.45 | 54.06 | 53.48 |
<!-- timings: end -->

- **The upgrade alone** (*8.2.0, 128*) changes nothing, as expected.
- **Smaller batches** save time on 8.0.0 too: less padding, and less time for
  each token computed.
- **The sort** gives most of the rest: at 16, the mixed call takes about half
  the time it takes in order of arrival. Its cost is within the noise. Made by
  fastembed 8.2.0 it is worth what it is made by knot on 8.0.0, so knot
  leaves it to fastembed.
- **Similar lengths** are no slower in small batches: 16 is faster than 128
  even with little padding to save. With AllMiniLML6V2, 32 is a little faster
  still there, and slower for the mixed call.
- **A search**, one query at a time, takes the same time.

## Full index

Full `knot-indexer --clean` runs of 1,942 entities (part of knot's own
sources and docs) with knot's default options, both builds alternating
against the same databases. The time includes the parsing and the writes to
Qdrant and Neo4j; the peak memory is the maximum resident set of the indexer
(`/usr/bin/time`).

<!-- full index: begin -->
Full index of 1942 entities, AllMiniLML6V2, 3 runs of each, alternating, on 32 CPUs, an idle machine

| | Wall time in s: median (min–max) | Peak memory in MiB: median (min–max) |
|---|---|---|
| knot 1.40.0 (fastembed 8.0.0, batches of 128) | 61.5 (60.0–61.9) | 8460 (8390–8483) |
| this change (fastembed 8.2.0, batches of 16) | 17.9 (17.8–17.9) | 1213 (1208–1221) |
| new / old, pair by pair | 0.29 (0.29–0.30) | 0.14 (0.14–0.15) |

Full index of 1942 entities, AllMiniLML6V2, 3 runs of each, alternating, on 8 CPUs

| | Wall time in s: median (min–max) | Peak memory in MiB: median (min–max) |
|---|---|---|
| knot 1.40.0 (fastembed 8.0.0, batches of 128) | 75.9 (72.3–76.1) | 8340 (8091–8350) |
| this change (fastembed 8.2.0, batches of 16) | 19.8 (19.7–22.9) | 1169 (1162–1180) |
| new / old, pair by pair | 0.27 (0.26–0.30) | 0.14 (0.14–0.15) |

Full index of 1942 entities, BGEBaseENV15, 1 run of each, on 8 CPUs

| | Wall time in s | Peak memory in MiB |
|---|---|---|
| knot 1.40.0 (fastembed 8.0.0, batches of 128) | 328.8 | 9115 |
| this change (fastembed 8.2.0, batches of 16) | 100.6 | 1657 |
| new / old | 0.31 | 0.18 |
<!-- full index: end -->

The memory hardly grows with the repository: a full index of knot at v1.40.0,
9,587 entities, peaks at 1,250 MiB with this change (AllMiniLML6V2).

With `KNOT_BATCH_SIZE=64`, which `.env.example` sets, there was less to gain:
three pairs of runs on 8 cores of a busy machine took 0.59 (0.37–0.70) of the
time, with a peak of 1,293 MiB instead of 4,378 (AllMiniLML6V2, 2 parsing
threads, ingestion concurrency 2).

## Why 16

- **Not 32 or more**: more of what the model computes is padding (27% at 32
  in the whole run, 15% at 16), and the memory grows with the batch.
- **Not one by one**: there is no padding at all, but a short text is too
  little work to share between the cores: the similar call takes 2.2 times as
  long as knot 1.40.0 with AllMiniLML6V2, and 1.6 times with BGE-base. Many
  repositories hold mostly short entities. At 16 both calls are faster than
  before.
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
