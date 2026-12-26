"""Shared local and CI checks. Run with cargo xtask verify --help."""
import argparse
import difflib
import os
from pathlib import Path
import subprocess
import sys

sys.dont_write_bytecode = True
import fidelity_history as history

ROOT = Path(__file__).resolve().parents[1]
XTASK = [os.environ["ROCX_XTASK_EXE"]] if "ROCX_XTASK_EXE" in os.environ else ["cargo", "xtask"]
FORMATS = ("all", "pdf", "docx", "dotx", "odt", "markdown", "rtf", "plain_text", "html", "epub")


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
        ("quick", "architecture, changed-line formatting, localization and tooling tests"),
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
