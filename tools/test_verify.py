"""Regression tests for the verification entry point and persistent reports."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import fidelity_history as h
import verify


class HistoryTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.folder = self.root / "history"
        self.pdf = self.root / "sample.pdf"
        self.pdf.write_bytes(b"fixture")
        self.report = self.root / "pdf.tsv"
        self.header = "outcome\tmillis\tpath\tdetail\n"
        self.line = f"survived\t200\t{self.pdf}\tSECRET\n"
        self.report.write_text(self.header + self.line, encoding="utf-8")

    def save(self, stamp, approve=False, complete=True):
        return h.save([self.report], self.root, self.folder, stamp, complete, approve)

    def test_persistent_comparison_and_approval(self):
        self.assertTrue(self.save("one", True))
        first = (self.folder / "one.json").read_text()
        self.assertNotIn("SECRET", first)
        self.assertNotIn(self.root.name, first)
        with self.assertRaises(FileExistsError):
            self.save("one")
        self.report.write_text(self.header + self.line.replace("survived", "changed"),
                               encoding="utf-8")
        self.assertFalse(self.save("two", complete=False))
        self.assertEqual((self.folder / "approved.txt").read_text().strip(), "one.json")
        self.assertEqual((self.folder / "one.json").read_text(), first)
        with self.assertRaises(ValueError):
            self.save("three", approve=True, complete=False)
        self.pdf.write_bytes(b"new")
        self.assertFalse(self.save("four"))
        self.assertIn("input_changed", json.loads(
            (self.folder / "four.json").read_text())["comparison"])

    def test_reject_empty_malformed_duplicate_and_outside(self):
        for body in ["", "invalid", self.header, self.header + 2*self.line,
                     self.header + self.line.replace(str(self.pdf), str(self.root.parent / "other"))]:
            self.report.write_text(body, encoding="utf-8")
            with self.assertRaises(ValueError):
                self.save("invalid")

    def test_oracle_metrics(self):
        report = self.root / "report.tsv"
        report.write_text("fixture\tengine\tmode\tstatus\tduration_ms\tmin_ssim\tpages_base\treason\n"
                          "sample.pdf\tword\tparity\tpass\t50\t0.99\t2\tSECRET\n")
        cases = h.read_cases([report], self.root)
        row = next(iter(cases.values()))
        self.assertEqual(row["min_ssim"], 0.99)
        self.assertEqual(row["pages_base"], 2)
        self.assertNotIn("reason", row)
        new = {k: dict(v, min_ssim=0.9, duration_ms=150) for k, v in cases.items()}
        self.assertEqual(set(h.compare(cases, new)), {"performance", "metric_changes", "passed"})

    def test_outcomes(self):
        def cases(status):
            return {"a": dict(sha256="a", status=status)} if status else {}
        for old, new, result in [
            ("changed", "survived", "fixed"), ("changed", "changed", "unchanged_failure"),
            ("changed", "panicked", "changed_failure"), ("pass", "fail", "regressed"),
            ("pass", "skipped", "newly_skipped"), ("skipped", "pass", "now_tested"),
            ("encrypted-skipped", "encrypted-skipped", "skipped"),
            (None, "pass", "added"), ("pass", None, "missing")]:
            self.assertEqual(h.compare(cases(old), cases(new)), {result: ["a"]})


class VerifyTests(unittest.TestCase):
    @patch.object(verify, "check_eager_then_some")
    @patch.object(verify, "formatted")
    @patch.object(verify, "run")
    @patch.object(verify, "fidelity", return_value=0)
    def test_modes(self, fidelity, run, formatted, check_then_some):
        for mode, command in [([], "clippy"), (["--quick"], "layers"),
                              (["--full"], "deny"), (["--coverage"], "llvm-cov"),
                              (["--release"], "build")]:
            run.reset_mock()
            check_then_some.reset_mock()
            self.assertEqual(verify.main(mode), 0)
            self.assertTrue(any(command in c.args for c in run.call_args_list))
            if mode in ([], ["--quick"]):
                check_then_some.assert_called_once()
        fidelity.assert_called_once()
        with patch("sys.stderr"), self.assertRaises(SystemExit):
            verify.main(["--approve"])

    @patch.object(verify, "check_eager_then_some")
    @patch.object(verify, "formatted")
    @patch.object(verify, "run")
    def test_worker_built_before_workspace_and_coverage_tests(self, run, formatted, check_then_some):
        self.assertEqual(verify.main([]), 0)
        commands = [c.args for c in run.call_args_list]
        self.assertLess(commands.index(("cargo", "build", "--locked", "-p", "rocx-sandbox-worker")),
                        commands.index(("cargo", "test", "--locked", "--workspace", "--no-fail-fast")))
        run.reset_mock()
        self.assertEqual(verify.main(["--coverage"]), 0)
        clean, build, coverage = run.call_args_list
        self.assertEqual(clean.args, ("cargo", "llvm-cov", "clean", "--workspace"))
        target = coverage.kwargs["env"]["CARGO_LLVM_COV_TARGET_DIR"]
        self.assertEqual(clean.kwargs["env"]["CARGO_LLVM_COV_TARGET_DIR"], target)
        self.assertEqual(build.args, ("cargo", "build", "--locked", "--target-dir",
                                      Path(target), "-p", "rocx-sandbox-worker"))
        self.assertIn("--no-clean", coverage.args)
        self.assertIn("--exclude", coverage.args)
        self.assertIn("rocx-sandbox-worker", coverage.args)

    def test_import_and_oracle_dispatch(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(verify, "ROOT", Path(tmp)), \
                patch.dict(os.environ, ROCX_CORPUS_DIR=tmp, ROCX_BASELINE_DIR=tmp,
                           ROCX_CORPUS_LIMIT="", ROCX_CORPUS_FILTER=""), \
                patch.object(h, "save", return_value=True) as save, \
                patch.object(verify.subprocess, "run") as process:
            process.return_value.returncode = 0
            self.assertEqual(verify.main(["--fidelity", "--format", "pdf"]), 0)
            self.assertIn("corpus_pdf_files_survive_round_trip", process.call_args.args[0])
            self.assertEqual(verify.main(["--fidelity", "--oracle", "--modes", "parity"]), 0)
            self.assertIn("--output", process.call_args.args[0])
            self.assertEqual(verify.main(["--fidelity", "--format", "pdf", "--revision", "HEAD",
                                          "--import-report", "pdf.tsv"]), 0)
            self.assertEqual(save.call_args.args[2], Path(tmp) / "pdf")
            with self.assertRaises(ValueError):
                verify.main(["--fidelity", "--format", "pdf", "--revision", "HEAD",
                             "--import-report", "docx.tsv"])
            with self.assertRaises(ValueError):
                verify.main(["--fidelity", "--oracle", "--limit", "3"])
            process.return_value.returncode = 101
            self.assertEqual(verify.main(["--fidelity"]), 101)

    def test_format_changed_lines(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(verify.subprocess, "run") as run:
            source = Path(tmp) / "file.rs"
            source.write_text("fn old(){}\nfn new() {}\n")
            run.return_value.stdout = b"fn old(){}\n"
            def mock_output(cmd, **kwargs):
                if cmd[0] == "rustfmt":
                    return b"fn old() {}\nfn new() {}\n"
                return str(source).encode() if cmd[1] == "diff" else b""
            with patch.object(verify.subprocess, "check_output", side_effect=mock_output):
                verify.formatted("HEAD")
                source.write_text("fn old(){}\nfn new(){}\n")
                with self.assertRaises(ValueError):
                    verify.formatted("HEAD")

    def test_eager_then_some_guard(self):
        flagged = [
            "let _ = (page > 0).then_some(page - 1);",
            "let _ = (1..=12).contains(&m).then_some((m - 1) as u8);",
            "let _ = (lvl < 9).then_some(lvl + 1);",
            "let _ = ok.then_some(a * 2);",
            "let _ = ok.then_some(raw / total);",
            "let _ = ok.then_some(x % n);",
            "let _ = ok.then_some(xs[i]);",
            "let _ = ok.then_some(&input[prefix.len()..]);",
            "let _ = ok.then_some(get()[0]);",
            "let _ = ok.then_some(\n    a\n    - 1\n);",
        ]
        for snippet in flagged:
            self.assertEqual(verify.find_eager_then_some_hazards(snippet), [1], snippet)

        allowed = [
            "let _ = ok.then_some(0);",
            "let _ = ok.then_some(flag);",
            "let _ = ok.then_some(*tab_id);",
            "let _ = ok.then_some(&mut *ptr);",
            "let _ = ok.then_some(p as *const u8);",
            "let _ = ok.then_some(-1);",
            "let _ = ok.then_some([l.clamp(-1.0, 0.99), r.clamp(-1.0, 0.99)]);",
            "let _ = ok.then_some(vec![1, 2]);",
            "let _ = ok.then_some(1e-9);",
            "let _ = ok.then_some((-desc).max(0.0));",
            "let _ = ok.then_some(|x: u32| -> u32 { x });",
            "let _ = ok.then(|| page - 1);",
            "let _ = ok.then(|| xs[i]);",
            "// let _ = ok.then_some(a - 1);",
            "/* let _ = ok.then_some(a - 1); */",
            'let _ = ".then_some(a - 1)";',
            'let _ = r#".then_some(a - 1)"#;',
            'let _ = cr#".then_some(a - 1)"#;',
            "let _ = (ch == '\\'').then_some(0);",
        ]
        for snippet in allowed:
            self.assertEqual(verify.find_eager_then_some_hazards(snippet), [], snippet)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            clean_file = root / "apps" / "ok.rs"
            clean_file.parent.mkdir(parents=True)
            clean_file.write_text("fn f(ok: bool, x: usize) -> Option<usize> { ok.then(|| x - 1) }\n",
                                  encoding="utf-8")
            verify.check_eager_then_some(root)

            bad_file = root / "crates" / "bad.rs"
            bad_file.parent.mkdir(parents=True)
            bad_file.write_text("fn f(ok: bool, x: usize) -> Option<usize> {\n    ok.then_some(x - 1)\n}\n",
                                encoding="utf-8")
            with self.assertRaisesRegex(ValueError, r"crates/bad\.rs:2"):
                verify.check_eager_then_some(root)

    def test_filtered_run_rejected(self):
        with patch.dict(os.environ, ROCX_CORPUS_LIMIT="1", ROCX_CORPUS_DIR="."):
            with self.assertRaises(ValueError):
                verify.main(["--fidelity"])


if __name__ == "__main__":
    unittest.main(buffer=True)
