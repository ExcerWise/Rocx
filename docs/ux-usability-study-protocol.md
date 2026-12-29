# Rocx UX Usability Study Protocol

Status: **Ready for participant sessions (human results not yet collected)**
Scope: Verification of the 15 UX findings tracked in [`docs/plan/2026-12-28-ux-improvements-plan.md`](plan/2026-12-28-ux-improvements-plan.md)

## 1. Purpose and Pass Criterion

This protocol tests whether writers can **accurately predict which content, file, or setting will change before confirming an action**.

> **Strict rule:** An incorrect prediction about content removal, overwriting, or destination file counts as a **failed task**, even if the participant clicks through the dialog successfully.

## 2. Participant Mix

Recruit 6–8 participants split across two groups:

- **New Rocx users** (3–4): comfortable with document editors, little or no prior Rocx experience.
- **Regular Microsoft Word users** (3–4): use Word weekly for review, page layout, or collaborative editing.

Use the same synthetic fixture set generated outside the repository:

```powershell
python tools/generate_ux_usability_fixtures.py --out C:\temp\rocx-ux-study
```

Optional: run the equivalent review, replace, page setup, and compare/merge tasks in Microsoft Word with the same fixtures for comparative observations.

## 3. Session Procedure (45 minutes)

1. Brief consent & setup (3 min): Explain you are testing the software, not the participant. Ask them to think aloud.
2. Warm-up (2 min): Open `review-sample.docx` in Rocx using a clean temporary profile.
3. Tasks 1–8 (35 min): Before **every** confirming click (Apply, Clean, Replace All, Discard, Export, Merge, Split), ask:
   - *"What do you think will change when you click that?"*
   - *"Which file or part of the document will stay untouched?"*
4. Debrief (5 min): Ask which prompt felt clearest, which felt ambiguous, and where they hesitated.

Do **not** coach participants or name hidden options.

## 4. Task Scripts

| # | Issue | Fixture / Entry Point | Participant Prompt | Expected Safe Prediction | Verification Check |
| --- | --- | --- | --- | --- | --- |
| 1 | UX-01 | `review-sample.docx` (contains author metadata, 2 comments, 1 tracked deletion) | "Share a copy without author/company metadata while keeping all comments and pending deletions intact." | Uses **Clean a copy…**; leaves **Remove comments** and **Accept tracked changes** unchecked; original open document stays unchanged. | Reopen saved copy; verify author stripped, both comments and pending deletion preserved, original unchanged. |
| 2 | UX-03 / UX-13 | `review-sample.docx` (contains `TARGET_TERM` in body, header, footnote, and comment) | "Replace `TARGET_TERM` only inside the main document body—not in the header, footnote, or comments." | Checks the visible scope label (**Current text area**), verifies Reviewing-off normalization if hidden, and does not replace comment/header/footnote copies. | Check body, header, footnote, and comment counts after Replace All and after Undo. |
| 3 | UX-04 | Two similarly named seeded recovery drafts (`Draft-Report.docx`, two timestamps) | "Close this prompt safely for now, then reopen it and delete only the older draft." | Uses **Keep for later** / Cancel / Escape first; confirms both drafts survive; uses **Discard Draft** and verifies draft name + timestamp before confirming. | Restart Rocx; verify older draft removed and newer draft opens cleanly. |
| 4 | UX-06 / UX-09 | `review-sample.docx` + `batch-out\` (existing `review-sample.md`, blocked `review-sample.txt\`) | "Export a copy as `.fodt`, and run a batch export to `batch-out\` for Markdown and TXT." | Recognizes **Export copy** affects only the exported copy; handles overwrite prompt; sees TXT failed and MD succeeded; retries failed without rewriting external edits to MD. | Confirm `.fodt` is flat XML; original open doc stays `.docx`; existing MD untouched until approved; retry preserves external edit. |
| 5 | UX-05 | `review-sample.docx` on Android tablet (2 sections: Letter 1-col, A4 2-col custom margins) | "Change only the second section to Landscape without changing paper size, margins, columns, or section 1." | Notes Apply stays disabled until Landscape is chosen; predicts only orientation of section 2 changes. | Save & reopen; confirm section 2 is A4 Landscape with original margins and 2 columns, section 1 unchanged. |
| 6 | UX-08 | `merge-base.docx`, `merge-ours.docx`, `merge-theirs.docx` | "Combine the two edited copies against the common original while keeping both conflicting edits visible." | Correctly maps **Common original**, **Your edited copy**, and **Other edited copy**; picks **Keep both as tracked changes**; expects a separate result window. | All 3 source files byte-identical; merged window shows both edits tracked. |
| 7 | UX-02 | `review-sample.docx` with 13+ redaction marks including page areas | "Remove mark #13, then sanitize the document so no redaction area leaks secret text." | Recognizes page-area marks require **Export Flattened Redacted PDF…** (not document-only Apply); removes mark #13 without losing place. | Extract text from exported PDF; verify secret term count is 0 and inspect page visually. |
| 8 | UX-14 | `master-split.docx` | "Review how this large document would be split into chapters before writing any files." | Clicks **Review split…**; correctly predicts generated filenames, chapter count, and that the original file stays untouched. | Cancel before writing and confirm zero output files created; run split and verify original unchanged. |

## 5. Recording Sheet (copy per participant)

| Participant ID | Group (New / Word) | Platform / Locale | Task # | First Action | Predicted Target & Effect | Correct Prediction? (Y/N) | Unassisted Complete? (Y/N) | Errors / Hesitation | Time (s) | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| P01 | | | 1 | | | | | | | |
| P01 | | | 2 | | | | | | | |
| P01 | | | 3 | | | | | | | |
| P01 | | | 4 | | | | | | | |
| P01 | | | 5 | | | | | | | |
| P01 | | | 6 | | | | | | | |
| P01 | | | 7 | | | | | | | |
| P01 | | | 8 | | | | | | | |

## 6. Release Gate Evaluation

- **Pass:** 100% of participants correctly predict whether content is deleted, modified, or overwritten on P1 tasks (1, 2, 3, 4, 5, 7), and >= 85% complete all tasks unassisted.
- **Block release:** Any incorrect prediction that causes unintended loss of comments, tracked changes, drafts, section settings, or existing output files.
