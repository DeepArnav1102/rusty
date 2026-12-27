"""Compare real Rusty CLI responses with source inspection on one fixed tree."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter_ns

import tiktoken

from cli_source import executable, filtered, require, source, test_callers


ROOT = Path(__file__).resolve().parents[2]
REVISION = "b4c762980f9e2ea57a313cd9535697e3086dbc7f"
PASSES = 11
MODES = ["source", "before", "after"]
NAMED_MODES = ["source", "before", "phase2", "after"]
LOCATION_MODES = ["source", "reference", "before", "named", "after"]
PROFILE_MODES = [*LOCATION_MODES, "previous"]
# A fixture helper and an integration-style test in different files.
EXPAND = {("src/codegraph/hooks.rs", 738), ("src/codegraph/merge.rs", 1128)}
QUERIES = {
    "inventory": ["overview --format llm"],
    "symbol": ["neighborhood create_commit --depth 1 --max-nodes 1 --format json"],
    "callers": ["impact create_commit --depth 1 --format llm"],
    "neighborhood": ["neighborhood validate_worktree_path --depth 2 --direction callees --edges calls --format llm"],
    "chain": ["callchain --from run_diff --to similarity_ratio --format llm"],
    "impact": ["impact load_text_lines --depth 2 --format llm"],
    "combined": ["impact load_text_lines --depth 2 --format llm", "impact normalize_ws --depth 2 --format llm"],
}
FOCUSED = {"inventory": ["overview --view inventory"], "symbol": ["symbol create_commit"]}
RELATIONSHIPS = {
    "callers": "callers create_commit",
    "neighborhood": "neighborhood validate_worktree_path --depth 2 --direction callees --edges calls --view named",
    "chain": "callchain --from run_diff --to similarity_ratio --view named",
    "impact": "impact load_text_lines --depth 2 --view named",
    "combined": "impact load_text_lines normalize_ws --depth 2 --view named",
}


def parse_callers(text):
    entries = {}
    for line in text.splitlines():
        file, items = line.split(":", 1)
        for item in items.split(","):
            number, name = item.split()
            location = file, int(number)
            require(location not in entries, f"Duplicate declaration {location}")
            entries[location] = name
    return entries


def location_graph(run):
    args = ("graph", "query", "callers", "create_commit")
    text = run(*args, "--tests", "locations")
    named, location_text = text.split("tests (locations only) --snapshot ")
    token, *groups = location_text.splitlines()
    require(re.fullmatch(r"[0-9]{30}", token), "Missing caller snapshot")
    tests = set()
    for group in groups:
        file, lines = group.split(":")
        for n in lines.split(","):
            location = file, int(n)
            require(location not in tests, f"Duplicate test {location}")
            tests.add(location)
    require(EXPAND <= tests, "Missing requested test locations")
    flags = [arg for f, n in sorted(EXPAND) for arg in ("--expand", f"{f}:{n}")]
    details = run(*args, "--snapshot", token, *flags)
    return parse_callers(named), tests, parse_callers(details)


def check_navigation(task, answers):
    reference = answers["reference"]
    if task == "callers":
        reference, tests = reference
    require(answers["before"] == answers["named"] == reference, f"Named drift: {task}")
    # Also verify against the exact original 4,434-token contract.
    original = reference
    if task in ("callers", "impact", "combined"):
        original = tuple({(f, n) for f, n, _ in group} for group in reference)
    elif task == "chain":
        original = [name for _, _, name in reference]
    elif task == "neighborhood":
        names = [name for _, _, name in reference]
        original = set(zip(names, names[1:]))
    require(original == answers["source"], f"Original control drift: {task}")
    if task != "callers":
        require(answers["after"] == reference, f"Navigation mismatch: {task}")
        return [filtered(task, reference, True)]

    names = {(f, n): name for f, n, name in reference[0]}
    visible = {key: value for key, value in names.items() if key not in tests}
    detail = {key: names[key] for key in EXPAND}
    require(answers["after"] == (visible, tests, detail), f"Caller mismatch: {answers}")

    def grouped(items):
        return filtered("callers", ({(*key, value) for key, value in items.items()}, set()), True)

    header = grouped(visible) + "tests (locations only)\n"
    for file in sorted({f for f, _ in tests}):
        header += file + ":" + ",".join(str(n) for f, n in sorted(tests) if f == file) + "\n"
    return [header, grouped(detail)]


def named_graph(task, mode, run):
    if task in FOCUSED:
        return graph(task, "after", run)
    focused = mode == "after" or (mode == "phase2" and task not in ("impact", "combined"))
    queries = [RELATIONSHIPS[task]] if focused else QUERIES[task]
    if not focused and task in ("callers", "impact", "combined"):
        # LLM reports print `new` twice without scopes. Compare like for like
        # using the old compact format, which actually includes qualified names.
        queries = [q.replace("--format llm", "--format compact") for q in queries]
    texts = [run("graph", "query", *query.split()) for query in queries]
    require(not any("[truncated" in t for t in texts), f"Incomplete {task}")
    text = texts[0]
    if task in ("neighborhood", "chain"):
        if focused:
            line, = text.splitlines()
            file, route = line.split(": ", 1)
            return [(file, int(n), name) for name, n in
                    (node.rsplit(":", 1) for node in route.split(" -> "))]
        if task == "chain":
            return [(f, int(n), name) for name, f, n in re.findall(r"(\w+)\((\S+):(\d+)\)", text)]
        nodes = {key: (f, int(n), name) for key, name, f, n in
                 re.findall(r"^N (\S+) (\w+) (\S+):(\d+)$", text, re.M)}
        edges = re.findall(r"^E (\S+) -CALLS-> (\S+)$", text, re.M)
        require(len(edges) == 2 and len(nodes) == 3, "Expected a two-hop neighborhood")
        start, = set(nodes) - {b for _, b in edges}
        route = [start]
        for _ in edges:
            target, = [b for a, b in edges if a == route[-1]]
            route.append(target)
        return [nodes[key] for key in route]

    direct, indirect = set(), set()
    if not focused:
        for text in texts:
            first, second = text.split("DIRECT CALLERS")[1].split("TRANSITIVE DEPENDENTS")
            for group, section in [(direct, first), (indirect, second)]:
                group.update((f, int(n), name) for name, f, n in
                             re.findall(r"^  - (\S+) \((\S+):(\d+)\)$", section, re.M))
        return direct, indirect - direct

    file = None
    for line in text.splitlines():
        if task == "callers":
            file, items = line.split(":", 1)
            group = direct
        elif line.endswith(".rs"):
            file = line
            continue
        else:
            label, items = line.split(":", 1)
            group = {"direct": direct, "indirect": indirect}[label]
        require(file, "Missing file header")
        for item in items.split(","):
            line_no, name = item.split()
            entry = file, int(line_no), name
            require(entry not in direct | indirect, f"Duplicate dependent {entry}")
            group.add(entry)
    return direct, indirect


def graph(task, mode, run):
    queries = FOCUSED.get(task, QUERIES[task]) if mode == "after" else QUERIES[task]
    texts = [run("graph", "query", *query.split()) for query in queries]
    text = texts[0]
    if task == "inventory":
        if mode == "before":
            counts = [int(re.search(lang + r"\((\d+)\)", text)[1]) for lang in ("rust", "python")]
            entries = re.findall(r"\b(main|run)\(([\w/]+\.rs):(\d+)\)", text.split("ENTRY:")[1])
            return counts, {(f, int(n), name) for name, f, n in entries if executable(f, name)}
        header, *entries = text.splitlines()
        counts = re.fullmatch(r"rust:(\d+) python:(\d+)", header)
        # Charge any continuation before comparing the complete set.
        offset = 0
        while entries and entries[-1].startswith("[more entries:"):
            marker = re.fullmatch(r"\[more entries: --offset (\d+)\]", entries.pop())
            next_offset = int(marker[1])
            require(next_offset == len(entries) and offset < next_offset <= 4, "Invalid page")
            offset = next_offset
            page = run("graph", "query", *queries[0].split(), "--offset", str(offset))
            page_header, *more = page.splitlines()
            require(header == page_header, "Counts changed between inventory pages")
            entries.extend(more)
        result = set()
        for line in entries:
            file, n, name = re.fullmatch(r"(\S+):(\d+) (\w+)", line).groups()
            result.add((file, int(n), name))
        return list(map(int, counts.groups())), result
    if task == "symbol":
        if mode == "before":
            root = json.loads(text)["report"]["root"]
            return root["file_path"], root["start_line"], root["signature"]
        line, = text.splitlines()
        file, n, signature = line.split(":", 2)
        return file, int(n), signature
    require(not any("[truncated]" in t for t in texts), f"Incomplete {task}")
    if task == "neighborhood":
        nodes = dict(re.findall(r"^N (\S+) (\S+) ", text, re.M))
        return {(nodes[a], nodes[b]) for a, b in re.findall(r"E (\S+) -CALLS-> (\S+)", text)}
    if task == "chain":
        return re.findall(r"(\w+)\(src/[^)]+\)", text)
    direct, indirect = set(), set()
    for text in texts:
        sections = text.split("DIRECT:")[1].partition("TRANSITIVE:")
        for locations, section in [(direct, sections[0]), (indirect, sections[2])]:
            locations.update((f, int(n)) for f, n in re.findall(r"\(([\w/]+\.rs):(\d+)\)", section))
    return direct, indirect - direct


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def snapshot(directory):
    return {str(p.relative_to(directory)): digest(p) for p in directory.rglob("*") if p.is_file()}


class Trace:
    """Record each process once and require identical output on timed passes."""

    def __init__(self, cwd, records, binary=None, timings=False):
        self.cwd = cwd
        self.records = records
        self.binary = binary
        self.position = 0
        self.env = dict(os.environ, RUSTY_GRAPH_TIMINGS="1") if timings else None

    def __call__(self, *args):
        argv = [str(self.binary), *args] if self.binary else list(args)
        start = perf_counter_ns()
        proc = subprocess.run(argv, cwd=self.cwd, capture_output=True, text=True, env=self.env,
                               stdin=subprocess.DEVNULL)
        elapsed = (perf_counter_ns() - start) / 1e6
        stderr = proc.stderr
        measurements = None
        if self.env and proc.returncode == 0:
            match = re.search(r"^graph_timings_us (.+)\n", stderr, re.M)
            require(match, f"Missing stage timings: {argv}")
            measurements = json.loads(match[1])
            measurements["outside"] = round(elapsed * 1000) - sum(measurements.values())
            stderr = stderr[:match.start()] + stderr[match.end():]
        record = dict(argv=argv, stdout=proc.stdout, stderr=stderr, exit=proc.returncode)
        if self.position == len(self.records):
            self.records.append({**record, "ms": []})
        stored = self.records[self.position]
        require(all(record[k] == stored[k] for k in record), f"Unstable command: {argv}")
        stored["ms"].append(elapsed)
        if measurements:
            stored.setdefault("timings_us", []).append(measurements)
        self.position += 1
        require(proc.returncode == 0, f"Command failed: {argv}\n{proc.stderr}")
        return proc.stdout


def profiles(evidence):
    if evidence["timings"]:
        return PROFILE_MODES
    return LOCATION_MODES if evidence["locations"] else NAMED_MODES if evidence["named"] else MODES


def benchmark(base, binaries, evidence):
    named = evidence["named"]
    locations = evidence["locations"]
    modes = profiles(evidence)
    archive = subprocess.check_output(["git", "archive", REVISION], cwd=ROOT)
    raw, indexed = [base / name / "rusty" for name in ("source", "indexed")]
    for directory in [raw, indexed]:
        directory.mkdir(parents=True)
        subprocess.run(["tar", "-x", "-C", directory], input=archive, check=True)
    files = snapshot(raw)
    require(files == snapshot(indexed) and len(files) == 196, "Archive mismatch")
    evidence["files"] = len(files)
    evidence["tree_sha256"] = hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest()
    setup = Trace(indexed, evidence["setup"], binaries["after"])
    setup("init")
    setup("graph", "index")
    status = json.loads(setup("graph", "status", "--json"))
    require(status["active"] and not status["failures"] and not status["excluded_blobs"]
            and not status["pending_paths"], f"Incomplete index: {status}")
    require(all(digest(indexed / name) == h for name, h in files.items()), "Index changed inputs")
    evidence["index_bytes"] = sum(p.stat().st_size for p in (indexed / ".rusty/kg").rglob("*") if p.is_file())

    for trial in range(PASSES + 1):
        rotation = trial % len(modes)
        order = modes[rotation:] + modes[:rotation]
        for task in QUERIES:
            row = evidence["tasks"].setdefault(task, {})
            answers = {}
            for mode in order:
                stats = row.setdefault(mode, {"commands": [], "ms": []})
                arm = {"phase2": "after", "named": "after", "previous": "before"}.get(mode, mode)
                binary = binaries.get(arm)
                trace = Trace(indexed if binary else raw, stats["commands"], binary,
                              evidence["timings"] and arm == "after")
                start = perf_counter_ns()
                if mode == "source":
                    answers[mode] = source(task, trace, named)
                elif mode == "reference":
                    answer = source(task, trace, True)
                    answers[mode] = (answer, test_callers(trace, answer[0])) if task == "callers" else answer
                elif locations:
                    if mode in ("after", "previous") and task == "callers":
                        answers[mode] = location_graph(trace)
                    else:
                        answers[mode] = named_graph(task, "after", trace)
                elif named:
                    answers[mode] = named_graph(task, mode, trace)
                else:
                    answers[mode] = graph(task, mode, trace)
                stats["ms"].append((perf_counter_ns() - start) / 1e6)
                require(trace.position == len(trace.records), f"Command count changed: {task}")
            if locations:
                if evidence["timings"]:
                    require(answers["previous"] == answers["after"], f"Navigation drift: {task}")
                require([c["stdout"] for c in row["before"]["commands"]] ==
                        [c["stdout"] for c in row["named"]["commands"]], f"Named output changed: {task}")
                row["filtered_navigation"] = {"responses": check_navigation(task, answers)}
            else:
                require(all(answer == answers["source"] for answer in answers.values()), f"{task}: {answers}")
            row["filtered"] = {"stdout": filtered(task, answers["source"], named)}
    require(files == snapshot(raw), "Source-only copy changed")
    setup("graph", "status", "--json")
    require(evidence["setup"][2]["stdout"] == evidence["setup"][-1]["stdout"], "Status changed")


def count_outputs(evidence):
    encoder = tiktoken.get_encoding("o200k_base")

    def tokens(text):
        return len(encoder.encode_ordinary(text))

    for command in evidence["setup"]:
        command["tokens"] = tokens(command["stdout"])
    for row in evidence["tasks"].values():
        for mode, stats in row.items():
            if mode == "filtered_navigation":
                stats["tokens"] = sum(tokens(text) for text in stats["responses"])
                continue
            if mode == "filtered":
                stats["tokens"] = tokens(stats["stdout"])
                continue
            for cmd in stats["commands"]:
                cmd["tokens"] = tokens(cmd["stdout"])
            stats["tokens"] = sum(cmd["tokens"] for cmd in stats["commands"])


def score(evidence):
    tasks = evidence["tasks"]
    locations = evidence["locations"]
    modes = profiles(evidence)
    for task, row in tasks.items():
        for mode in modes:
            row[mode]["median_ms"] = median(row[mode]["ms"][1:])
        print(task, {k: v["tokens"] for k, v in row.items()})
    totals = {}
    for mode in modes + (["filtered", "filtered_navigation"] if locations else ["filtered"]):
        totals[mode] = dict(tokens=sum(row[mode]["tokens"] for row in tasks.values()))
        if not mode.startswith("filtered"):
            totals[mode]["commands"] = sum(len(row[mode]["commands"]) for row in tasks.values())
            totals[mode]["median_ms"] = median(
                sum(row[mode]["ms"][i] for row in tasks.values()) for i in range(1, PASSES + 1)
            )
    if locations:
        require(totals["source"]["tokens"] == 4434, "Original source control drifted")
        require(totals["before"]["tokens"] == totals["named"]["tokens"] == 575, "Named drift")
        require(totals["after"]["commands"] == 8, "Missing expansion")
        first, expansion = tasks["callers"]["after"]["commands"]
        complete = totals["after"]["tokens"]
        evidence["navigation"] = dict(
            initial_tokens=complete - expansion["tokens"],
            expansion_tokens=expansion["tokens"],
            complete_tokens=complete,
            ceiling=456,
            remaining_tokens=456 - complete,
            saved_vs_phase3=totals["before"]["tokens"] - complete,
            saved_vs_raw=totals["source"]["tokens"] - complete,
            full_list_retry_tokens=complete - expansion["tokens"] + tasks["callers"]["named"]["tokens"],
            initial_caller_tokens=first["tokens"],
        )
        if evidence["timings"]:
            require(totals["previous"]["tokens"] == complete == 409, "Navigation baseline drifted")
            for mode in ("named", "after"):
                commands = [cmd for row in tasks.values() for cmd in row[mode]["commands"]]
                totals[mode]["median_stage_ms"] = {
                    key: median(sum(cmd["timings_us"][i][key] for cmd in commands)
                                for i in range(1, PASSES + 1)) / 1000
                    for key in commands[0]["timings_us"][0]
                }
            totals["after"]["multi_root_ms"] = tasks["combined"]["after"]["median_ms"]
    elif evidence["named"]:
        require(totals["after"]["commands"] == 7, "Expected one query per task")
    else:
        require(totals["source"]["tokens"] == 4434, "Source control drifted")
        require(totals["before"]["tokens"] == 2525, "Graph control drifted")
    require(tasks["symbol"]["after"]["tokens"] <= 26, "Symbol budget exceeded")
    evidence["totals"] = totals
    print(json.dumps(totals, indent=2))
    if locations:
        require(totals["after"]["tokens"] <= 456, "Navigation exceeded the complete exchange budget")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/rusty")
    parser.add_argument("--before", type=Path, help="Old binary; default: run legacy commands on --binary")
    parser.add_argument("--output", type=Path, required=True)
    profile = parser.add_mutually_exclusive_group()
    profile.add_argument("--named", action="store_true", help="Compare Phases 1–3 including qualified names and locations")
    profile.add_argument("--locations", action="store_true", help="Compare Phase 3 with test locations plus a two-name expansion")
    parser.add_argument("--timings", action="store_true", help="Phase 5: profile candidate queries against Phase 4")
    args = parser.parse_args()
    if args.timings and not (args.locations and args.before):
        parser.error("--timings requires --locations and --before PHASE4")
    os.environ.pop("RUSTY_GRAPH_TIMINGS", None)
    os.environ.pop("RIPGREP_CONFIG_PATH", None)
    require(tiktoken.__version__ == "0.14.0", "Install tiktoken==0.14.0")
    binaries = {"before": (args.before or args.binary).resolve(), "after": args.binary.resolve()}
    evidence = dict(revision=REVISION, named=args.named, locations=args.locations, timings=args.timings,
                    encoding="o200k_base", tiktoken=tiktoken.__version__,
                    python=platform.python_version(), warmups=1, passes=PASSES,
                    versions={}, binaries={}, setup=[], tasks={})
    for tool in ("git", "tar", "rg", "awk", "sed"):
        flag = ["-W", "version"] if tool == "awk" else ["--version"]
        version = subprocess.check_output([tool, *flag], text=True, stderr=subprocess.STDOUT)
        evidence["versions"][tool] = version.splitlines()[0]
    for mode, binary in binaries.items():
        version = subprocess.check_output([binary, "--version"], text=True).strip()
        evidence["binaries"][mode] = dict(version=version, sha256=digest(binary))
    try:
        with TemporaryDirectory(prefix="rusty-cli-") as directory:
            benchmark(Path(directory), binaries, evidence)
        for mode, binary in binaries.items():
            require(digest(binary) == evidence["binaries"][mode]["sha256"], "Binary changed during run")
    except Exception:
        count_outputs(evidence)
        args.output.write_text(json.dumps(evidence, indent=2) + "\n")
        raise
    count_outputs(evidence)
    try:
        score(evidence)
    finally:
        args.output.write_text(json.dumps(evidence, indent=2) + "\n")


if __name__ == "__main__":
    main()
