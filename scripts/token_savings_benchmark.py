#!/usr/bin/env python3
"""Measure the LLM token cost of answering code-exploration questions with knot
versus answering them by grepping and reading source files.

The benchmark runs three task types against already-indexed repositories:

  discovery  "Where is X implemented?"
             knot     -> `knot search "<query>" --repo <r> --output markdown`
             baseline -> `rg -l <keyword>` (candidate list) + full read of the
                         files that actually answer the question
  callers    "Who calls/uses X?"
             knot     -> `knot callers "<symbol>" --repo <r> --output markdown`
             baseline -> `rg -n "\\b<symbol>\\b"` + full read of the first
                         `--max-baseline-files` distinct files with hits
  explore    "What is inside this file?"
             knot     -> `knot explore "<file>" --repo <r> --output markdown`
             baseline -> full read of the file
  files      "Which files make up X, and how much does each hold?"
             knot     -> `knot files --path <dir|glob> --repo <r> --output markdown`
             baseline -> `rg --files <dir>` (or `-g <glob>`) piped into `wc -l`
  endpoints  "Which HTTP endpoints are served, and by which handler?"
             knot     -> `knot endpoints [--method M] [--path P] --repo <r> --output markdown`
             baseline -> `rg -n -A1` over the mapping annotations (the line after
                         one names its handler) + full read of `answer_files`
  deps       "Which indexed repositories does R depend on / depend on R?"
             knot     -> `knot deps <r> [--reverse] --output markdown`
             baseline -> reverse: `rg -l <keyword>` over the build manifests of
                         every checkout of the workspace; forward: `ls -1` of the
                         workspace; both + full read of the manifests that
                         declare the dependencies (`answer_files`)
  repos      "Which repositories are indexed, and what is each?"
             knot     -> `knot repos --output markdown`
             baseline -> `ls -1 <checkout>` and `rg --files <checkout> | wc -l`
                         for every checkout of the workspace

The baseline greps are restricted to the source files of the repository's
language (`rg_types` in the config), which is what a competent agent does — no
changelogs, no generated documentation — and run from the repository root, so
paths are printed relative to it, wherever the checkout lives. Both sides of the
comparison are measured on the exact bytes an LLM would receive as tool output.

Token counts use tiktoken's `cl100k_base` encoding when available and fall back
to a chars/4 approximation otherwise (the fallback is reported in the output).

Requirements: ripgrep (`rg`) on PATH, a built `knot` binary, the repositories of
the config already indexed, and (optionally) `pip install tiktoken`.

Usage:
    python3 scripts/token_savings_benchmark.py --config scripts/token_savings_tasks.json
    python3 scripts/token_savings_benchmark.py --config <cfg> --format json
    python3 scripts/token_savings_benchmark.py --config <cfg> --save-json out.json
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
from dataclasses import dataclass, asdict
from pathlib import Path

DEFAULT_KNOT_BIN = "./target/release/knot"
# `--sort path` forces a deterministic traversal order so repeated runs pick the
# same baseline files and produce reproducible token counts.
RG_EXCLUDES = [
    "--sort", "path",
    "-g", "!node_modules",
    "-g", "!target",
    "-g", "!.git",
    "-g", "!dist",
]
# Spring MVC and JAX-RS mapping annotations: what an agent greps for to list
# the endpoints of a Java/Kotlin service.
ENDPOINT_ANNOTATIONS = (
    r"@(Get|Post|Put|Delete|Patch|Request)Mapping\b|@(GET|POST|PUT|DELETE|PATCH|HEAD|OPTIONS|Path)\b"
)
BUILD_MANIFESTS = ["Cargo.toml", "package.json", "pom.xml", "build.gradle", "build.gradle.kts", "*.csproj"]


def build_counter():
    """Return (count_fn, tokenizer_name)."""
    try:
        import tiktoken  # type: ignore

        enc = tiktoken.get_encoding("cl100k_base")
        return (lambda text: len(enc.encode(text, disallowed_special=()))), "cl100k_base"
    except Exception:
        return (lambda text: (len(text) + 3) // 4), "chars/4 (approximation)"


@dataclass
class TaskResult:
    repo: str
    language: str
    task_type: str
    question: str
    knot_command: str
    knot_tokens: int
    baseline_description: str
    baseline_tokens: int
    baseline_files_read: int

    @property
    def reduction_pct(self) -> float:
        if self.baseline_tokens == 0:
            return 0.0
        return 100.0 * (1.0 - self.knot_tokens / self.baseline_tokens)

    @property
    def ratio(self) -> float:
        if self.knot_tokens == 0:
            return float("inf")
        return self.baseline_tokens / self.knot_tokens


def run(cmd: list[str], cwd: str | Path | None = None) -> str:
    proc = subprocess.run(
        cmd, cwd=cwd, capture_output=True, text=True, errors="replace"
    )
    return proc.stdout


def run_knot(cmd: list[str], cwd: str) -> str:
    """The knot answer; a failed or empty one stops the benchmark, since it
    would otherwise be counted as a near-zero-token answer."""
    proc = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, errors="replace")
    if proc.returncode != 0 or not proc.stdout.strip():
        raise SystemExit(
            f"error: `{' '.join(cmd)}` exited {proc.returncode} with no answer:\n{proc.stderr.strip()}"
        )
    return proc.stdout


def read_text(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ""


def rg_available() -> bool:
    return shutil.which("rg") is not None


def rg_type_flags(types: list[str]) -> list[str]:
    flags: list[str] = []
    for t in types:
        flags += ["-t", t]
    return flags


def baseline_discovery(
    root: Path, keyword: str, answer_files: list[str], types: list[str], count
) -> tuple[int, int, str]:
    """Candidate file list from ripgrep + full read of the answering files."""
    listing = run(["rg", "-l", "--no-messages", *RG_EXCLUDES, *rg_type_flags(types), keyword, "."], cwd=root)
    tokens = count(listing)
    for rel in answer_files:
        tokens += count(read_text(root / rel))
    desc = f"`rg -l {keyword}` + full read of {len(answer_files)} file(s)"
    return tokens, len(answer_files), desc


def baseline_callers(
    root: Path, symbol: str, types: list[str], max_files: int, count
) -> tuple[int, int, str]:
    """Ripgrep hit list + full read of the first N distinct files with hits."""
    hits = run(
        ["rg", "-n", "--no-messages", *RG_EXCLUDES, *rg_type_flags(types), rf"\b{symbol}\b", "."], cwd=root
    )
    tokens = count(hits)
    seen: list[str] = []
    for line in hits.splitlines():
        path = line.split(":", 1)[0]
        if path not in seen:
            seen.append(path)
        if len(seen) >= max_files:
            break
    for path in seen:
        tokens += count(read_text(root / path))
    desc = f"`rg -n '\\b{symbol}\\b'` + full read of {len(seen)} hit file(s)"
    return tokens, len(seen), desc


def baseline_explore(root: Path, file_rel: str, count) -> tuple[int, int, str]:
    tokens = count(read_text(root / file_rel))
    return tokens, 1, f"full read of `{file_rel}`"


def is_glob(path: str) -> bool:
    return any(ch in path for ch in "*?[")


def baseline_files(root: Path, path: str, types: list[str], count) -> tuple[int, int, str]:
    """`rg --files` under the directory (or matching the glob), piped into
    `wc -l`: one line per file with its size, plus the total."""
    scope = ["-g", path, "."] if is_glob(path) else [path]
    files = run(["rg", "--files", "--no-messages", *RG_EXCLUDES, *rg_type_flags(types), *scope], cwd=root).splitlines()
    sizes = run(["wc", "-l", *files], cwd=root) if files else ""
    return count(sizes), 0, f"`rg --files {path} | xargs wc -l` ({len(files)} files)"


def read_answer_files(root: Path, answer_files: list[str], count) -> int:
    return sum(count(read_text(root / rel)) for rel in answer_files)


def baseline_endpoints(root: Path, answer_files: list[str], types: list[str], count) -> tuple[int, int, str]:
    """The mapping annotations with the line after each one (the handler's
    signature), + full read of the files the answer needs beyond that."""
    hits = run(
        ["rg", "-n", "-A1", "--no-messages", *RG_EXCLUDES, *rg_type_flags(types), ENDPOINT_ANNOTATIONS, "."],
        cwd=root,
    )
    tokens = count(hits) + read_answer_files(root, answer_files, count)
    reads = f" + full read of {len(answer_files)} file(s)" if answer_files else ""
    return tokens, len(answer_files), f"`rg -n -A1` over the mapping annotations{reads}"


def baseline_deps(
    workspace: Path, keyword: str | None, answer_files: list[str], count
) -> tuple[int, int, str]:
    """Reverse (a keyword): the build manifests of the workspace naming it;
    forward: the checkouts of the workspace. Both + full read of the
    manifests that declare the dependencies."""
    if keyword:
        manifests = sum([["-g", glob] for glob in BUILD_MANIFESTS], [])
        listing = run(["rg", "-l", "--no-messages", *RG_EXCLUDES, *manifests, keyword, "."], cwd=workspace)
        desc = f"`rg -l '{keyword}'` over the build manifests of the workspace"
    else:
        listing = run(["ls", "-1"], cwd=workspace)
        desc = "`ls -1` of the workspace"
    tokens = count(listing) + read_answer_files(workspace, answer_files, count)
    return tokens, len(answer_files), f"{desc} + full read of {len(answer_files)} manifest(s)"


def baseline_repos(workspace: Path, count) -> tuple[int, int, str]:
    """`ls -1` of every checkout of the workspace and its file count."""
    checkouts = sorted(p.name for p in workspace.iterdir() if p.is_dir() and not p.name.startswith("."))
    tokens = 0
    for name in checkouts:
        tokens += count(run(["ls", "-1", name], cwd=workspace))
        files = run(["rg", "--files", "--no-messages", *RG_EXCLUDES, name], cwd=workspace)
        tokens += count(f"{len(files.splitlines())}\n")
    return tokens, 0, f"`ls -1` + `rg --files | wc -l` of {len(checkouts)} checkouts"


def expand(path: str) -> Path:
    return Path(os.path.expanduser(os.path.expandvars(path)))


def run_task(task: dict, knot_bin: str, knot_cwd: str, max_files: int, count) -> TaskResult:
    repo = task["repo"]
    root = expand(task.get("root", "."))
    ttype = task["type"]

    types = task.get("rg_types", [])

    if ttype == "discovery":
        knot_cmd = [
            knot_bin, "search", task["query"], "--repo", repo,
            "--max-results", str(task.get("max_results", 5)), "--output", "markdown",
        ]
        base_tokens, files_read, base_desc = baseline_discovery(
            root, task["grep_keyword"], task["answer_files"], types, count
        )
    elif ttype == "callers":
        knot_cmd = [knot_bin, "callers", task["symbol"], "--repo", repo, "--output", "markdown"]
        base_tokens, files_read, base_desc = baseline_callers(
            root, task["symbol"], types, max_files, count
        )
    elif ttype == "explore":
        knot_cmd = [knot_bin, "explore", task["file"], "--repo", repo, "--output", "markdown"]
        base_tokens, files_read, base_desc = baseline_explore(root, task["file"], count)
    elif ttype == "files":
        knot_cmd = [knot_bin, "files", "--path", task["path"], "--repo", repo, "--output", "markdown"]
        base_tokens, files_read, base_desc = baseline_files(root, task["path"], types, count)
    elif ttype == "endpoints":
        filters: list[str] = []
        for flag in ("method", "path"):
            if task.get(flag):
                filters += [f"--{flag}", task[flag]]
        knot_cmd = [knot_bin, "endpoints", *filters, "--repo", repo, "--output", "markdown"]
        base_tokens, files_read, base_desc = baseline_endpoints(
            root, task.get("answer_files", []), types, count
        )
    elif ttype == "deps":
        reverse = ["--reverse"] if task.get("reverse") else []
        knot_cmd = [knot_bin, "deps", repo, *reverse, "--output", "markdown"]
        base_tokens, files_read, base_desc = baseline_deps(
            expand(task["workspace"]), task.get("grep_keyword"), task["answer_files"], count
        )
    elif ttype == "repos":
        knot_cmd = [knot_bin, "repos", "--output", "markdown"]
        base_tokens, files_read, base_desc = baseline_repos(expand(task["workspace"]), count)
    else:
        raise ValueError(f"unknown task type: {ttype}")

    knot_out = run_knot(knot_cmd, cwd=knot_cwd)
    return TaskResult(
        repo=repo,
        language=task["language"],
        task_type=ttype,
        question=task["question"],
        knot_command=" ".join(knot_cmd[1:]),
        knot_tokens=count(knot_out),
        baseline_description=base_desc,
        baseline_tokens=base_tokens,
        baseline_files_read=files_read,
    )


def markdown_report(results: list[TaskResult], tokenizer: str) -> str:
    lines = [
        f"Tokenizer: {tokenizer}",
        "",
        "| Repo | Lang | Task | knot tokens | Read-the-code tokens | Reduction | Ratio |",
        "|------|------|------|------------:|---------------------:|----------:|------:|",
    ]
    for r in results:
        lines.append(
            f"| {r.repo} | {r.language} | {r.task_type} | {r.knot_tokens:,} | "
            f"{r.baseline_tokens:,} | {r.reduction_pct:.1f}% | {r.ratio:.0f}x |"
        )
    total_knot = sum(r.knot_tokens for r in results)
    total_base = sum(r.baseline_tokens for r in results)
    reduction = 100.0 * (1.0 - total_knot / total_base) if total_base else 0.0
    ratio = total_base / total_knot if total_knot else float("inf")
    lines.append(
        f"| **TOTAL** | — | {len(results)} tasks | **{total_knot:,}** | "
        f"**{total_base:,}** | **{reduction:.1f}%** | **{ratio:.0f}x** |"
    )
    return "\n".join(lines)


def json_payload(results: list[TaskResult], tokenizer: str) -> dict:
    total_knot = sum(r.knot_tokens for r in results)
    total_base = sum(r.baseline_tokens for r in results)
    return {
        "tokenizer": tokenizer,
        "totals": {
            "knot_tokens": total_knot,
            "baseline_tokens": total_base,
            "reduction_pct": round(100.0 * (1.0 - total_knot / total_base), 2) if total_base else 0.0,
            "ratio": round(total_base / total_knot, 2) if total_knot else None,
        },
        "results": [
            asdict(r) | {"reduction_pct": round(r.reduction_pct, 2), "ratio": round(r.ratio, 2)}
            for r in results
        ],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--config", required=True, help="JSON file describing the benchmark tasks")
    parser.add_argument("--knot-bin", default=os.environ.get("KNOT_BIN", DEFAULT_KNOT_BIN))
    parser.add_argument("--knot-cwd", default=".", help="Working directory used to invoke the knot CLI")
    parser.add_argument("--max-baseline-files", type=int, default=5)
    parser.add_argument("--format", choices=["markdown", "json"], default="markdown")
    parser.add_argument("--save-json", help="Also write the raw measurements to this path")
    args = parser.parse_args()

    if not rg_available():
        print("error: ripgrep (`rg`) is required for the baseline measurements", file=sys.stderr)
        return 1

    count, tokenizer = build_counter()
    config = json.loads(Path(args.config).read_text(encoding="utf-8"))

    results = [
        run_task(task, args.knot_bin, args.knot_cwd, args.max_baseline_files, count)
        for task in config["tasks"]
    ]

    if args.save_json:
        Path(args.save_json).write_text(
            json.dumps(json_payload(results, tokenizer), indent=2) + "\n", encoding="utf-8"
        )

    if args.format == "json":
        print(json.dumps(json_payload(results, tokenizer), indent=2))
    else:
        print(markdown_report(results, tokenizer))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
