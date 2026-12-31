"""Shared local and CI checks. Run with cargo xtask verify --help."""
import argparse
import difflib
import os
from pathlib import Path
import re
import subprocess
import sys

sys.dont_write_bytecode = True
import fidelity_history as history

ROOT = Path(__file__).resolve().parents[1]
XTASK = [os.environ["ROCX_XTASK_EXE"]] if "ROCX_XTASK_EXE" in os.environ else ["cargo", "xtask"]
FORMATS = ("all", "pdf", "docx", "dotx", "odt", "markdown", "rtf", "plain_text", "html", "epub")
_THEN_SOME_CALL = re.compile(r"\.then_some\s*\(")
_SCI_LITERAL = re.compile(r"\b\d+(?:\.\d+)?[eE][+-]\d+\b")
_THEN_SOME_HAZARD = re.compile(r"(?<=[A-Za-z0-9_)\]}])\s*(\[|[+*/%]|-(?!>))")
_UNARY_PREFIX_KW = re.compile(r"(?:^|[^A-Za-z0-9_])(?:as|break|if|in|match|mut|return|while)\s*$")


def run(*cmd, **kwargs):
    print("+", *cmd, flush=True)
    return subprocess.run(cmd, check=True, **kwargs)


def formatted(base):
    """Check rustfmt edits intersecting new lines, including previously untracked files."""
    def git(*args):
        return subprocess.check_output(["git", *args]).decode().split("\0")
    files = set(git("diff", "--name-only", "--diff-filter=ACMRT", "--no-renames", "-z",
                    base, "--", "*.rs") + git("ls-files", "--others", "--exclude-standard",
                                               "-z", "--", "*.rs"))
    failures = []
    for name in sorted(files - {""}):
        old = subprocess.run(["git", "show", f"{base}:{name}"], stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL).stdout.decode().splitlines()
        text = Path(name).read_text(encoding="utf-8")
        lines = text.splitlines()
        pretty = subprocess.check_output(["rustfmt", "--edition", "2024", "--config",
                                          "skip_children=true"], input=text.encode()).decode()
        touched = set()
        for op, _, _, start, end in difflib.SequenceMatcher(None, old, lines, autojunk=False).get_opcodes():
            if op != "equal":
                touched.update(range(start, max(start + 1, end)))
        for op, start, end, _, _ in difflib.SequenceMatcher(None, lines, pretty.splitlines(),
                                                           autojunk=False).get_opcodes():
            if op != "equal" and touched.intersection(range(start, max(start + 1, end))):
                failures.append(f"{name}:{start+1}")
    if failures:
        raise ValueError("rustfmt differences on changed lines: " + ", ".join(failures))


def _strip_rust_comments_and_strings(src: str) -> str:
    """Replace Rust comments and string/char literals with spaces while preserving line layout."""
    out = []
    i, n = 0, len(src)
    while i < n:
        c = src[i]
        nxt = src[i + 1] if i + 1 < n else ""
        if c == "/" and nxt == "/":
            while i < n and src[i] != "\n":
                out.append(" ")
                i += 1
        elif c == "/" and nxt == "*":
            depth = 1
            out.extend((" ", " "))
            i += 2
            while i < n and depth > 0:
                if src[i] == "/" and i + 1 < n and src[i + 1] == "*":
                    depth += 1
                    out.extend((" ", " "))
                    i += 2
                elif src[i] == "*" and i + 1 < n and src[i + 1] == "/":
                    depth -= 1
                    out.extend((" ", " "))
                    i += 2
                else:
                    out.append("\n" if src[i] == "\n" else " ")
                    i += 1
        elif (
            (c == "r" or (c in ("b", "c") and nxt == "r"))
            and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_"))
        ):
            j = i + (2 if c in ("b", "c") else 1)
            hashes = 0
            while j < n and src[j] == "#":
                hashes += 1
                j += 1
            if j < n and src[j] == '"':
                out.extend([" "] * (j - i + 1))
                i = j + 1
                closing = '"' + "#" * hashes
                while i < n:
                    if src.startswith(closing, i):
                        out.extend([" "] * len(closing))
                        i += len(closing)
                        break
                    out.append("\n" if src[i] == "\n" else " ")
                    i += 1
            else:
                out.append(c)
                i += 1
        elif c == '"':
            out.append(" ")
            i += 1
            while i < n:
                if src[i] == "\\" and i + 1 < n:
                    out.append(" ")
                    out.append("\n" if src[i + 1] == "\n" else " ")
                    i += 2
                elif src[i] == '"':
                    out.append(" ")
                    i += 1
                    break
                else:
                    out.append("\n" if src[i] == "\n" else " ")
                    i += 1
        elif c == "'":
            if i + 2 < n and src[i + 1] == "\\" and src[i + 2] != "\n":
                j = i + 3
                while j < n and src[j] != "'" and src[j] != "\n":
                    j += 1
                if j < n and src[j] == "'":
                    out.extend([" "] * (j - i + 1))
                    i = j + 1
                    continue
            elif i + 2 < n and src[i + 2] == "'" and src[i + 1] != "\n":
                out.extend((" ", " ", " "))
                i += 3
                continue
            out.append(c)
            i += 1
        else:
            out.append(c)
            i += 1
    return "".join(out)


def _has_eager_then_some_hazard(arg: str) -> bool:
    """Return True when a `.then_some(...)` argument contains arithmetic or indexing."""
    sanitized = _SCI_LITERAL.sub("0", arg)
    for match in _THEN_SOME_HAZARD.finditer(sanitized):
        op = match.group(1)
        if op in ("-", "*") and _UNARY_PREFIX_KW.search(sanitized[:match.start()]):
            continue
        return True
    return False


def find_eager_then_some_hazards(text: str) -> list[int]:
    """Return 1-based line numbers of `.then_some(...)` calls with arithmetic or indexing."""
    clean = _strip_rust_comments_and_strings(text)
    lines = []
    for match in _THEN_SOME_CALL.finditer(clean):
        start = match.end()
        depth = 1
        i = start
        while i < len(clean) and depth > 0:
            if clean[i] == "(":
                depth += 1
            elif clean[i] == ")":
                depth -= 1
            i += 1
        if depth == 0 and _has_eager_then_some_hazard(clean[start:i - 1]):
            lines.append(text.count("\n", 0, match.start()) + 1)
    return lines


def check_eager_then_some(root: Path = ROOT) -> None:
    """Fail if any Rust file under apps/, crates/, or xtask/ uses eager `.then_some` hazards."""
    failures = []
    for sub in ("apps", "crates", "xtask"):
        base = root / sub
        if not base.is_dir():
            continue
        for path in sorted(base.rglob("*.rs")):
            if "target" in path.relative_to(root).parts:
                continue
            rel = path.relative_to(root).as_posix()
            text = path.read_text(encoding="utf-8")
            for line in find_eager_then_some_hazards(text):
                failures.append(f"{rel}:{line}")
    if failures:
        raise ValueError(
            "eager .then_some(...) with arithmetic or indexing "
            "(use .then(|| ...) or checked arithmetic): " + ", ".join(failures)
        )


def fidelity(args):
    corpus = Path(os.getenv("ROCX_CORPUS_DIR", ROOT.parent / "rocx-data/test-corpus")).resolve(strict=True)
    root = Path(os.getenv("ROCX_BASELINE_DIR", corpus.parent / "baselines"))
    stamp = history.timestamp()
    if args.import_report:
        reports = args.import_report
        oracle = reports[0].name == "report.tsv"
        if oracle and (len(reports) > 1 or args.format != "all"):
            raise ValueError("Import one report.tsv at a time without --format")
        suite = "oracle" if oracle else args.format
        if suite not in ("oracle", "all"):
            expected = "txt" if suite == "plain_text" else suite
            if len(reports) != 1 or reports[0].name != expected + ".tsv":
                raise ValueError(f"Expected {expected}.tsv for --format {suite}")
        elif suite == "all" and len(reports) == 1:
            raise ValueError("Select the codec with --format when importing one report")
        return int(not history.save(reports, corpus, root / suite, stamp, True,
                                    args.approve, args.engine_version, args.revision))
    output = ROOT / "target/verify" / stamp
    output.mkdir(parents=True)
    env = dict(os.environ, ROCX_CORPUS_DIR=str(corpus), ROCX_CORPUS_REPORT_DIR=str(output))
    if args.oracle is not None:
        suite = "oracle"
        cmd = [*XTASK, "fidelity",
               "--input", str(corpus), "--output", str(output), *args.oracle]
        if any(s.split("=")[0] in ("--input", "--output", "--limit", "--offset", "--filter", "--suite", "--update-baseline")
               for s in args.oracle):
            raise ValueError("Use ROCX_CORPUS_DIR and the existing oracle command for custom runs")
    else:
        if env.get("ROCX_CORPUS_LIMIT") or env.get("ROCX_CORPUS_FILTER"):
            raise ValueError("Clear ROCX_CORPUS_LIMIT and ROCX_CORPUS_FILTER for baseline runs")
        suite = args.format
        cmd = ["cargo", "test", "--release", "--locked", "-p", "rocx-io",
               "--test", "corpus_roundtrip"]
        if suite != "all":
            cmd.append(f"corpus_{suite}_files_survive_round_trip")
        cmd.extend(["--", "--ignored", "--nocapture"])
    print("Raw reports:", output)
    print("+", *cmd, flush=True)
    rc = subprocess.run(cmd, env=env).returncode
    reports = [output / "report.tsv"] if suite == "oracle" else output.glob("*.tsv")
    ok = history.save(reports, corpus, root / suite, stamp, rc == 0,
                      args.approve, args.engine_version)
    return rc or int(not ok)


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__, prog="cargo xtask verify")
    modes = parser.add_mutually_exclusive_group()
    for name, help_text in [
        ("quick", "architecture, changed-line formatting, localization, static guards and tooling tests"),
        ("full", "standard checks plus cargo-deny"),
        ("release", "full checks, workspace formatting, coverage, release builds and corpus"),
        ("coverage", "write workspace LCOV to target/coverage.lcov"),
        ("fidelity", "run the corpus and compare with its approved snapshot")]:
        modes.add_argument("--" + name, action="store_true", help=help_text)
    parser.add_argument("--base", default="HEAD", help="formatting comparison revision")
    parser.add_argument("--format", choices=FORMATS, default="all")
    parser.add_argument("--approve", action="store_true", help="promote successful fidelity run")
    parser.add_argument("--engine-version", help="reference engine version metadata")
    parser.add_argument("--import-report", type=Path, nargs="+", help="completed TSV reports")
    parser.add_argument("--revision", help="source revision used to produce imported reports")
    parser.add_argument("--oracle", nargs=argparse.REMAINDER, help="forward remaining oracle options")
    args = parser.parse_args(argv)
    if not args.fidelity and (args.approve or args.oracle is not None or args.format != "all"
                              or args.engine_version):
        parser.error("baseline options require --fidelity")
    if args.oracle is not None and args.format != "all":
        parser.error("--format selects codec tests only")
    if args.import_report or args.revision:
        if not (args.fidelity and args.import_report and args.revision) or args.oracle is not None:
            parser.error("use --fidelity --import-report PATH --revision COMMIT")
    if args.fidelity:
        return fidelity(args)
    if os.name == "nt" and not args.quick:
        # Cargo can relink binaries under test. Keep the launcher and any live
        # release oracle processes outside the workspace verification build.
        os.environ["CARGO_TARGET_DIR"] = str(ROOT / "target/verify-build")
    if not args.coverage:
        run(sys.executable, "-B", "tools/test_verify.py")
        run(*XTASK, "layers")
        run(*XTASK, "i18n", "check")
        check_eager_then_some()
        formatted(args.base)
        if args.quick:
            return 0
        run("cargo", "check", "--locked", "--workspace")
        run("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--no-deps")
        run("cargo", "build", "--locked", "-p", "rocx-sandbox-worker")
        run("cargo", "test", "--locked", "--workspace", "--no-fail-fast")
    if args.full or args.release:
        run("cargo", "deny", "check")
    if args.release:
        run("cargo", "fmt", "--all", "--", "--check")
        run("cargo", "build", "--release", "--locked", "--workspace")
    if args.coverage or args.release:
        (ROOT / "target").mkdir(exist_ok=True)
        # Keep the uninstrumented worker beside the test binaries across llvm-cov's
        # clean step; excluding rocx-sandbox-worker avoids overwriting it with an
        # instrumented binary whose profraw I/O trips Linux seccomp (SIGSYS).
        cov = ROOT / "target/llvm-cov-target"
        env = dict(os.environ, CARGO_LLVM_COV_TARGET_DIR=str(cov))
        run("cargo", "llvm-cov", "clean", "--workspace", env=env)
        run("cargo", "build", "--locked", "--target-dir", cov, "-p", "rocx-sandbox-worker")
        run("cargo", "llvm-cov", "--locked", "--workspace", "--exclude", "rocx-sandbox-worker",
            "--no-clean", "--lcov", "--output-path", "target/coverage.lcov", env=env)
    return fidelity(args) if args.release else 0


if __name__ == "__main__":
    os.chdir(ROOT)
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as err:
        sys.exit(f"verify failed: {err}")
