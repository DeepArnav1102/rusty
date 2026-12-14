#!/usr/bin/env python3
"""Benchmark `rusty diff` against `git diff`.

The suite builds isolated repositories for each scenario, commits a baseline,
applies a mutation, and measures the median wall time of a diff over several
warm-cache runs. Rename scenarios pass the rename-detection flag to both tools,
and commit-to-commit scenarios compare two real commits.

Usage:
    cargo build --release
    python3 benchmarks/diff/run_benchmark.py

    # Only one scenario, more repetitions, JSON summary
    python3 benchmarks/diff/run_benchmark.py --only many-unchanged --repeats 10

The script is dependency-free (Python 3.9+) and never touches the current
repository: every scenario runs in a fresh temporary directory.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_RESULTS = Path(__file__).resolve().parent / "results" / "latest.json"


@dataclass
class Scenario:
    name: str
    description: str
    files: int
    lines_per_file: int
    modify: int
    rename: int = 0
    commit_range: bool = False
    diff_args: list[str] = field(default_factory=list)

    @property
    def extra_args(self) -> list[str]:
        return list(self.diff_args)


SCENARIOS: list[Scenario] = [
    Scenario(
        name="small-worktree",
        description="40 small files, 4 edited in the working tree",
        files=40,
        lines_per_file=80,
        modify=4,
    ),
    Scenario(
        name="many-unchanged",
        description="1500 files between two commits, 8 edited (hash-gated blobs)",
        files=1500,
        lines_per_file=16,
        modify=8,
        commit_range=True,
    ),
    Scenario(
        name="single-large-file",
        description="one 60k-line file with 120 edited lines",
        files=1,
        lines_per_file=60_000,
        modify=120,
    ),
    Scenario(
        name="rename-heavy",
        description="120 files, 30 renamed with a one-line edit",
        files=120,
        lines_per_file=40,
        modify=0,
        rename=30,
    ),
    Scenario(
        name="mixed-commit-range",
        description="300 files between two commits: edits, adds, deletes",
        files=300,
        lines_per_file=30,
        modify=20,
        commit_range=True,
    ),
]


def is_runnable(path: str | Path) -> bool:
    """Reject missing, corrupt, or non-executable entries.

    Some tools (including older `rusty` builds) exit non-zero for `--version`,
    so only a signal termination counts as not runnable.
    """
    try:
        result = subprocess.run(
            [str(path), "--version"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=20,
        )
        return result.returncode >= 0
    except (OSError, subprocess.SubprocessError):
        return False


def find_binary(explicit: str | None, name: str) -> str:
    if explicit:
        return explicit
    for profile in ("release", "debug"):
        candidate = ROOT / "target" / profile / name
        if candidate.is_file() and is_runnable(candidate):
            return str(candidate)
    found = shutil.which(name)
    if found and is_runnable(found):
        return found
    raise SystemExit(
        f"could not find a runnable `{name}`; build it with `cargo build --release` "
        "or pass --rusty/--git"
    )


def run(cmd: list[str], cwd: Path, env: dict[str, str] | None = None) -> None:
    result = subprocess.run(
        cmd,
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    if result.returncode != 0:
        raise RuntimeError(
            f"command failed ({result.returncode}): {' '.join(cmd)}\n"
            f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}"
        )


def write_text(path: Path, body: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(body, encoding="utf-8")


def body_for(file_index: int, lines: int) -> str:
    """Deterministic pseudo-source with distinctive per-file lines."""
    out = []
    for line in range(lines):
        if line % 7 == 0:
            out.append(f"// module {file_index} line {line} marker-{file_index}-{line}")
        elif line % 11 == 0:
            out.append(f"pub fn func_{file_index}_{line}() -> u32 {{")
            out.append(f"    {file_index * 1000 + line}")
            out.append("}")
        else:
            out.append(f"let value_{file_index}_{line} = {file_index + line};")
    return "\n".join(out) + "\n"


def mutate_body(body: str, file_index: int, edits: int) -> str:
    lines = body.splitlines()
    if not lines:
        return body
    step = max(1, len(lines) // max(1, edits))
    for edit in range(edits):
        index = (edit * step) % len(lines)
        lines[index] = f"let changed_{file_index}_{edit} = {edit};"
    return "\n".join(lines) + "\n"


def init_vcs(root: Path, kind: str, rusty: str, git: str, env: dict[str, str]) -> None:
    if kind == "git":
        run([git, "init", "-q"], root)
        run([git, "config", "user.email", "bench@example.com"], root)
        run([git, "config", "user.name", "diff bench"], root)
        run([git, "config", "core.autocrlf", "false"], root)
    else:
        run([rusty, "init"], root, env)


def commit(root: Path, kind: str, rusty: str, git: str, message: str, env: dict[str, str]) -> None:
    if kind == "git":
        run([git, "add", "-A"], root)
        run([git, "commit", "-qm", message], root)
    else:
        run([rusty, "add", "."], root, env)
        run([rusty, "commit", "-m", message], root, env)


def build_repo(
    root: Path,
    scenario: Scenario,
    kind: str,
    rusty: str,
    git: str,
    env: dict[str, str],
) -> list[str]:
    """Populate and commit a scenario. Returns the diff command tail."""
    init_vcs(root, kind, rusty, git, env)

    paths: list[Path] = []
    for index in range(scenario.files):
        path = root / "src" / f"file_{index:05}.rs"
        write_text(path, body_for(index, scenario.lines_per_file))
        paths.append(path)

    commit(root, kind, rusty, git, "baseline", env)

    if scenario.commit_range:
        branch = [git, "branch", "base"] if kind == "git" else [rusty, "branch", "base"]
        run(branch, root, env if kind == "rusty" else None)

    if scenario.rename:
        for index in range(scenario.rename):
            old = paths[index]
            new = old.with_name(f"renamed_{index:05}.rs")
            os.replace(old, new)
            new.write_text(
                mutate_body(new.read_text(encoding="utf-8"), index, 1),
                encoding="utf-8",
            )

    for index in range(scenario.rename, scenario.rename + scenario.modify):
        path = paths[index] if index < len(paths) else paths[index % len(paths)]
        if not path.exists():
            path = paths[index % len(paths)]
        edits = max(1, scenario.lines_per_file // 500)
        path.write_text(
            mutate_body(path.read_text(encoding="utf-8"), index, edits),
            encoding="utf-8",
        )

    if scenario.commit_range:
        if scenario.files > 1:
            write_text(root / "src" / "added_note.rs", body_for(999_999, 8))
            if len(paths) > 2:
                paths[1].unlink()

        commit(root, kind, rusty, git, "change", env)
        return ["base", "HEAD"] + scenario.extra_args

    return scenario.extra_args


def diff_command(
    scenario: Scenario,
    kind: str,
    rusty: str,
    git: str,
    tail: list[str],
) -> list[str]:
    if kind == "rusty":
        return [rusty, "diff", *tail]
    command = [git, "diff", *tail]
    if scenario.rename:
        command.insert(2, "-M")
    return command


def numstat_command(
    scenario: Scenario,
    kind: str,
    rusty: str,
    git: str,
    tail: list[str],
) -> list[str]:
    if kind == "rusty":
        return [rusty, "diff", "--numstat", *tail]
    command = [git, "diff", "--numstat", "--no-renames", *tail]
    return command


def parse_numstat(output: str) -> dict[str, tuple[str, str]]:
    stats: dict[str, tuple[str, str]] = {}
    for line in output.splitlines():
        parts = line.split("\t")
        if len(parts) == 3:
            added, deleted, path = parts
            stats[path] = (added, deleted)
    return stats


def time_command(
    cmd: list[str],
    cwd: Path,
    env: dict[str, str],
    repeats: int,
) -> tuple[float, str]:
    """Return (median milliseconds, raw stdout of the last run)."""
    run(cmd, cwd, env)  # warm-up
    samples: list[float] = []
    stdout = ""
    for _ in range(repeats):
        start = time.perf_counter()
        result = subprocess.run(
            cmd,
            cwd=cwd,
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        samples.append((time.perf_counter() - start) * 1000.0)
        if result.returncode != 0:
            raise RuntimeError(
                f"command failed: {' '.join(cmd)}\n{result.stderr}"
            )
        stdout = result.stdout
    return statistics.median(samples), stdout


def peak_rss_mb(cmd: list[str], cwd: Path, env: dict[str, str]) -> float | None:
    time_bin = Path("/usr/bin/time")
    if not time_bin.is_file():
        return None
    with tempfile.NamedTemporaryFile(delete=False) as handle:
        stats_path = Path(handle.name)
    try:
        result = subprocess.run(
            [str(time_bin), "-f", "%M", "-o", str(stats_path), *cmd],
            cwd=cwd,
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if result.returncode != 0:
            return None
        kb = int(stats_path.read_text(encoding="utf-8").strip().splitlines()[-1])
        return kb / 1024.0
    finally:
        stats_path.unlink(missing_ok=True)


def run_scenario(
    scenario: Scenario,
    rusty: str,
    git: str,
    repeats: int,
    keep: bool,
) -> dict:
    temp_root = Path(tempfile.mkdtemp(prefix=f"rusty-diff-{scenario.name}-"))
    env = dict(os.environ)
    env["RUSTY_KG"] = "0"
    env.setdefault("RUSTY_GLOBAL_IGNORE", "")

    record: dict = {
        "scenario": scenario.name,
        "description": scenario.description,
        "files": scenario.files,
        "lines_per_file": scenario.lines_per_file,
        "changed": scenario.modify + scenario.rename,
        "commit_range": scenario.commit_range,
    }

    try:
        print(f"  preparing {scenario.name} ...", flush=True)
        tails: dict[str, list[str]] = {}
        for kind in ("rusty", "git"):
            repo = temp_root / kind
            repo.mkdir()
            tails[kind] = build_repo(repo, scenario, kind, rusty, git, env)

        print(f"  timing {scenario.name} ...", flush=True)
        for kind in ("rusty", "git"):
            repo = temp_root / kind
            cmd = diff_command(scenario, kind, rusty, git, tails[kind])
            median_ms, _ = time_command(cmd, repo, env, repeats)
            record[f"{kind}_ms"] = round(median_ms, 2)
            record[f"{kind}_peak_rss_mb"] = peak_rss_mb(cmd, repo, env)

        record["speedup"] = round(record["git_ms"] / record["rusty_ms"], 2)

        # Correctness cross-check: per-file added/deleted counts must match.
        # Rename scenarios are excluded because the two tools group renames
        # differently in --numstat output.
        if not scenario.commit_range and not scenario.rename:
            parity: dict[str, str] = {}
            for kind in ("rusty", "git"):
                repo = temp_root / kind
                cmd = numstat_command(scenario, kind, rusty, git, tails[kind])
                result = subprocess.run(
                    cmd,
                    cwd=repo,
                    env=env,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                )
                if result.returncode == 0:
                    parity[kind] = result.stdout
            if "rusty" in parity and "git" in parity:
                record["numstat_match"] = parse_numstat(
                    parity["rusty"]
                ) == parse_numstat(parity["git"])

        return record
    finally:
        if keep:
            print(f"  kept {temp_root}")
        else:
            shutil.rmtree(temp_root, ignore_errors=True)


def format_table(records: list[dict]) -> str:
    header = (
        f"{'scenario':<22} {'rusty':>10} {'git':>10} {'speedup':>9} "
        f"{'rusty RSS':>10} {'git RSS':>9} {'parity':>7}"
    )
    lines = [header, "-" * len(header)]
    for record in records:
        rusty_rss = record.get("rusty_peak_rss_mb")
        git_rss = record.get("git_peak_rss_mb")
        parity = record.get("numstat_match")
        parity_text = "n/a" if parity is None else ("yes" if parity else "NO")
        lines.append(
            f"{record['scenario']:<22} "
            f"{record['rusty_ms']:>8.1f}ms {record['git_ms']:>8.1f}ms "
            f"{record['speedup']:>8.2f}x "
            f"{(f'{rusty_rss:.0f} MB' if rusty_rss else '-'):>10} "
            f"{(f'{git_rss:.0f} MB' if git_rss else '-'):>9} "
            f"{parity_text:>7}"
        )
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rusty", help="path to the rusty binary")
    parser.add_argument("--git", default="git", help="path to the git binary")
    parser.add_argument("--repeats", type=int, default=5, help="timed runs per tool")
    parser.add_argument("--only", action="append", help="run only these scenarios")
    parser.add_argument(
        "--json-out",
        type=Path,
        default=DEFAULT_RESULTS,
        help="where to write the JSON summary",
    )
    parser.add_argument("--keep", action="store_true", help="keep temporary repos")
    args = parser.parse_args()

    rusty = find_binary(args.rusty, "rusty")
    git = find_binary(args.git, "git")
    selected = [
        scenario
        for scenario in SCENARIOS
        if not args.only or scenario.name in args.only
    ]
    if not selected:
        raise SystemExit(f"unknown scenario; choose from: {', '.join(s.name for s in SCENARIOS)}")

    print(f"rusty: {rusty}")
    print(f"git:   {git}")
    print(f"cpu:   {os.cpu_count()} logical cores")
    print()

    records = []
    for scenario in selected:
        print(f"[{scenario.name}] {scenario.description}")
        records.append(run_scenario(scenario, rusty, git, args.repeats, args.keep))
        record = records[-1]
        print(
            f"  rusty {record['rusty_ms']:.1f} ms | "
            f"git {record['git_ms']:.1f} ms | "
            f"{record['speedup']:.2f}x"
        )

    print()
    print(format_table(records))

    summary = {
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "rusty": rusty,
        "git": git,
        "platform": platform.platform(),
        "python": platform.python_version(),
        "cpu_count": os.cpu_count(),
        "repeats": args.repeats,
        "warm_cache": True,
        "results": records,
    }
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    print(f"\nwrote {args.json_out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
