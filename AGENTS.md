# Rocx — Agent Development Instructions

## 1. Project overview

Rocx is a cross-platform document editor and document processing
workspace written in Rust.

The workspace includes the desktop application, Android integration,
CLI, installer, sandbox worker, shared libraries and development tools.

Use the Rust edition and minimum supported Rust version defined in
the root Cargo.toml.

Read the relevant existing implementation, tests and documentation
before making changes.

## 2. Engineering principles

- Prioritize user experience, correctness, document fidelity,
  compatibility, responsiveness and resource efficiency.
- Implement complete, working solutions from start to finish.
- Identify and address the underlying cause of problems.
- Prefer the simplest implementation that satisfies the requirements.
- Reuse existing functionality before introducing new abstractions.
- Avoid duplicated logic, unnecessary dependencies and unrelated
  refactoring.
- Remove obsolete code introduced or superseded by your changes.
- Do not leave placeholder implementations, disconnected functionality
  or unfinished user-facing features.
- Preserve existing behavior unless a change is intentional.
- Never silently discard user content to simplify implementation.

## 3. Workspace architecture

Respect the existing crate responsibilities and dependency layers.

- Keep document processing independent of platform-specific UI code.
- Place reusable business logic in the appropriate shared crate.
- Keep application-specific behavior in the application layer.
- Keep platform-specific implementations isolated.
- Preserve existing public APIs where practical.
- Avoid circular dependencies and unnecessary cross-crate coupling.
- Review new dependencies for necessity, maintenance, licensing,
  security and platform compatibility.

When changing crate dependencies or architectural boundaries, run:

    cargo xtask layers

The architecture check must pass.

## 4. Code organization and maintainability

Follow existing Rust conventions and repository organization.

- Prefer small, focused functions and modules.
- Use descriptive names and explicit error handling.
- Avoid unnecessary cloning, allocations and intermediate collections.
- Avoid panic-producing operations on external or user-controlled input.
- Never place arithmetic, indexing, or fallible expressions inside eager
  combinators (`bool::then_some`, `Option::unwrap_or`, `Result::unwrap_or`);
  use `checked_sub`/`saturating_sub`, `bool::then(|| ...)`, `unwrap_or_else`,
  or `.get(...)` instead.
- Before finishing changes involving unsigned arithmetic or slice indexing,
  audit modified files for `.then_some(`, raw `- 1`, and direct `[idx]`
  accesses.
- Document public APIs and non-obvious implementation decisions.
- Keep comments focused on reasoning, constraints and invariants.
- Preserve public imports through re-exports when extracting modules.

Follow the module conventions documented in README.md.

- Place unit tests for feature.rs in feature/tests.rs.
- Place larger test suites under feature/tests/.
- Place integration tests in the crate's tests/ directory.
- Keep large static tables and generated data separate from logic.

Review module entry points exceeding 300 lines and other source files
exceeding 1,000 lines. These are advisory thresholds.

Use the existing source-size analysis tool when appropriate:

    cargo xtask source-size

Avoid unrelated formatting changes.

## 5. Testing and verification

Every change must include appropriate verification.

- Add unit tests for new behavior.
- Add regression tests for bug fixes.
- Reproduce reported defects before fixing them whenever practical.
- Cover normal behavior, lower/upper boundaries (`0`, empty, `1`-item or
  `1`-page inputs, and max caps), invalid input, and failure paths—do not
  rely solely on multi-item happy-path fixtures.
- Exercise new or modified dialogs against a **debug** build (where
  `overflow-checks` and `debug_assertions` remain active) so integer
  underflows are caught instead of masked by release wrapping.
- When fixing a systemic defect class (such as arithmetic underflow,
  duplicate/lowercase menu labels, or broken help routes), add an automated
  regression invariant test so it cannot recur.
- Target at least 75% line coverage for new and substantially modified
  implementation code.
- Report measured coverage when coverage tooling is available.
- Never claim coverage that has not been measured.
- Keep tests deterministic and independent of execution order.
- Avoid introducing unnecessary dependencies on locally installed
  software, fonts or external services.

Run tests for all affected crates:

    cargo test --locked -p <crate>

Run applicable integration tests and Clippy:

    cargo clippy --locked -p <crate> --all-targets --no-deps

For changes affecting shared behavior, multiple subsystems or public
interfaces, run the workspace test suite:

    cargo test --workspace --locked

Check formatting of modified Rust code.

Do not weaken assertions, remove meaningful tests, modify expected
results or increase tolerances solely to obtain passing tests.

Investigate failures and distinguish pre-existing failures from
regressions introduced by the current change.

All applicable tests must pass before declaring work complete.
Report any checks that could not be completed and explain why.

## 6. Document fidelity and compatibility

Document fidelity is a core product requirement.

Preserve applicable document features, including:

- Text content, Unicode characters and reading order.
- Paragraph and character formatting.
- Styles, numbering, lists and indentation.
- Tables, merged cells, borders and shading.
- Images, drawings, shapes and embedded objects.
- Headers, footers, footnotes and endnotes.
- Sections, columns, page dimensions and pagination.
- Hyperlinks, bookmarks, fields and references.
- Comments, tracked changes and document metadata.
- Right-to-left, bidirectional and complex-script text.
- Unknown or unsupported content where preservation is possible.

When changing import, export, storage, layout, painting or rendering:

1. Establish a baseline using representative documents.
2. Reproduce the reported issue.
3. Add a focused regression test.
4. Implement the underlying fix.
5. Verify the affected documents.
6. Run broader regression testing appropriate to the change.
7. Compare individual outcomes against the baseline.

Distinguish between successful import, text preservation, semantic
fidelity, visual fidelity and external application compatibility.

Never treat a successful round-trip test as proof of visual fidelity.

Do not implement document-specific workarounds based on filenames,
fixture identifiers or known document contents.

Do not change fidelity thresholds, exclude failing documents or
reclassify failures without a documented technical justification.

Report unsupported, encrypted and skipped documents separately.

## 7. Fidelity test data and tooling

External test data is maintained in the sibling rocx-data repository.

Default corpus location:

    ../rocx-data/test-corpus

Use ROCX_CORPUS_DIR when the default relative path is unavailable,
including when working from an isolated Git worktree.

Do not modify, delete or overwrite original corpus documents.

Do not commit external corpus documents, generated conversions,
temporary reports or diagnostic artifacts to the source repository.

Use small, deterministic synthetic regression fixtures where practical.

Run the PDF round-trip corpus test with:

    cargo test --release --locked -p rocx-io --test corpus_roundtrip corpus_pdf_files_survive_round_trip -- --ignored --nocapture

Run the complete codec round-trip corpus with:

    cargo test --release --locked -p rocx-io --test corpus_roundtrip -- --ignored --nocapture

Use the external-oracle fidelity harness for applicable document
formats and visual comparisons:

    cargo run --release --locked -p xtask -- fidelity

Consult docs/fidelity-testing.md and docs/fidelity-telemetry.md for
available options, reference engines and reporting.

Use focused corpus selections during development and broader runs
before completing significant conversion changes.

Preserve baseline reports before rerunning tests that overwrite them.

## 8. Performance and resource management

Rocx must remain responsive when processing large or complex documents.

- Avoid unnecessary full-document processing.
- Prefer incremental updates when supported by the architecture.
- Avoid repeated parsing, layout, rendering and resource decoding.
- Avoid unnecessary copies of document data, images and font data.
- Avoid unbounded caches and allocations.
- Avoid blocking the UI thread with expensive operations.
- Respect cancellation throughout long-running operations.
- Bound recursion, iteration and resource consumption.
- Prefer predictable algorithms for user-controlled input.

For performance-sensitive changes, compare representative workloads
before and after the change.

Measure execution time and peak memory where practical.

Investigate significant performance or memory regressions.
Document any intentional trade-offs.

Use release builds for meaningful performance measurements.

## 9. Document safety and data integrity

Treat imported documents, archives, embedded resources and external
content as untrusted input.

- Respect existing resource limits and sandbox boundaries.
- Preserve protections against excessive memory consumption,
  decompression, recursion and processing time.
- Validate external sizes, offsets, dimensions and object references.
- Use checked arithmetic where overflow is possible.
- Handle malformed and truncated documents gracefully.
- Return meaningful errors and warnings.
- Preserve existing recovery and atomic-save behavior.
- Avoid exposing document contents in logs or diagnostics.
- Never overwrite an original document during testing.

Do not bypass resource limits or disable safety checks to make a
document open successfully.

Changes to resource limits require technical justification,
regression tests and updates to docs/document-limits.md.

## 10. User interface and user experience

Follow existing Rocx visual conventions and interaction patterns.

- Maintain consistent spacing, typography, alignment and sizing.
- Account for scrollbar dimensions when calculating canvas and
  content sizes.
- Ensure scrollbars never obscure interactive controls or content.
- Keep list and panel borders stationary while contents scroll.
- Ensure labels accommodate typography ascenders and descenders.
- Match the height of buttons placed beside edit fields to the edit field's height (beside `input_control*` dialog/pane edit fields, construct adjacent buttons with `input_adjacent_button` / `dialog_input_height()`).
- Prevent clipped text, overlapping controls and inaccessible actions.
- Support keyboard navigation and visible focus indicators.
- Preserve accessibility and existing keyboard shortcuts.
- Verify light and dark themes where applicable.
- Verify minimum supported window sizes and resized layouts.
- Check relevant layouts at 100%, 150% and 200% display scaling.
- Consider touch interaction for Android and other touch interfaces.

Visually inspect significant UI changes in the running application
when the environment permits.

## 11. Localization

All user-facing interface text must use the existing localization
infrastructure.

- Do not introduce hardcoded English UI strings.
- Use the English catalogs as the source of message keys.
- Maintain all supported locale catalogs.
- Preserve placeholders, plural forms and keyboard shortcuts.
- Preserve locale identifiers and serialized variant names.
- Keep sibling top-level menus, Ribbon tabs, and intra-tab Ribbon groups
  uniquely named per locale, and start them with an uppercase letter in
  bicameral scripts (enforced by `rocx-i18n` unit tests).
- Consider translated text expansion and right-to-left layouts.
- Keep interface language separate from document proofing language.

For localization changes, run:

    cargo xtask i18n check
    cargo xtask i18n coverage
    cargo test --locked -p rocx-i18n

Synchronize Android localization resources when applicable.

Consult docs/localization.md, docs/english-messages.md and
docs/locale-layout-review.md.

## 12. Cross-platform compatibility

Consider Windows, Linux, macOS and Android when changing shared code.

- Use platform-independent filesystem and path APIs.
- Avoid hardcoded machine-specific paths.
- Isolate operating-system-specific code.
- Preserve platform-specific packaging and installation behavior.
- Avoid relying on locally installed fonts or applications for
  deterministic tests.
- Consider feature flags and Community and Pro configurations.
- Verify affected platform builds where available.

Clearly identify platforms and configurations that could not be tested.

## 13. Public APIs and persistent data

Preserve backward compatibility for existing:

- Public APIs and externally consumed contracts.
- Serialized data structures and document representations.
- User settings and application preferences.
- Recovery files and document history.
- CLI commands, arguments and machine-readable output.
- Inter-process communication and sandbox protocols.
- Android integration and foreign function interfaces.

When changing persistent data formats, provide compatible defaults
or an explicit migration strategy.

Add regression tests for loading previously supported data.

## 14. Documentation and companion repositories

New and changed features must include corresponding documentation
and help-site updates.

Update applicable files in the Rocx repository and the sibling
Rocx-sites repository.

The sibling repository contains:

    ../Rocx-sites/help
    ../Rocx-sites/free
    ../Rocx-sites/pro

Read the companion repository's own agent instructions before
modifying it.

Keep user-facing documentation focused on user capabilities,
workflows and expected behavior.

Update technical documentation when changing architecture, resource
limits, configuration, commands or testing procedures.

Avoid duplicating technical specifications across multiple files.
Link to the authoritative documentation.

Do not use MIT as part of the product name, specification or
documentation except when referring to the license type.

## 15. Versioning and releases

The workspace version is defined once in the root Cargo.toml under
[workspace.package].

All workspace member crates must inherit the version using:

    version.workspace = true

Keep apps/rocx/assets/macos/Info.plist aligned on releases.

Preserve release workflow validation, platform version requirements
and packaging compatibility.

Do not change product versions as part of unrelated development work.

## 16. Git and repository hygiene

- Inspect the current branch and working tree before making changes.
- Respect existing user modifications.
- Keep changes focused on the requested task.
- Avoid unrelated formatting changes and dependency updates.
- Do not discard existing changes.
- Do not commit generated build artifacts or external test data.
- Avoid modifying sibling repositories unless required by the task.
- Review the final diff before committing.

Use descriptive branch names with one of these prefixes:

    feature/
    bugfix/
    patch/

Do not prefix branches with AI assistant or language model names.

Examples:

    feature/add-new-document-format
    bugfix/pdf-reading-order
    patch/windows-installer-version

Commit and push changes only when authorized by the user.

## 17. Definition of done

Before declaring a task complete, verify that:

- The requested functionality is implemented end to end.
- The underlying issue has been addressed.
- Relevant edge cases have been considered.
- Appropriate regression tests have been added.
- Applicable tests and architectural checks pass.
- Existing functionality has been preserved.
- Performance and resource implications have been considered.
- Relevant documentation has been updated.
- Temporary diagnostic changes have been removed.
- The final diff contains only intended changes.

The completion report must summarize:

- What changed and why.
- What was tested.
- Test results and any regressions.
- Remaining limitations or unsupported scenarios.
- Checks that could not be performed.

Do not claim successful verification for work that was not tested.
