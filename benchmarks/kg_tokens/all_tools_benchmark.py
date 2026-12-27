"""Benchmark every Rusty graph query tool and CLI query command in three arms.

Arms:
  * without KG: full contents of the relevant source files
  * KG compact: current `rusty graph` compact output
  * KG LLM: current `rusty graph` LLM output

The runner snapshots the current working tree, indexes the isolated copy, runs
real CLI commands and a real MCP stdio server, checks required evidence, and
records raw output/logs plus o200k_base token counts.
"""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from time import perf_counter_ns

import tiktoken


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
MANIFEST = HERE / "all_tools_manifest.json"
FORMATS = ("compact", "llm")
COUNT = tiktoken.get_encoding("o200k_base").encode_ordinary


def count(text):
    return len(COUNT(text))


def char4(text):
    return (len(text) + 3) // 4


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def require(ok, message):
    if not ok:
        raise AssertionError(message)


def git_files(root):
    raw = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=root,
    )
    names = [os.fsdecode(part) for part in raw.split(b"\0") if part]
    return sorted(dict.fromkeys(names))


def copy_snapshot(root, dest):
    files = {}
    for name in git_files(root):
        source = root / name
        if not source.is_file():
            continue
        target = dest / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, target)
        files[name] = digest(target)
    tree_hash = hashlib.sha256(
        json.dumps(files, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()
    return files, tree_hash


def run_process(argv, cwd):
    start = perf_counter_ns()
    proc = subprocess.run(
        list(map(str, argv)),
        cwd=cwd,
        capture_output=True,
        text=True,
        stdin=subprocess.DEVNULL,
    )
    elapsed_ms = (perf_counter_ns() - start) / 1e6
    return proc, elapsed_ms


class McpSession:
    def __init__(self, binary, cwd, fmt):
        self.argv = [str(binary), "graph", "mcp", "--max-nodes", "1000", "--format", fmt]
        self.cwd = cwd
        self.process = None
        self.next_id = 0
        self.discovery = []
        self.logs = {}

    def __enter__(self):
        self.process = subprocess.Popen(
            self.argv,
            cwd=self.cwd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        self.rpc(self.discovery, "initialize", {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "rusty-all-tools-bench", "version": "1"},
        })
        self.process.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
        self.process.stdin.flush()
        result, _ = self.rpc(self.discovery, "tools/list", {})
        require(len(result["tools"]) == 7, f"expected 7 MCP tools: {len(result['tools'])}")
        return self

    def __exit__(self, *exc):
        if self.process and self.process.poll() is None:
            self.process.stdin.close()
            self.process.wait(timeout=15)
        if self.process and self.process.stderr:
            self.process.stderr.close()

    def rpc(self, log, method, params):
        self.next_id += 1
        request = (
            json.dumps(
                {"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params},
                separators=(",", ":"),
            )
            + "\n"
        )
        start = perf_counter_ns()
        self.process.stdin.write(request)
        self.process.stdin.flush()
        response = self.process.stdout.readline()
        elapsed_ms = (perf_counter_ns() - start) / 1e6
        require(response, f"MCP server closed while waiting for {method}")
        packet = json.loads(response)
        require(packet.get("id") == self.next_id and "result" in packet,
                f"Unexpected MCP response: {response[:500]}")
        result = packet["result"]
        text = "".join(block.get("text", "") for block in result.get("content", []))
        log.append({
            "request": request,
            "response": response,
            "request_tokens": count(request),
            "response_tokens": count(response),
            "text_tokens": count(text),
            "ms": elapsed_ms,
        })
        return result, text


def discovery_summary(log):
    return {
        "calls": len(log),
        "request_tokens": sum(x["request_tokens"] for x in log),
        "response_tokens": sum(x["response_tokens"] for x in log),
        "text_tokens": sum(x["text_tokens"] for x in log),
        "ms": sum(x["ms"] for x in log),
        "log": log,
    }


def caller_locations(text):
    locations = set()
    for line in text.splitlines():
        if line.startswith("Direct callers of"):
            continue
        match = re.match(r"^([A-Za-z0-9_./-]+\.rs):(.*)$", line)
        if match:
            file_path, rest = match.groups()
            for part in rest.split(","):
                number = re.match(r"\s*(\d+)\b", part)
                if number:
                    locations.add(f"{file_path}:{number[1]}")
        else:
            for file_path, number in re.findall(r"([A-Za-z0-9_./-]+\.rs):(\d+)", line):
                locations.add(f"{file_path}:{number}")
    return locations


def check_task(task, text):
    missing = [item for item in task.get("require", []) if item not in text]
    if "callers_expected" in task:
        expected = set(task["callers_expected"])
        actual = caller_locations(text)
        missing.extend(sorted(f"caller:{loc}" for loc in expected - actual))
        if actual - expected:
            missing.extend(sorted(f"unexpected:{loc}" for loc in actual - expected))
    truncated = "[truncated" in text
    if missing:
        status = "missing_evidence"
    elif truncated and task.get("allow_truncated"):
        status = "verified_explicit_cap"
    elif truncated:
        status = "truncated_incomplete"
    else:
        status = "verified_complete"
    return {
        "status": status,
        "complete_verified": not missing and (not truncated or bool(task.get("allow_truncated"))),
        "missing": missing,
        "truncated": truncated,
        "explicit_cap": task.get("explicit_cap") if truncated and task.get("allow_truncated") else None,
    }


def source_files_for(work, task, all_sources):
    if task.get("baseline") == "all_sources":
        return all_sources
    return task["baseline_files"]


def baseline_measure(work, task, all_sources, cache):
    files = source_files_for(work, task, all_sources)
    key = tuple(files)
    if key not in cache:
        parts = []
        per_file = {}
        for name in files:
            text = (work / name).read_text(errors="replace")
            parts.append(text)
            per_file[name] = {"tokens": count(text), "bytes": len(text.encode())}
        joined = "\n".join(parts)
        cache[key] = {
            "files": files,
            "file_count": len(files),
            "per_file": per_file,
            "text": joined,
            "tokens": count(joined),
            "char4": char4(joined),
            "bytes": len(joined.encode()),
        }
    cached = cache[key]
    missing = [term for term in task.get("baseline_terms", []) if term not in cached["text"]]
    require(not missing, f"Baseline source lacks required terms for {task['id']}: {missing}")
    return {k: v for k, v in cached.items() if k != "text"}


def cli_arm(binary, work, task, fmt):
    argv = [str(binary), *task["cli_args"]]
    if task.get("cli_format"):
        argv += ["--format", fmt]
    proc, elapsed_ms = run_process(argv, work)
    require(proc.returncode == 0, f"CLI failed for {task['id']} {fmt}: {proc.stderr}")
    checks = check_task(task, proc.stdout)
    return {
        "argv": argv,
        "exit": proc.returncode,
        "stdout": proc.stdout,
        "stderr": proc.stderr,
        "tokens": count(proc.stdout),
        "char4": char4(proc.stdout),
        "bytes": len(proc.stdout.encode()),
        "ms": elapsed_ms,
        "format_supported": bool(task.get("cli_format")),
        **checks,
    }


def mcp_arm(session, task, fmt):
    if task.get("mcp_args") is None:
        return None
    args = dict(task["mcp_args"])
    if task.get("mcp_format"):
        args["format"] = fmt
    log = []
    pages = []
    call_log_ranges = []
    while True:
        start = len(session.discovery)  # only for numbering; use local log below
        before = len(log)
        result, text = session.rpc(
            log, "tools/call", {"name": task["tool"], "arguments": args}
        )
        pages.append(text)
        call_log_ranges.append((before, len(log)))
        require(not result.get("isError"), f"MCP error for {task['id']} {fmt}: {text}")
        cursor = re.search(r"^next_cursor: offset:(\d+)$", text, re.M)
        if not cursor:
            break
        require(len(pages) < 100, f"too many pages for {task['id']}")
        args["cursor"] = f"offset:{cursor[1]}"
    combined = "\n".join(pages)
    checks = check_task(task, combined)
    return {
        "tool": task["tool"],
        "arguments": dict(task["mcp_args"], **({"format": fmt} if task.get("mcp_format") else {})),
        "pages": len(pages),
        "page_tokens": [count(page) for page in pages],
        "text": combined,
        "tokens": count(combined),
        "char4": char4(combined),
        "bytes": len(combined.encode()),
        "ms": sum(entry["ms"] for entry in log),
        "format_supported": bool(task.get("mcp_format")),
        "log": log,
        **checks,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/rusty")
    parser.add_argument("--manifest", type=Path, default=MANIFEST)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    require(tiktoken.__version__ == "0.14.0", f"tiktoken 0.14.0 required, found {tiktoken.__version__}")
    binary = args.binary.resolve()
    manifest = json.loads(args.manifest.read_text())

    git_revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    git_dirty = bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT, text=True).strip())

    with tempfile.TemporaryDirectory(prefix="rusty-all-tools-", dir=os.environ.get("BENCH_TMPDIR", "/mnt/projects/git-rust")) as tmp:
        work = Path(tmp) / "repo"
        work.mkdir()
        files_before, tree_hash = copy_snapshot(ROOT, work)
        all_sources = sorted(name for name in files_before if name.endswith((".rs", ".py")))

        setup = []
        for argv in ([str(binary), "init"], [str(binary), "graph", "index"]):
            proc, elapsed_ms = run_process(argv, work)
            require(proc.returncode == 0, f"Setup failed {argv}: {proc.stderr}")
            setup.append({"argv": argv, "exit": proc.returncode, "stdout": proc.stdout,
                          "stderr": proc.stderr, "ms": elapsed_ms})
        status_proc, _ = run_process([str(binary), "graph", "status", "--json"], work)
        require(status_proc.returncode == 0, status_proc.stderr)
        status_json = json.loads(status_proc.stdout)
        require(status_json["active"] and not status_json.get("pending_paths")
                and not status_json.get("failures"), f"Incomplete index: {status_json}")
        stats_proc, _ = run_process([str(binary), "graph", "status", "--stats"], work)
        require(stats_proc.returncode == 0, stats_proc.stderr)
        stats_text = stats_proc.stdout
        match = re.search(r": (\d+) nodes, (\d+) edges, (\d+) files", stats_text)
        require(match, f"Cannot parse graph stats: {stats_text[:200]}")
        index_stats = {
            "nodes": int(match[1]),
            "edges": int(match[2]),
            "files": int(match[3]),
            "stats": stats_text,
            "status_json": status_json,
        }
        require(index_stats["files"] == len(all_sources),
                f"Indexed files {index_stats['files']} != source files {len(all_sources)}")

        # Indexing must not modify any tracked/copied input file.
        for name, original_hash in files_before.items():
            require(digest(work / name) == original_hash, f"Index changed input {name}")

        baseline_cache = {}
        results = {}
        for task in manifest["tasks"]:
            baseline = baseline_measure(work, task, all_sources, baseline_cache)
            results[task["id"]] = {
                "id": task["id"],
                "title": task["title"],
                "tool": task["tool"],
                "baseline": baseline,
                "cli": {"supported": task.get("cli_args") is not None,
                        "format_supported": bool(task.get("cli_format")), "arms": {}},
                "mcp": {"supported": task.get("mcp_args") is not None,
                        "format_supported": bool(task.get("mcp_format")), "arms": {}},
            }
            if task.get("cli_args") is not None:
                for fmt in FORMATS:
                    arm = cli_arm(binary, work, task, fmt)
                    results[task["id"]]["cli"]["arms"][fmt] = arm
                    print("cli", task["id"], fmt, arm["tokens"], arm["status"], flush=True)

        discovery = {}
        for fmt in FORMATS:
            with McpSession(binary, work, fmt) as session:
                for task in manifest["tasks"]:
                    if task.get("mcp_args") is None:
                        continue
                    arm = mcp_arm(session, task, fmt)
                    results[task["id"]]["mcp"]["arms"][fmt] = arm
                    print("mcp", task["id"], fmt, arm["tokens"], arm["status"], flush=True)
                discovery[fmt] = discovery_summary(session.discovery)

        # Drop the full baseline text from the cache before constructing output.
        output = {
            "manifest": manifest["version"],
            "provenance": {
                "revision": git_revision,
                "dirty": git_dirty,
                "snapshot_sha256": tree_hash,
                "snapshot_file_count": len(files_before),
                "source_file_count": len(all_sources),
                "source_files": all_sources,
                "snapshot_files": files_before,
                "binary": {
                    "path": str(binary),
                    "sha256": digest(binary),
                    "bytes": binary.stat().st_size,
                },
                "tiktoken_version": tiktoken.__version__,
                "encoding": "o200k_base",
                "setup": setup,
                "index": index_stats,
                "mcp_discovery": discovery,
            },
            "tasks": list(results.values()),
        }
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(output, indent=2) + "\n")
        print("wrote", args.output, args.output.stat().st_size, flush=True)


if __name__ == "__main__":
    main()
