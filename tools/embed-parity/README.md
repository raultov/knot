# embed-parity

Parity gate and benchmark for a fastembed upgrade (issues #160, #306, #319).
One binary links the previous release, fastembed 8.2.0 with knot 1.41's
tokenizer fix-up, next to the fastembed knot builds with now. knot's side is
loaded through knot's own `text_init_options` and `with_legacy_tokenization`.
Both releases pin `ort` 2.0.0-rc.15, so they run in one ONNX Runtime
environment: any difference comes from tokenization, from the batches the model
runs or from fastembed itself.

Cargo takes one release of a major version from a registry: an old side of the
same major as the new one comes from its upstream git tag. Two releases that pin
different `ort` versions would need two builds.

It is its own Cargo workspace, never built by knot's `cargo build` or
`cargo test`.

## Run

```bash
cd tools/embed-parity
cargo run --release -- parity        # the gate: exit 1 outside the tolerance
cargo run --release -- tokens        # real and padded tokens of the captured batches
cargo run --release -- bench 11      # timings, for about 11 minutes
```

They read the models from `KNOT_FASTEMBED_CACHE_DIR` (default
`~/.cache/knot/fastembed_cache`, the layout both releases share) and download
what is missing. `parity --models BGEBaseENV15` checks one model, and
`parity --all-shapes` every way of `bench`, not only the one that ships.
`parity --without-legacy-tokens` skips knot's fix-up on the new side: this
negative control must fail for BGEBaseENV15, which shows the gate sees
token drift.

## The gate

It compares what each side ships. knot gives the embedder 128 entities per
call, and the model runs at most `MAX_INFERENCE_BATCH` of them at a time, which
the gate reads from knot: 16, as in knot 1.41. fastembed 9 also stops a batch at
2,048 padded tokens, so four texts of 512 tokens run together where 16 did.
Queries are embedded one at a time, as every search does. For AllMiniLML6V2 and
BGEBaseENV15:

- the token IDs of both sides are identical, for every text of
  `corpus.jsonl`, of `batches.jsonl` and of the call of long texts below;
- the vectors of the passages and of the queries (BGE queries with knot's
  instruction prefix) agree within 1e-5 per component, at a cosine of at
  least 0.99999; one that is missing or not finite is an error;
- with every real text of the corpus used as a query, the new side's top 10
  is identical in order to the old side's, both against passages the old
  side embedded and against a collection in which every other passage was
  re-embedded by the new side, as incremental runs leave one.

A top-10 check alone is not enough: in #65 it stayed at 100% while three
BGE texts changed their token IDs.

## The benchmark

It embeds one call of each workload in every way compared: the old release at 16
and 32 texts per inference batch, the new one at 128, 64, 32 and 16, the last
also with threads that spin between operators
(`session.intra_op.allow_spinning`), and one text at a time. The ways are
interleaved, with a pause between them so that the threads of one do not spin
while the next is timed, and the tables give the median (min–max) of the rounds.
The number given is about how many minutes it lasts on 16 cores; each way is
timed at least 3 times, so a slower machine takes longer. Run it on an idle
machine.

## The texts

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

`batches.jsonl` holds calls the runner made: for each a line with its
workload and number, then its 128 texts, in the order the parser delivered
the entities, duplicates kept. They come from full runs on knot at v1.40.0:

- `mixed`: calls 10 (Markdown sections and Rust) and 70 (Java, HTML,
  TypeScript, Markdown and others) of 75, whose padding is close to that of
  the whole run;
- `similar`: the first call when only the texts of 50 to 70 tokens fill
  them. It is the case against small batches: there is little padding to
  save, and little work in each to share between the cores.

A third workload, `long`, is written by the harness: one call of 32 distinct
texts that both models truncate to 512 tokens. They fill two batches of what knot
1.41 ran and eight of fastembed 9's, and the gate fails if they do not: a text
given the vector of another would show there.

The files parsed at the same time end in another order in each run, so a new
capture holds other calls: print them all, look at them with `tokens`, and
keep the ones wanted.

```bash
cargo run --release -- batches <repo> mixed > all.jsonl
cargo run --release -- batches <repo> similar 50 70 > similar.jsonl
EMBED_PARITY_BATCHES=all.jsonl cargo run --release -- tokens
awk '/^\{/ { keep = /"batch":(10|70),/ } keep' all.jsonl > batches.jsonl
```
