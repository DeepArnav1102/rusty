"""Independent source procedures for the pinned Rusty CLI comparison.

These are deliberately narrow Rust syntax rules, not a general name resolver.
No path or intermediate function is obtained from a graph query.
"""

from collections import defaultdict
import re


def require(condition, message):
    if not condition:
        raise ValueError(message)


OWNERS = r'''BEGIN{n=split(sites,a," ");for(i=1;i<=n;i++)site[a[i]]=1}
 FNR==1{owner=""}
 /^[[:space:]]*(pub(\([^)]*\))? )?fn [[:alnum:]_]+[[:space:]]*\(/{owner=FILENAME ":" FNR ":" $0}
 (FILENAME ":" FNR) in site && !seen[owner]++{print owner}'''


# The named workload also needs the enclosing top-level impl or test module.
# Capture it while reading the caller files, not by consulting graph output.
NAMED_OWNERS = OWNERS.replace('FNR==1{owner=""}', r'''FNR==1{owner="";scope=""}
 /^(impl|mod) [[:alnum:]_]+ \{/{scope=$2}
 /^}/{scope=""}''').replace('FNR ":" $0', 'FNR ":" scope ":" $0')


def source(task, run, named=False):
    declarations = {}

    def search(pattern):
        return run("rg", "-nH", "--sort", "path", "-g", "*.rs", pattern)

    def locate(name):
        pattern = r"^\s*(pub(\([^)]*\))? )?fn " + name + r"\s*\("
        line, = search(pattern).splitlines()
        file, number, text = line.split(":", 2)
        return file, int(number), text

    def upstream(names):
        hits = search(r"\b(" + "|".join(sorted(names)) + r")\s*\(")
        sites = defaultdict(list)
        for hit in hits.splitlines():
            file, number, text = hit.split(":", 2)
            definition = re.search(r"\bfn (\w+)\s*\(", text)
            if definition:
                declarations[definition[1]] = (file, int(number), definition[1])
            else:
                sites[file].append(number)
        require(sites, f"No callers of {names}")
        if names == {"create_commit"}:
            require(sum(map(len, sites.values())) == 39, "Expected 39 call sites")
        args = " ".join(f"{f}:{n}" for f, lines in sites.items() for n in lines)
        owners = run("awk", "-v", "sites=" + args, NAMED_OWNERS if named else OWNERS, *sorted(sites))
        result = {}
        for line in owners.splitlines():
            file, number, text = line.split(":", 2)
            scope, text = text.split(":", 1) if named else ("", text)
            name = re.search(r"\bfn (\w+)", text)[1]
            result[file, int(number)] = f"{scope}::{name}" if scope else name
        return result

    if task == "inventory":
        files = run("rg", "--files", "--sort", "path", "-g", "*.rs", "-g", "*.py")
        counts = [sum(f.endswith(ext) for f in files.splitlines()) for ext in (".rs", ".py")]
        entries = set()
        for hit in search(r"^(pub )?fn (main|run)\(").splitlines():
            file, number, text = hit.split(":", 2)
            name = re.search(r"fn (\w+)", text)[1]
            if executable(file, name):
                entries.add((file, int(number), name))
        require(counts == [149, 4] and len(entries) == 4, "Unexpected source inventory")
        return counts, entries

    if task == "symbol":
        file, line, text = locate("create_commit")
        return file, line, text.removesuffix(" {")

    if task == "neighborhood":
        current = "validate_worktree_path"
        edges = set()
        path = []
        for _ in range(2):
            file, line, _ = locate(current)
            path.append((file, line, current))
            body = run("sed", "-n", f"{line},/^}}/p", file)
            callee, = re.findall(r"^\s*([a-z_]\w*)\(", body, re.M)
            edges.add((current, callee))
            current = callee
        if named:
            file, line, _ = locate(current)
            return [*path, (file, line, current)]
        return edges

    if task == "chain":
        path = ["similarity_ratio"]
        while len(path) < 9:
            candidates = upstream({path[0]})
            file, = {f for f, _ in candidates}
            if len(path) == 1:
                # Production and tests share a file on this snapshot.
                production = file
                marker = run("rg", "-n", r"^#\[cfg\(test\)\]", file)
                test_start = int(marker.split(":")[0])
            require(file == production, "Unexpected cross-file caller")
            (line, caller), = [(n, name) for (_, n), name in candidates.items() if n < test_start]
            declarations[caller] = (file, line, caller)
            path.insert(0, caller)
            if caller == "run_diff":
                require(len(path) == 4, "Expected three production edges")
                return [declarations[name] for name in path] if named else path
        raise ValueError(f"Path not found: {path}")

    roots = {
        "callers": {"create_commit"},
        "impact": {"load_text_lines"},
        "combined": {"load_text_lines", "normalize_ws"},
    }[task]
    direct = upstream(roots)
    indirect = {} if task == "callers" else upstream({n.split("::")[-1] for n in direct.values()})
    for key in direct:
        indirect.pop(key, None)
    expected = {"callers": (21, 0), "impact": (1, 4), "combined": (2, 4)}
    require((len(direct), len(indirect)) == expected[task], "Unexpected caller counts")
    if named:
        return tuple({(f, n, name) for (f, n), name in group.items()} for group in (direct, indirect))
    return set(direct), set(indirect)


def executable(file, name):
    """Select conventional Rust CLI roots and public library run declarations."""
    return (name == "main" and re.fullmatch(r"(?:.*/)?src/(?:main|bin/\w+)\.rs", file)) or (
        name == "run" and file.endswith("src/lib.rs")
    )


def test_callers(run, callers):
    """On the frozen sources these are all top-level cfg(test) modules."""
    files = sorted({f for f, _, _ in callers})
    modules = run("awk", r'''FNR==1 {start=0; prev=""}
        prev=="#[cfg(test)]" && /^mod tests \{/ {start=FNR}
        start && /^}/ {print FILENAME ":" start ":" FNR; start=0}
        {prev=$0}''', *files)
    tests = set()
    for module in modules.splitlines():
        file, first, last = module.split(":")
        tests.update((f, n) for f, n, _ in callers if f == file and int(first) < n < int(last))
    require(len(tests) == 17, "Expected 17 callers in test-only modules")
    return tests


def filtered(task, answer, named=False):
    """The local pipeline emits only requested facts, once per question."""
    if task == "inventory":
        (rust, python), entries = answer
        return f"rust:{rust} python:{python}\n" + "".join(
            f"{f}:{n} {name}\n" for f, n, name in sorted(entries)
        )
    if task == "symbol":
        return "{}:{}:{}\n".format(*answer)
    if named:
        if task in ("neighborhood", "chain"):
            file, = {f for f, _, _ in answer}
            return file + ": " + " -> ".join(f"{name}:{n}" for _, n, name in answer) + "\n"
        files = sorted({f for group in answer for f, _, _ in group})
        text = ""
        for file in files:
            text += file + (":" if task == "callers" else "\n")
            for label, group in zip(("direct:", "indirect:"), answer):
                names = [f"{n} {name}" for f, n, name in sorted(group) if f == file]
                if names:
                    text += ("" if task == "callers" else label) + ",".join(names) + "\n"
        return text
    if task == "neighborhood":
        return "".join(f"{a} -> {b}\n" for a, b in sorted(answer))
    if task == "chain":
        return " -> ".join(answer) + "\n"
    direct, indirect = answer
    text = ""
    for label, locations in [("direct", direct), ("indirect", indirect)]:
        if locations:
            text += label + ":\n" + "".join(f"{f}:{n}\n" for f, n in sorted(locations))
    return text
