#!/usr/bin/env python3
"""Retained executable comparison; developer tooling, never a c runtime dependency.

Each case runs N/2N fixtures at three path lengths. Every measured round cycles
through one of six permutations of control/candidate/control-null. Output byte
parity is mandatory. Perf and ASLR probes are recorded; failed probes cannot be
silently counted as performance evidence.
"""
import argparse
import hashlib
import itertools
import json
import os
from pathlib import Path
import platform
import random
import shutil
import statistics
import subprocess
import tempfile
import time
import uuid

EVENTS = ("instructions:u", "cycles:u", "branches:u", "branch-misses:u",
          "page-faults", "minor-faults")
ARMS = ("control", "candidate", "null")
ORDERS = tuple(itertools.permutations(ARMS))


def run(argv, **kwargs):
    result = subprocess.run(argv, capture_output=True, **kwargs)
    if result.returncode:
        raise RuntimeError(f"command failed ({result.returncode}): {argv}\n"
                           + result.stderr.decode(errors="replace"))
    return result


def heading(level, title, identity):
    org_id = uuid.uuid5(uuid.NAMESPACE_URL, identity)
    return (f"{'*' * level} {title}\n:PROPERTIES:\n:ID: org:{org_id}\n"
            ":ADDED: [2026-10-01 Thu 10:00]\n:END:\n")


def fixture(root, size, brief):
    """Deterministic source data; graph scaling and brief-body scaling are separate."""
    root.mkdir(parents=True)
    (root / "AGENTS.md").write_text("Benchmark fixture\n")
    notes = root / "notes"
    lane = notes / "main"
    for name in ("active", "next"):
        (lane / name).mkdir(parents=True)
        (lane / name / ".gitignore").write_text("# keep directory\n")
    for name in ("index", "sequence", "archive-log"):
        (lane / f"{name}.org").write_text(heading(1, "Content", name)
                                         + heading(1, "COMMENT meta", name + "-meta"))
    count = 1 if brief else size
    for number in range(125, 125 + count):
        cid = f"C{number}"
        directory = notes / cid
        directory.mkdir()
        meta = heading(1, "COMMENT meta", cid + "-meta").replace(
            ":END:\n", f":CARD_ID: {cid}\n:LANE: main\n:TODO_STATE: TODO\n:MODE: CONTRACT\n:END:\n")
        text = meta + f"#+title: {cid} — Fixture {number}\n#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED\n"
        text += heading(1, "Context", cid + "-context") + "A reproducible benchmark card.\n"
        text += heading(1, "Scope and gate", cid + "-scope") + "Read-only fixture queries.\n"
        units = size if brief else 1
        for unit in range(units):
            text += heading(1, f"TODO Task {unit}", cid + f"-task-{unit}")
            text += "Measured content with stable wording and no external references.\n"
        (directory / "index.org").write_text(text)
        (lane / "next" / cid).symlink_to(f"../../{cid}")
    state = {"schema": "codex-task-id-allocations-v1", "next_id": 125 + count,
             "allocations": [dict(sequence=1, kind="legacy-bootstrap", first=1,
                                  last=124, count=124, lane="legacy", purpose="protected examples"),
                             dict(sequence=2, kind="reservation", first=125,
                                  last=124 + count, count=count, lane="main", purpose="benchmark corpus")]}
    (notes / "codex-task-id-allocations.json").write_text(json.dumps(state))
    for args in (("init", "-q"), ("config", "user.name", "Benchmark"),
                 ("config", "user.email", "benchmark@example.invalid"),
                 ("config", "commit.gpgsign", "false"), ("add", "."),
                 ("commit", "-qm", "Deterministic benchmark corpus")):
        run(["git", "-C", str(root), *args])
    digest = hashlib.sha256()
    for path in sorted(root.rglob("*.org")):
        digest.update(str(path.relative_to(root)).encode())
        digest.update(path.read_bytes())
    return digest.hexdigest()


def commands(root, case):
    common = ["--root", str(root), "--print"]
    return common + {"path": ["path", "125"], "list": ["list", "--limit", "2000"],
                     "status": ["status", "--limit", "2000"],
                     "brief": ["show-brief", "125", "--no-links", "--tokens", "250000"]}[case]


def probe(argv):
    result = subprocess.run(argv, capture_output=True)
    return {"available": result.returncode == 0, "command": argv,
            "stderr": result.stderr.decode(errors="replace"), "exit": result.returncode}


def source_state(executable):
    repository = next((path for path in executable.resolve().parents
                       if (path / ".git").exists()), None)
    if repository is None:
        return {"available": False, "note": "retained artifact outside a source checkout"}
    revision = run(["git", "-C", str(repository), "rev-parse", "HEAD"]).stdout.decode().strip()
    status = run(["git", "-C", str(repository), "status", "--porcelain",
                  "--untracked-files=all"]).stdout.decode().splitlines()
    return {"available": True, "revision": revision, "dirty": bool(status), "paths": status}


def counters(stderr):
    parsed = {}
    for line in stderr.decode(errors="replace").splitlines():
        fields = line.split(",")
        if len(fields) < 5:
            continue
        event = fields[2].removesuffix(":u")
        if event not in {name.removesuffix(":u") for name in EVENTS}:
            continue
        try:
            parsed[event] = {"value": float(fields[0]), "enabled_percent": float(fields[4])}
        except ValueError:
            raise RuntimeError(f"perf counter unavailable: {line}") from None
    if len(parsed) != len(EVENTS):
        raise RuntimeError(f"missing perf counters: {stderr.decode(errors='replace')}")
    if any(value["enabled_percent"] != 100 for value in parsed.values()):
        raise RuntimeError("PMU multiplexing detected; requested counters must remain fully enabled")
    return parsed


def percentile(values, probability):
    values = sorted(values)
    position = (len(values) - 1) * probability
    low = int(position)
    fraction = position - low
    return values[low] * (1 - fraction) + values[min(low + 1, len(values) - 1)] * fraction


def interval(values):
    rng = random.Random(161)
    bootstraps = [statistics.median(rng.choices(values, k=len(values))) for _ in range(2000)]
    return {"median": statistics.median(values), "bootstrap_95":
            [percentile(bootstraps, .025), percentile(bootstraps, .975)]}


def summarize(rows):
    summaries = []
    for case in sorted({row["case"] for row in rows}):
        for size in sorted({row["size"] for row in rows if row["case"] == case}):
            chosen = [row for row in rows if row["case"] == case and row["size"] == size]
            arms = {arm: [row for row in chosen if row["arm"] == arm] for arm in ARMS}
            metrics = ["wall_ns"] + list(chosen[0].get("counters", {}))
            item = {"case": case, "size": size, "arms": {}, "ratios": {}}
            for metric in metrics:
                extract = lambda row: row["wall_ns"] if metric == "wall_ns" else row["counters"][metric]["value"]
                for arm in ARMS:
                    item["arms"].setdefault(arm, {})[metric] = interval([extract(row) for row in arms[arm]])
                control = {(row["path"], row["round"]): extract(row) for row in arms["control"]}
                for arm in ("candidate", "null"):
                    ratios = [extract(row) / control[(row["path"], row["round"])] for row in arms[arm]]
                    item["ratios"].setdefault(arm, {})[metric] = interval(ratios)
            item["null_valid"] = {
                metric: bounds[0] <= 1.0 <= bounds[1]
                for metric in metrics
                for bounds in [item["ratios"]["null"][metric]["bootstrap_95"]]
            }
            item["instruction_comparison_valid"] = item["null_valid"].get("instructions", False)
            summaries.append(item)
    # N/2N removes the process-startup component for the graph/body workload.
    scaling = []
    for case in sorted({item["case"] for item in summaries}):
        pair = sorted((item for item in summaries if item["case"] == case), key=lambda item: item["size"])
        if len(pair) != 2:
            continue
        scaling.append({"case": case, "per_unit": {
            arm: {metric: (pair[1]["arms"][arm][metric]["median"] - pair[0]["arms"][arm][metric]["median"])
                  / (pair[1]["size"] - pair[0]["size"]) for metric in pair[0]["arms"][arm]}
            for arm in ARMS}})
    return summaries, scaling


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--control", type=Path, required=True, help="already retained baseline executable")
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--cpu", type=int, default=max(os.sched_getaffinity(0)))
    parser.add_argument("--size", type=int, default=32)
    parser.add_argument("--rounds", type=int, default=12, help="positive multiple of six")
    parser.add_argument("--cases", nargs="+", choices=("path", "list", "status", "brief"), default=["path", "list", "status", "brief"])
    parser.add_argument("--control-revision", required=True)
    parser.add_argument("--candidate-revision", required=True)
    parser.add_argument("--parity-only", action="store_true")
    args = parser.parse_args()
    if args.rounds <= 0 or args.rounds % 6 or args.size <= 0:
        parser.error("rounds must be a positive multiple of six; size must be positive")
    environment = {key: value for key, value in os.environ.items() if not key.startswith(("CODEX", "CLAUDE", "C_SESSION", "C_AGENT", "C_MODEL", "C_EFFORT"))}
    environment.pop("CLICOLOR_FORCE", None)
    environment.update(LC_ALL="C", TZ="UTC", USER="benchmark-human", PYTHONHASHSEED="0", COLUMNS="100", LINES="30", GIT_CONFIG_NOSYSTEM="1")
    cpu = str(args.cpu)
    probes = {"aslr": probe(["setarch", platform.machine(), "-R", "true"]),
              "perf": probe(["perf", "stat", "-x,", "-e", ",".join(EVENTS), "--", "taskset", "-c", cpu, "true"])}
    prefix = ["taskset", "-c", cpu]
    if probes["aslr"]["available"]:
        prefix += ["setarch", platform.machine(), "-R"]
    receipt = {"control_revision": args.control_revision, "candidate_revision": args.candidate_revision,
               "control_sha256": hashlib.sha256(args.control.read_bytes()).hexdigest(),
               "candidate_sha256": hashlib.sha256(args.candidate.read_bytes()).hexdigest(),
               "candidate_source": source_state(args.candidate),
               "rustc": run(["rustc", "-V"]).stdout.decode().strip(), "profile": "release",
               "cpu": args.cpu, "probes": probes, "load_before": os.getloadavg(),
               "recorded_at_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ",time.gmtime()),
               "kernel": platform.release(), "terminal": {"columns": 100, "lines": 30},
               "policy": "plain --print, stdout pipe; pere/TUI not measured", "rows": [], "fixtures": []}
    with tempfile.TemporaryDirectory(prefix="cards-retained-bench-") as temporary:
        base = Path(temporary)
        retained = base / "candidate"
        shutil.copy2(args.candidate, retained)
        executables = {"control": args.control.resolve(), "candidate": retained, "null": args.control.resolve()}
        for case in args.cases:
            for size in (args.size, args.size * 2):
                for path_index, name in enumerate(("p", "project-medium", "project-with-longer-input-path")):
                    root = base / f"{case}-{size}" / name
                    corpus = fixture(root, size, case == "brief")
                    argv = commands(root, case)
                    receipt["fixtures"].append({"case": case, "size": size, "path": path_index, "corpus_sha256": corpus})
                    expected = None
                    for arm in ARMS:
                        warm = run(prefix + [str(executables[arm]), *argv], cwd=root, env=environment)
                        if expected is None:
                            expected = warm.stdout
                        elif warm.stdout != expected:
                            args.output.parent.mkdir(parents=True, exist_ok=True)
                            args.output.with_suffix(f".{case}-{size}-control.org").write_bytes(expected)
                            args.output.with_suffix(f".{case}-{size}-{arm}.org").write_bytes(warm.stdout)
                            raise RuntimeError(f"output parity failure: {case}, N={size}, arm={arm}")
                    if args.parity_only:
                        continue
                    for round_index in range(args.rounds):
                        for arm in ORDERS[round_index % 6]:
                            command = prefix + [str(executables[arm]), *argv]
                            if probes["perf"]["available"]:
                                command = ["perf", "stat", "-x,", "-e", ",".join(EVENTS), "--", *command]
                            load = os.getloadavg()
                            started = time.perf_counter_ns()
                            result = run(command, cwd=root, env=environment)
                            elapsed = time.perf_counter_ns() - started
                            if result.stdout != expected:
                                raise RuntimeError(f"output changed during measurement: {case}/{arm}")
                            row = {"case": case, "size": size, "path": path_index, "round": round_index,
                                   "arm": arm, "command": command, "wall_ns": elapsed, "load": load,
                                   "output_bytes": len(result.stdout), "output_sha256": hashlib.sha256(result.stdout).hexdigest(),
                                   "counters": counters(result.stderr) if probes["perf"]["available"] else {}}
                            receipt["rows"].append(row)
                        print(f"{case} N={size} path={path_index} round={round_index + 1}/{args.rounds}", flush=True)
    receipt["load_after"] = os.getloadavg()
    receipt["summary"], receipt["scaling"] = summarize(receipt["rows"]) if receipt["rows"] else ([], [])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(receipt, indent=2) + "\n")


if __name__ == "__main__":
    main()
