# Rocx

This is a rust language repository and project.
Create unit tests for every new piece of code, consider edge cases, cover at least 75% of the code with unit tests. All unit tests must pass.

Do not prefix new branches with copilot, codex, gemini, or other LLM specific names. Use feature, bugfix or patch instead. e.g. feature/add-new-document-format or bugfix/memory-issue-when-loading

Always keep the user experience as first priority. Performance and compatibility is most important for the user, the UI/UX must follow.

Dont take shortcuts, verify each piece of code if it is required or if it can be solved with less code. 
Dont leave functionality dangling, always make sure a feature is implemented from start to end and verified.

Do not use MIT as part of the product name or specification or documentation. Only in references to the License type.

New or changed features must update the documentation and the help sites in the ..\Rocx-sites repository.

Test data for fidelity testing lives now in ..\rocx-data

For UI elements that require or have scrollbars, make sure that the scrollbar is not overlaying/hiding elements, that the scrollbar size is accounted for in calculating canvas sizes. 

List containers, must not scroll their borders with the contents.

All text labels must be high enough to contain typography ascenders and descenders.

Workspace version is defined once in root Cargo.toml under [workspace.package]. All member crates must inherit it via version.workspace = true, and apps/rocx/assets/macos/Info.plist must stay aligned on releases.

