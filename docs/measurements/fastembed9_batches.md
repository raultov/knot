# fastembed 8.2.0 → 9.0.0: batches, threads and downloads (issue #319)

Measured 2027-01-02 on an AMD Ryzen 9 7950X (16 cores, 32 threads) with
`tools/embed-parity`, which is committed and can be run again.

- old: knot 1.41, fastembed 8.2.0. The model runs 16 texts of a call at a
  time (`MAX_INFERENCE_BATCH` in `src/pipeline/runner.rs`), grouped by length;
- new: fastembed 9.0.0, also at 16. It stops a batch at 2,048 padded tokens
  too. knot turns off the spinning of the threads of ONNX Runtime, which
  fastembed 9 turns on.

**Result**

| | 8.2.0 (knot 1.41) | 9.0.0 as it comes | 9.0.0, not spinning (now) |
|---|---|---|---|
| Full index of knot, 10,085 entities, AllMiniLML6V2 | 68.2 s, 1.3 GiB | – | 55.2 s, 0.6 GiB |
| The same, BGEBaseENV15 | 331 s, 1.9 GiB | – | 274 s, 1.2 GiB |
| Full index of 1,250 entities, AllMiniLML6V2 | 12.5 s, 1.2 GiB | 22.9 s, 0.5 GiB | 10.0 s, 0.5 GiB |
| The same on 4 cores | 23.9 s, 1.2 GiB | 16.0 s, 0.4 GiB | 20.2 s, 0.4 GiB |
| The same on 16 cores, BGEBaseENV15 | 53.6 s, 1.7 GiB | 73.8 s, 1.0 GiB | 46.6 s, 1.0 GiB |
| One query, AllMiniLML6V2, p50 / p95 | 7.44 / 12.23 ms | 8.25 / 17.98 ms | 7.46 / 12.37 ms |
| One query, BGEBaseENV15, p50 / p95 | 30.44 / 61.80 ms | 43.00 / 106.61 ms | 30.88 / 59.26 ms |
| Token IDs, vectors and top 10s of both models |  | identical | identical |

Existing indexes stay valid for both models: no re-index is needed. A search
embeds one query at a time and takes the same.

## What changes in fastembed

Read in the sources of 9.0.0:

- **Dependencies**: `ort` =2.0.0-rc.15 and `tokenizers` 1.0, as 8.2.0. ONNX
  Runtime does not move, nor does the version documented for
  `ort-load-dynamic`. Rust 1.94 is the minimum.
- **Batches**: it still sorts eight of them at a time by token count. A batch
  now also ends before it passes 2,048 padded tokens: four texts of 512 tokens
  run together where 16 did. When the texts do not fill the last batch, the
  short one may go first, if that leaves less padding.
- **Threads**: they spin between two operators of the model. 8.2.0 left that to
  ONNX Runtime, and in the one `ort` links it is off: its log says
  `allow_spinning: 0` (`ORT_LOG=info`).
- **Downloads**: a cut connection, a 429 and a 5xx are tried again after 1, 2
  and 4 seconds, and a partial file goes on from where it ended.
  `HF_ENDPOINT` names another server.
- **The tokenizer** is still the public field the batching reads, so BGE's
  tokens as fastembed 6 matched them (issue #65) are kept.

## Threads that spin

The reason to change a default: with it, the upgrade makes a full index slower.
Full `knot-indexer --clean` runs of 1,250 entities (part of knot's own sources
and docs) with knot's default options and AllMiniLML6V2. Median (min–max), in
seconds. The builds take turns, 5 runs or more of each on the whole machine, 3 on
part of it. In the other rows the indexer, Qdrant and Neo4j share a few cores.

| | 8.2.0 (knot 1.41) | 9.0.0, spinning (its default) | 9.0.0, not spinning (now) |
|---|---|---|---|
| 16 cores, 32 threads | 12.5 (12.4–12.9) | 22.9 (21.4–24.6) | 10.0 (9.2–10.4) |
| 8 cores, 1 thread each | 18.5 (16.0–20.0) | 12.5 (10.8–12.7) | 15.4 (14.2–16.6) |
| 4 cores, 2 threads each | 22.9 (20.9–23.3) | 16.2 (15.9–19.2) | 17.5 (16.1–19.0) |
| 4 cores, 1 thread each | 23.9 (18.9–24.6) | 16.0 (15.9–16.7) | 20.2 (17.4–21.7) |
| 2 cores, 2 threads each | 37.1 (32.8–37.9) | 31.4 (28.9–35.0) | 31.1 (29.8–36.6) |

- On the whole machine, threads that spin take the time of those that work: two
  of them share each core. They use the processor for nothing, too: an index of
  the *long* tree below takes 104 s of CPU time as knot ships it, 122 s with
  knot 1.41 and 186 s with threads that spin.
- On 4 or 8 cores spinning would save up to a fifth, as long as nothing else
  needs them. knot has it off there too: a full index is faster than with knot
  1.41 in every case, and leaves more to what runs beside it.
- With one thread for each of the 16 cores, threads that spin take about the
  time of those that do not, 9.7 s against 9.6, but between 8.0 and 11.2 s.

A lone query gains nothing on 16 cores. On 4 or 8 its median gains less than a
millisecond. 200 queries of 3 to 10 words, in ms, p50 / p95:

| | Model | 8.2.0 | 9.0.0, spinning | 9.0.0 (now) |
|---|---|---|---|---|
| 16 cores, 32 threads | AllMiniLML6V2 | 2.93 / 3.96 | 5.32 / 14.59 | 3.02 / 4.09 |
| 16 cores, 32 threads | BGEBaseENV15 | 13.84 / 16.25 | 21.09 / 51.43 | 13.93 / 16.77 |
| 16 cores, 32 threads, again | AllMiniLML6V2 | 2.99 / 4.00 | 3.57 / 12.89 | 2.96 / 3.89 |
| 16 cores, 32 threads, again | BGEBaseENV15 | 13.07 / 15.12 | 15.17 / 27.12 | 13.21 / 15.08 |
| 8 cores | AllMiniLML6V2 | 1.84 / 2.36 | 1.65 / 2.49 | 1.84 / 2.41 |
| 8 cores | BGEBaseENV15 | 9.41 / 11.45 | 8.80 / 15.15 | 9.34 / 11.14 |
| 4 cores | AllMiniLML6V2 | 1.83 / 2.50 | 1.59 / 2.28 | 1.79 / 2.59 |
| 4 cores | BGEBaseENV15 | 10.70 / 14.52 | 10.61 / 17.56 | 10.69 / 14.26 |

## Padding

Real tokens, and tokens computed in each way, for the captured calls of
`tools/embed-parity/batches.jsonl` (`embed-parity tokens`, AllMiniLML6V2), with
the number of batches the model runs:

| Calls | Tokens of a text: median (min–max) | Real tokens | 8.2.0, 16 (knot 1.41) | 9.0.0, 128 | 9.0.0, 32 | 9.0.0, 16 (now) |
|---|---|---|---|---|---|---|
| Whole run | – | 1,651,887 | 1,930,288 (14%) in 631 | 1,767,814 (7%) in 947 | 1,767,796 (7%) in 950 | 1,759,237 (6%) in 994 |
| Mixed, call 10 | 166 (64–512) | 25,509 | 28,704 (11%) in 8 | 27,016 (6%) in 15 | 27,016 (6%) in 15 | 26,975 (5%) in 15 |
| Mixed, call 70 | 82 (34–512) | 13,477 | 17,440 (23%) in 8 | 15,116 (11%) in 8 | 15,643 (14%) in 8 | 15,057 (10%) in 11 |
| Similar | 60 (50–70) | 7,579 | 7,712 (2%) in 8 | 7,953 (5%) in 4 | 7,843 (3%) in 5 | 7,712 (2%) in 8 |
| Long | 512 (512–512) | 16,384 | 16,384 (0%) in 2 | 16,384 (0%) in 8 | 16,384 (0%) in 8 | 16,384 (0%) in 8 |

*Whole run*: the calls of a full index of knot at v1.41.1.
*Mixed*: two calls with code and Markdown sections. *Similar*: a call filled
with texts of 50 to 70 tokens only. *Long*: 32 distinct texts that both models
truncate to 512 tokens, so there is no padding to save.

## Parity

The gate compares what each side ships: 128 passages per call, in the batches
of each release, and queries one at a time. The texts are the 625 of
`corpus.jsonl`, the 384 of `batches.jsonl` and the 32 long ones, which 8.2.0
runs in two batches and 9.0.0 in eight. Each of the 600 real texts of the
corpus is a query against all of them. In the mixed collection the new side
re-embedded every other passage, as an incremental run leaves one.

| Model | Against 8.2.0, 16 (knot 1.41) | Token IDs differing | Max abs. component diff (corpus / calls / queries) | Min cosine | Top-10 identical, old passages | Top-10 identical, mixed passages |
|---|---|---|---|---|---|---|
| AllMiniLML6V2 | 9.0.0, 16 (now) | 0 / 1041 | 0.0e0 / 0.0e0 / 0.0e0 | 1.00000000 | 600 / 600 | 600 / 600 |
| BGEBaseENV15 | 9.0.0, 16 (now) | 0 / 1041 | 0.0e0 / 0.0e0 / 0.0e0 | 1.00000000 | 600 / 600 | 600 / 600 |

The difference is exactly 0, well within the tolerance (component diff
≤ 1e-5, cosine ≥ 0.99999, every top 10 identical). This was not measured on
processors with other instruction sets, where a rounding difference is possible,
as it already was between two runs of knot 1.41.

**Negative control.** Without knot's fix-up of the tokenizer on the new side
(`parity --models BGEBaseENV15 --without-legacy-tokens`), the gate fails: the
token IDs differ for 3 texts, those with BGE's special tokens in lower case, in
mixed case and inside code.

## Time per call

Each round embeds one call in every way, one after another, so that a change of
the machine's load falls on all of them.

<!-- timings: begin -->
`embed-parity bench 11`.

32 threads. Each round embeds one call in every way, interleaved; median (min–max) of the rounds. The last column divides the time of each round by that of the first way in the same round: below 1 is faster.

### AllMiniLML6V2, mixed (batch 10, 128 texts, 25509 tokens), 9 rounds

| Way | Padded tokens (padding), batches | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.2.0, 16 (knot 1.41) | 28704 (11%), 8 | 7.96 (7.83–8.10) | 35 | 1.00 (1.00–1.00) |
| 8.2.0, 32 | 32992 (23%), 4 | 10.45 (10.30–10.57) | 41 | 1.31 (1.29–1.33) |
| 9.0.0, 128 | 27016 (6%), 15 | 6.56 (6.48–6.68) | 31 | 0.83 (0.80–0.84) |
| 9.0.0, 64 | 27016 (6%), 15 | 6.55 (6.36–7.19) | 31 | 0.82 (0.81–0.90) |
| 9.0.0, 32 | 27016 (6%), 15 | 6.56 (6.46–6.80) | 31 | 0.82 (0.81–0.85) |
| 9.0.0, 16 (now) | 26975 (5%), 15 | 6.54 (6.37–6.68) | 31 | 0.82 (0.80–0.84) |
| 9.0.0, 16, spinning | 26975 (5%), 15 | 7.56 (6.82–8.61) | 36 | 0.95 (0.87–1.08) |
| 8.2.0, one by one | 25509 (0%), 128 | 9.00 (8.77–9.15) | 45 | 1.13 (1.10–1.17) |

### AllMiniLML6V2, similar (batch 1, 128 texts, 7579 tokens), 9 rounds

| Way | Padded tokens (padding), batches | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.2.0, 16 (knot 1.41) | 7712 (2%), 8 | 1.75 (1.72–1.78) | 29 | 1.00 (1.00–1.00) |
| 8.2.0, 32 | 7872 (4%), 4 | 1.67 (1.62–1.68) | 27 | 0.95 (0.91–0.97) |
| 9.0.0, 128 | 7953 (5%), 4 | 1.67 (1.62–1.73) | 27 | 0.95 (0.93–0.99) |
| 9.0.0, 64 | 7953 (5%), 4 | 1.68 (1.65–1.72) | 27 | 0.96 (0.93–0.99) |
| 9.0.0, 32 | 7843 (3%), 5 | 1.70 (1.65–1.71) | 28 | 0.97 (0.93–0.99) |
| 9.0.0, 16 (now) | 7712 (2%), 8 | 1.76 (1.75–1.87) | 29 | 1.01 (0.98–1.06) |
| 9.0.0, 16, spinning | 7712 (2%), 8 | 2.00 (1.88–2.72) | 33 | 1.13 (1.09–1.56) |
| 8.2.0, one by one | 7579 (0%), 128 | 4.61 (4.36–4.66) | 78 | 2.59 (2.47–2.69) |

### AllMiniLML6V2, long (batch 1, 32 texts, 16384 tokens), 8 rounds

| Way | Padded tokens (padding), batches | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.2.0, 16 (knot 1.41) | 16384 (0%), 2 | 25.00 (24.72–25.18) | 49 | 1.00 (1.00–1.00) |
| 8.2.0, 32 | 16384 (0%), 1 | 25.98 (25.71–26.09) | 51 | 1.04 (1.02–1.05) |
| 9.0.0, 128 | 16384 (0%), 8 | 22.23 (22.04–22.37) | 43 | 0.89 (0.88–0.90) |
| 9.0.0, 64 | 16384 (0%), 8 | 22.20 (21.99–22.27) | 43 | 0.89 (0.87–0.90) |
| 9.0.0, 32 | 16384 (0%), 8 | 22.14 (21.73–22.52) | 43 | 0.89 (0.88–0.90) |
| 9.0.0, 16 (now) | 16384 (0%), 8 | 22.27 (21.92–22.52) | 43 | 0.89 (0.87–0.91) |
| 9.0.0, 16, spinning | 16384 (0%), 8 | 26.43 (25.72–33.53) | 52 | 1.06 (1.02–1.34) |
| 8.2.0, one by one | 16384 (0%), 32 | 20.50 (20.15–21.00) | 40 | 0.83 (0.81–0.84) |

### BGEBaseENV15, mixed (batch 10, 128 texts, 25509 tokens), 5 rounds

| Way | Padded tokens (padding), batches | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.2.0, 16 (knot 1.41) | 28704 (11%), 8 | 38.09 (37.71–40.05) | 170 | 1.00 (1.00–1.00) |
| 8.2.0, 32 | 32992 (23%), 4 | 47.61 (46.56–47.88) | 185 | 1.24 (1.20–1.26) |
| 9.0.0, 128 | 27016 (6%), 15 | 33.18 (32.94–35.18) | 157 | 0.87 (0.82–0.93) |
| 9.0.0, 64 | 27016 (6%), 15 | 33.07 (32.83–35.83) | 157 | 0.86 (0.83–0.95) |
| 9.0.0, 32 | 27016 (6%), 15 | 35.93 (33.36–41.43) | 170 | 0.95 (0.88–1.03) |
| 9.0.0, 16 (now) | 26975 (5%), 15 | 34.63 (32.99–48.72) | 164 | 0.90 (0.87–1.22) |
| 9.0.0, 16, spinning | 26975 (5%), 15 | 46.61 (38.92–95.09) | 221 | 1.21 (1.03–2.37) |
| 8.2.0, one by one | 25509 (0%), 128 | 37.85 (37.73–43.90) | 190 | 1.00 (0.99–1.10) |

### BGEBaseENV15, similar (batch 1, 128 texts, 7579 tokens), 6 rounds

| Way | Padded tokens (padding), batches | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.2.0, 16 (knot 1.41) | 7712 (2%), 8 | 9.26 (8.92–9.48) | 154 | 1.00 (1.00–1.00) |
| 8.2.0, 32 | 7872 (4%), 4 | 9.47 (8.98–9.73) | 154 | 1.02 (0.98–1.05) |
| 9.0.0, 128 | 7953 (5%), 4 | 9.66 (9.09–9.77) | 155 | 1.03 (1.02–1.06) |
| 9.0.0, 64 | 7953 (5%), 4 | 9.69 (9.14–10.10) | 156 | 1.04 (1.02–1.10) |
| 9.0.0, 32 | 7843 (3%), 5 | 9.66 (9.10–9.81) | 158 | 1.02 (1.02–1.07) |
| 9.0.0, 16 (now) | 7712 (2%), 8 | 9.33 (8.83–9.56) | 155 | 1.01 (0.98–1.03) |
| 9.0.0, 16, spinning | 7712 (2%), 8 | 12.04 (10.52–17.35) | 200 | 1.33 (1.18–1.83) |
| 8.2.0, one by one | 7579 (0%), 128 | 17.04 (16.69–17.14) | 288 | 1.85 (1.81–1.90) |

### BGEBaseENV15, long (batch 1, 32 texts, 16384 tokens), 5 rounds

| Way | Padded tokens (padding), batches | ms per text | µs per padded token | Time against today's, by round |
|---|---|---|---|---|
| 8.2.0, 16 (knot 1.41) | 16384 (0%), 2 | 103.61 (101.24–105.63) | 202 | 1.00 (1.00–1.00) |
| 8.2.0, 32 | 16384 (0%), 1 | 107.83 (107.38–119.76) | 211 | 1.06 (1.03–1.13) |
| 9.0.0, 128 | 16384 (0%), 8 | 96.90 (96.32–105.02) | 189 | 0.95 (0.92–0.99) |
| 9.0.0, 64 | 16384 (0%), 8 | 96.73 (96.43–109.36) | 189 | 0.95 (0.92–1.08) |
| 9.0.0, 32 | 16384 (0%), 8 | 96.65 (95.99–104.28) | 189 | 0.95 (0.92–0.99) |
| 9.0.0, 16 (now) | 16384 (0%), 8 | 97.89 (96.01–99.97) | 191 | 0.95 (0.93–0.98) |
| 9.0.0, 16, spinning | 16384 (0%), 8 | 157.13 (140.54–176.44) | 307 | 1.49 (1.38–1.74) |
| 8.2.0, one by one | 16384 (0%), 32 | 97.79 (95.61–103.65) | 191 | 0.95 (0.93–0.98) |

### One query at a time (200 queries), ms: p50 / p95

| Model | 8.2.0 | 9.0.0 | 9.0.0, spinning |
|---|---|---|---|
| AllMiniLML6V2 | 7.44 / 12.23 | 7.46 / 12.37 | 8.25 / 17.98 |
| BGEBaseENV15 | 30.44 / 61.80 | 30.88 / 59.26 | 43.00 / 106.61 |
<!-- timings: end -->

- **The limit of 2,048 tokens** pays: less padding for mixed texts, and smaller
  batches for long ones.
- **32 texts a batch** run in the same batches as 16, or nearly. They gain
  nothing in any call, so `MAX_INFERENCE_BATCH` stays at 16.

## Full index

The same alternating runs, for both models and two trees: *mixed*, the one
above, and *long*, 207 sections of 420 words that both models truncate to 512
tokens. The peak memory is the maximum resident set of the indexer
(`/usr/bin/time`).

| Model and tree | Build | Runs | Wall time in s: median (min–max) | Peak memory in MiB: median (min–max) |
|---|---|---|---|---|
| AllMiniLML6V2, mixed, 1,250 entities | 8.2.0 (knot 1.41) | 5 | 12.5 (12.4–12.9) | 1258 (1143–1327) |
| AllMiniLML6V2, mixed, 1,250 entities | 9.0.0, spinning | 5 | 22.9 (21.4–24.6) | 483 (472–499) |
| AllMiniLML6V2, mixed, 1,250 entities | 9.0.0 (now) | 8 | 10.0 (9.2–10.4) | 502 (478–506) |
| AllMiniLML6V2, long, 207 texts | 8.2.0 (knot 1.41) | 5 | 6.2 (6.1–6.2) | 1159 (1154–1168) |
| AllMiniLML6V2, long, 207 texts | 9.0.0, spinning | 5 | 10.2 (9.1–11.0) | 458 (444–477) |
| AllMiniLML6V2, long, 207 texts | 9.0.0 (now) | 8 | 5.5 (5.1–5.6) | 475 (465–479) |
| BGEBaseENV15, mixed, 1,250 entities | 8.2.0 (knot 1.41) | 3 | 53.6 (53.4–54.0) | 1695 (1684–1702) |
| BGEBaseENV15, mixed, 1,250 entities | 9.0.0, spinning | 3 | 73.8 (64.8–76.2) | 987 (978–994) |
| BGEBaseENV15, mixed, 1,250 entities | 9.0.0 (now) | 3 | 46.6 (45.6–47.3) | 1012 (1008–1019) |
| BGEBaseENV15, long, 207 texts | 8.2.0 (knot 1.41) | 3 | 23.0 (22.5–23.3) | 1751 (1737–1757) |
| BGEBaseENV15, long, 207 texts | 9.0.0, spinning | 3 | 31.5 (28.1–35.2) | 992 (977–1005) |
| BGEBaseENV15, long, 207 texts | 9.0.0 (now) | 3 | 21.8 (21.6–23.9) | 1002 (1001–1009) |

The memory hardly grows with the repository. A full index of knot at v1.41.1,
10,085 entities:

| Model | Build | Runs | Wall time in s | Peak memory in MiB |
|---|---|---|---|---|
| AllMiniLML6V2 | 8.2.0 (knot 1.41) | 3 | 68 (68–69) | 1347 (1342–1391) |
| AllMiniLML6V2 | 9.0.0 (now) | 3 | 55 (55–56) | 655 (644–666) |
| BGEBaseENV15 | 8.2.0 (knot 1.41) | 1 | 331 | 1897 |
| BGEBaseENV15 | 9.0.0 (now) | 1 | 274 | 1193 |

Two pairs of runs with AllMiniLML6V2 are left out, since other programs kept the
machine busy: 87 s and 107 s, then 78 s and 61 s, the new build last.

## Downloads

Checked with the release build against a server on the loopback, named by
`HF_ENDPOINT`; the index lifecycle E2E suite keeps the first two
(`tests/lib/model_hub.py`).

- **A cut download goes on.** With the answer for `model.onnx` cut at 60%, the
  next request asks for `Range: bytes=54232578-`, gets a 206, and the file is
  identical to an uninterrupted one. So it is for BGE-base, cut at 40%, and for
  a file cut three times. knot 1.41 fails in that run and goes on in the next.
- **A private CA.** Without `KNOT_CUSTOM_CA_CERTS` the download fails, with an
  error that names the setting; with it, it works, also when it is cut once. It
  had not worked since knot 1.10.0, with fastembed 8.2.0 either: the client
  fastembed uses trusts Mozilla's authorities alone. When the server's
  certificate is not trusted, knot now fetches the files with the asynchronous
  client of `hf-hub`, over the TLS of the system, and tries again as fastembed
  does.
- **The caches of 8.2.0** of both models load with 9.0.0 without a request, and
  those of 9.0.0 with 8.2.0.

## Not covered

- Other processors: see *Parity* for the vectors. The times are of one machine.
- macOS and Windows read the certificates of their own store, not the file of
  `KNOT_CUSTOM_CA_CERTS`. That path was not run there.
