# Desktop locale layout measurements

Rocx rendered the start screen, its settings view and the editor Home ribbon using an isolated Windows profile. The measurements below use the native GPUI text shaper and layout bounds. A label counts as wider when its unwrapped width exceeds the available width by more than one logical pixel. Home ribbon widths use the whole group, so this check cannot detect collisions with icons inside a group. The ribbon scrolls horizontally.

Each scale includes nine start-screen navigation labels, the same nine labels in Settings and six Home groups per locale. The table counts labels wider than their bounds. Before counts use the original fixed-width navigation rail with the revised translations. After counts include all three views.

| Locale | Before 100% | Before 150% | Before 200% | After 100% | After 150% | After 200% |
|---|---:|---:|---:|---:|---:|---:|
| ar | 0 | 0 | 5 | 0 | 0 | 0 |
| bg | 0 | 3 | 5 | 0 | 0 | 0 |
| cs | 0 | 3 | 5 | 0 | 0 | 0 |
| da | 0 | 2 | 6 | 0 | 0 | 0 |
| de | 0 | 5 | 6 | 0 | 0 | 0 |
| el | 0 | 4 | 5 | 0 | 0 | 0 |
| en | 0 | 2 | 6 | 0 | 0 | 0 |
| es | 0 | 5 | 6 | 0 | 0 | 0 |
| et | 0 | 1 | 5 | 0 | 0 | 0 |
| fi | 0 | 1 | 5 | 0 | 0 | 0 |
| fr | 0 | 6 | 6 | 0 | 0 | 0 |
| ga | 0 | 2 | 5 | 0 | 0 | 0 |
| he | 0 | 0 | 6 | 0 | 0 | 0 |
| hi | 0 | 0 | 5 | 0 | 0 | 0 |
| hr | 0 | 3 | 5 | 0 | 0 | 0 |
| hu | 0 | 2 | 5 | 0 | 0 | 0 |
| id | 0 | 1 | 6 | 0 | 0 | 0 |
| it | 0 | 2 | 6 | 0 | 0 | 0 |
| ja | 0 | 1 | 5 | 0 | 0 | 0 |
| ko | 0 | 1 | 2 | 0 | 0 | 0 |
| lt | 0 | 5 | 5 | 0 | 0 | 0 |
| lv | 0 | 3 | 5 | 0 | 0 | 0 |
| mt | 0 | 2 | 5 | 0 | 0 | 0 |
| nl | 0 | 4 | 6 | 0 | 0 | 0 |
| pl | 0 | 4 | 6 | 0 | 0 | 0 |
| pt-BR | 0 | 5 | 6 | 0 | 0 | 0 |
| pt-PT | 0 | 3 | 5 | 0 | 0 | 0 |
| ro | 0 | 3 | 5 | 0 | 0 | 0 |
| ru | 0 | 6 | 6 | 0 | 0 | 0 |
| sk | 0 | 3 | 5 | 0 | 0 | 0 |
| sl | 0 | 2 | 5 | 0 | 0 | 0 |
| sv | 0 | 2 | 6 | 0 | 0 | 0 |
| tr | 0 | 0 | 4 | 0 | 0 | 0 |
| zh-CN | 0 | 0 | 2 | 0 | 0 | 0 |
| **Total** | 0 | 86 | 176 | 0 | 0 | 0 |

No adjacent measured navigation labels overlapped vertically and no adjacent Home groups overlapped horizontally. These are geometry checks for the tested desktop window, not a visual assessment of every control, dialog, theme, screen size or platform. The measurement instrumentation was removed after testing.
