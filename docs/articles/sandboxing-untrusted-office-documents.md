# Sandboxing Untrusted Office Documents in Pure Rust

Opening a document from an email attachment or public download is one of the highest-risk operations a desktop word processor or backend conversion service performs. A `.docx` file is a compressed ZIP archive containing hundreds of XML files, embedded raster images, SVG vector graphics, TrueType/OpenType fonts, and legacy OLE objects. A single malformed stream can trigger ZIP inflation bombs, exponential XML node growth, multi-gigabyte image allocations, or parser panics.

Rocx mitigates that attack surface by pairing **memory-safe pure-Rust parsing** with **cross-platform, zero-permission OS worker sandboxing**: every untrusted file is decoded inside a disposable `rocx-sandbox-worker` child process before the host editor or CLI touches a single document node.

---

## Isolating `unsafe` to a Single Platform Crate

The Rocx workspace enforces `#![forbid(unsafe_code)]` globally in [`Cargo.toml`](../../Cargo.toml), alongside strict Clippy lints (`cognitive_complexity = "deny"`, `too_many_arguments = "deny"`, `wildcard_imports = "deny"`). All document codecs, ZIP readers, XML parsers, layout engines, PDF renderers, and UI components compile with zero `unsafe` blocks.

The sole exception in the workspace is [`crates/rocx-os-sandbox`](../../crates/rocx-os-sandbox/src/lib.rs), which uses `#![deny(unsafe_code)]` with narrow, audited `#[allow(unsafe_code)]` annotations solely to invoke kernel process-confinement APIs on Windows, Linux, and macOS.

---

## Zero-Permission OS Confinement Across Windows, Linux, and macOS

Before `rocx-sandbox-worker` reads a byte of untrusted document input, [`spawn_confined`](../../crates/rocx-os-sandbox/src/lib.rs) and `enter_worker_sandbox` strip host privileges at the operating system level:

### Windows ([`crates/rocx-os-sandbox/src/windows.rs`](../../crates/rocx-os-sandbox/src/windows.rs))

- **AppContainer / Restricted Token + Job Objects:** Workers run inside an AppContainer (or restricted token fallback) bound to a Windows Job Object enforcing `JOB_OBJECT_LIMIT_PROCESS_MEMORY`, `JOB_OBJECT_LIMIT_JOB_MEMORY`, `JOB_OBJECT_LIMIT_JOB_TIME`, `JOB_OBJECT_LIMIT_PROCESS_TIME`, `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` (preventing child spawns), `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, and `JOBOBJECT_BASIC_UI_RESTRICTIONS` blocking desktop, clipboard, display settings, and global atom access.
- **Process Mitigation Policies:** Enforces strict handle checks, disables Win32k system calls (`MITIGATION_WIN32K_DISABLE_ALWAYS_ON`), prohibits dynamic code generation (`MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON`), disables extension points, and blocks remote or low-integrity DLL/image loads (`MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON`, `MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON`), plus `SetErrorMode` flags so crashes never pop up OS error dialogs.

### Linux ([`crates/rocx-os-sandbox/src/linux.rs`](../../crates/rocx-os-sandbox/src/linux.rs))

- **Clean `fork` + `execve` with empty environment:** Closes all inherited file descriptors above `stderr` (`close_fds_from(3)`), applies `O_CLOEXEC` pipes, and sets `RLIMIT_AS`, `RLIMIT_CPU`, `RLIMIT_FSIZE = 0`, `RLIMIT_NOFILE`, `RLIMIT_NPROC = 0`, and `RLIMIT_CORE = 0`.
- **`PR_SET_NO_NEW_PRIVS` + Landlock + `seccomp-bpf`:** Drops ambient privileges, applies a Landlock filesystem ruleset restricting filesystem access, and installs a `seccomp-bpf` syscall filter that kills the worker immediately (`SECCOMP_RET_KILL_PROCESS`) on disallowed syscalls.

### macOS ([`crates/rocx-os-sandbox/src/macos.rs`](../../crates/rocx-os-sandbox/src/macos.rs))

- **`setrlimit` + Seatbelt (`sandbox_init`):** Confines the worker using macOS Seatbelt profiles alongside resource limits.
- **Active Footprint Enforcement:** Polls `proc_pid_rusage(..., RUSAGE_INFO_V2, ...)` (`ri_phys_footprint`) and hard-terminates the worker if resident footprint exceeds the configured cap.

Linux starts sampling worker resident memory when a close-on-exec pipe signals that the child has replaced the parent's address space. The kernel address-space limit is installed before that transition. The supervisor continues to enforce cancellation and wall-clock time throughout startup.

On every platform, `ConfinedChild::Drop` invokes `terminate_hard()` so neither timeouts nor host early returns can leak worker processes.

When creating a document from a DOTX or DOTM file, the worker converts the template without its source path. After validating the result, the host adds the original template link without reopening the file. Global Normal templates remain unlinked.

---

## Binary IPC &amp; Built-In Escape Probes

The parent supervisor (`rocx-sandbox`) communicates with `rocx-sandbox-worker` exclusively over anonymous `stdin`/`stdout` pipes using [`crates/rocx-sandbox/src/protocol.rs`](../../crates/rocx-sandbox/src/protocol.rs):

- **Framing:** Every message uses a 12-byte `RXSB` header (`FRAME_MAGIC = b"RXSB"`, `FRAME_VERSION = 1`, `FrameKind::Request | Response`, bounded payload length) serializing `postcard` payloads.
- **Credential Hygiene:** `WorkerPassword` wraps credentials in a zero-on-drop buffer with redacted debug output so passwords never appear in logs or crash dumps.
- **Adversarial Self-Test Probes (`test-probes` feature):** `SelfTestKind` embeds compile-time-gated escape probes inside the worker test suite to verify the OS sandbox actually blocks `AttemptFileRead`, `AttemptFileMetadata`, `AttemptReadEnvVar`, `AttemptFileWrite`, `AttemptTcpConnect`, `AttemptSpawnChild`, `InfiniteLoop`, `StackOverflow`, and `RunawayAllocation`.

---

## Bounded Structural Budgets &amp; Tiered Recovery

OS process limits catch runaway memory and CPU loops, while parser-level budgets in `rocx-contracts` (`ResourceLimits`) reject pathological containers before large allocations occur (see [Document Size &amp; Resource Limits](../document-limits.md)):

- **OOXML packages (`.docx`/`.dotx`):** `512 MiB` uncompressed (`256 MiB` per part), `10,000` ZIP entries, `4,096` XML parts, `256` XML nesting depth, `50,000,000` text chars, and a `100:1` ZIP inflation ratio guard above `64 KiB`.
- **Embedded media &amp; objects:** `64 MiB` / `16,384 × 16,384 px` (`16,777,216` total pixels) per raster image, `8 MiB` / `50,000` XML nodes per SVG (with external URI references stripped offline), `128 MiB` pre-decoded display cache per open, `32 MiB` per embedded font, and `16 MiB` per OLE object (with executable extensions/binaries stripped).
- **Two resource tiers + Safe Recovery:**

| Tier / Mode | Wall &amp; CPU Cap | Worker RAM Cap | Max XML Nodes | Selection |
| --- | --- | --- | --- | --- |
| `Standard` (default) | `15 s` | `512 MiB` | `2,000,000` | Default in desktop and `rocx-cli` |
| `Elevated` | `60 s` | `1.5 GiB` | `5,000,000` | User-confirmed retry or `--sandbox-tier elevated` |
| Safe Recovery | Tier-dependent | Tier-dependent | Tier-dependent | `--skip-embedded-media` (skips image/SVG/font decoding) |

---

## Stress-Testing Against 15,504 Real-World Documents

When running the release-build `SandboxedDocumentLoader::standard()` across `15,886` scanned files (`15,504` supported `.doc`, `.docx`, `.odt`, `.pdf`, `.rtf`, `.txt`, `.wpd` files totaling `234,450` rendered pages in `200.44 s` across `12` parallel worker jobs):

- **`0` host crashes, `0` host panics, and `0` host timeouts.**
- `283` malformed, encrypted, or resource-bomb inputs were cleanly isolated and rejected or terminated inside `rocx-sandbox-worker`:
  - `217` password-encrypted documents rejected immediately.
  - `3` PDF files attempting allocations past `512 MiB` (`540,274,688`–`543,334,400` bytes) cleanly killed by the worker memory cap (`MemoryLimitExceeded`).
  - `1` PDF raster image bomb (`93,372,928` pixels) rejected cleanly against the `16,777,216`-pixel ceiling.
  - `3` plain-text files exceeding `500,000` lines rejected cleanly against the XML node budget.

Full corpus tables and live benchmark numbers are published in the [Fidelity &amp; Benchmark Dashboard](../benchmarks/README.md).
