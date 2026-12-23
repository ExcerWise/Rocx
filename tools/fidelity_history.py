"""Versioned, content-addressed comparisons for Rocx's two TSV reporters."""
import csv
import hashlib
import json
import os
import subprocess
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path

PASS = {"identical", "survived", "pass"}
SKIP = {"encrypted-skipped", "skipped"}
METRICS = ("pages_base", "pages_rt", "size_match", "min_ssim", "worst_tile_ssim",
           "max_pixel_diff_pct", "min_text_sim", "zero_text_pages", "new_schema_errs",
           "semantic_diffs", "missing_parts", "max_x_shift_pt", "peak_memory_bytes")


def read_cases(reports, corpus):
    cases = {}
    hashes = {}
    for report in sorted(reports):
        oracle = report.name == "report.tsv"
        with report.open(encoding="utf-8", newline="") as stream:
            rows = csv.DictReader(stream, delimiter="\t", quoting=csv.QUOTE_NONE)
            required = ({"fixture", "engine", "mode", "status", "duration_ms"} if oracle
                        else {"path", "outcome", "millis", "detail"})
            if not required.issubset(rows.fieldnames or []):
                raise ValueError(f"Unknown report format: {report}")
            for row in rows:
                if None in row or None in row.values():
                    raise ValueError(f"Malformed row in {report}")
                source = Path(row["fixture" if oracle else "path"])
                if oracle and not source.is_absolute():
                    source = corpus / source
                source = source.resolve()
                name = source.relative_to(corpus.resolve()).as_posix()
                if source not in hashes:
                    with source.open("rb") as f:
                        hashes[source] = hashlib.file_digest(f, "sha256").hexdigest()
                engine = row.get("engine", "rocx")
                mode = row.get("mode", "roundtrip")
                key = json.dumps([name, engine, mode], ensure_ascii=False)
                if key in cases:
                    raise ValueError(f"Duplicate case {key}")
                status = row["status" if oracle else "outcome"]
                ms = int(row["duration_ms" if oracle else "millis"])
                if not status or ms < 0:
                    raise ValueError(f"Invalid outcome or duration for {name}")
                # Never persist extracted text, absolute paths or diagnostic excerpts.
                case = dict(file=name, format=source.suffix.lower().lstrip("."),
                            sha256=hashes[source], engine=engine, mode=mode,
                            status=status, duration_ms=ms)
                if status in SKIP:
                    reason = row.get("reason", status).lower()
                    case["skip_reason"] = next((tag for tag in (
                        "encrypted", "password", "unsupported", "unavailable", "timeout",
                        "missing", "limit") if tag in reason), "other")
                if status == "changed":
                    case["difference"] = "text" if case["format"] == "pdf" else "semantic"
                for field in METRICS:
                    if row.get(field) not in (None, "-", ""):
                        case[field] = json.loads(row[field])
                cases[key] = case
    if not cases:
        raise ValueError("No fidelity cases reported")
    return cases


def compare(before, after):
    changes = {}
    for key in sorted(before.keys() | after.keys()):
        old, new = before.get(key), after.get(key)
        if old is None:
            result = "added"
        elif new is None:
            result = "missing"
        elif old["sha256"] != new["sha256"]:
            result = "input_changed"
        else:
            a, b = old["status"], new["status"]
            if b in SKIP:
                result = "skipped" if a == b else "newly_skipped"
            elif b in PASS:
                result = "passed" if a in PASS else "fixed" if a not in SKIP else "now_tested"
            elif a in PASS or a in SKIP:
                result = "regressed"
            else:
                result = "unchanged_failure" if a == b else "changed_failure"
            for metric, minimum in (("duration_ms", 100), ("peak_memory_bytes", 1048576)):
                if metric in new and metric in old:
                    delta = new[metric] - old[metric]
                    if delta >= max(minimum, old[metric] * 0.25):
                        changes.setdefault("performance", []).append(
                            dict(case=key, metric=metric, before=old[metric], after=new[metric]))
            if new.get("engine") != "rocx":
                metrics = {m: [old.get(m), new.get(m)] for m in METRICS[:-1]
                           if old.get(m) != new.get(m)}
                if metrics:
                    changes.setdefault("metric_changes", []).append(dict(case=key, metrics=metrics))
        changes.setdefault(result, []).append(key)
    return changes


def save(reports, corpus, folder, run_id, complete, approve=False, engine_version=None, revision=None):
    cases = read_cases(reports, corpus)
    files = {c["file"]: c["sha256"] for c in cases.values()}
    digest = hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest()

    def git(*args):
        return subprocess.check_output(["git", *args], text=True).strip()

    complete = complete and all(c["status"] in PASS | SKIP for c in cases.values())
    snapshot = dict(schema=1, commit=git("rev-parse", "--verify", "--end-of-options", (revision or "HEAD") + "^{commit}"),
                    dirty=None if revision else bool(git("status", "--porcelain")), run=run_id,
                    corpus_sha256=digest, engine_version=engine_version,
                    complete=complete, counts=dict(Counter(c["status"] for c in cases.values())),
                    cases=cases)
    folder.mkdir(parents=True, exist_ok=True)
    pointer = folder / "approved.txt"
    previous = pointer.read_text().strip() if pointer.exists() else None
    if previous:
        if Path(previous).name != previous or not previous.endswith(".json"):
            raise ValueError("Invalid baseline pointer")
        baseline = json.loads((folder / previous).read_text(encoding="utf-8"))
        if baseline["schema"] != 1 or not baseline["complete"]:
            raise ValueError("Unsupported or incomplete baseline")
        snapshot["baseline"] = previous
        changes = compare(baseline["cases"], cases)
        snapshot["comparison"] = changes
        print("Comparison", {k: len(v) for k, v in changes.items()})
    else:
        changes = {}
        print("No approved baseline for", folder)
    path = folder / f"{run_id}.json"
    with path.open("x", encoding="utf-8") as out:
        json.dump(snapshot, out, sort_keys=True, indent=2, allow_nan=False)
    print("Snapshot", path, snapshot["counts"])
    if approve:
        if changes.get("missing") or changes.get("newly_skipped"):
            raise ValueError("Missing or newly skipped cases cannot replace an approved baseline")
        if not complete or not any(c["status"] in PASS for c in cases.values()):
            raise ValueError("Cannot approve incomplete or entirely skipped results")
        tmp = folder / f"{run_id}.tmp"
        tmp.write_text(path.name + "\n", encoding="utf-8")
        tmp.replace(pointer)
    return complete and (approve or not any(changes.get(k) for k in (
        "regressed", "missing", "newly_skipped", "input_changed")))


def timestamp():
    return datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S.%fZ")
