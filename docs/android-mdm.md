# Android 13+ Tablet Deployment & Enterprise MDM Guide

Rocx on Android targets **Android 13+ (`minSdk = 33`) tablets and large screens** (`smallestScreenWidthDp >= 600`), including Android tablets, ChromeOS devices, Samsung DeX desktop workspaces, and unfolded large-screen foldables. Phones and small/normal screens are intentionally excluded.

> **Desktop/Server-Only Boundaries:** The Android tablet app is an interactive touch, stylus, and hardware-keyboard editor. It includes **no CLI** (`rocx-cli` / `rocx-pro-cli` remain desktop/server-only) and **no MCP server** (`rocx-pro-cli mcp` / `rocx-mcp` remain desktop/server-only).

---

## Platform & Packaging Requirements

| Requirement | Specification | Source / Enforcement |
| --- | --- | --- |
| **OS Version** | Android 13+ (`minSdk = 33`, `targetSdk = 35`, `compileSdk = 36`) | `apps/rocx-android/app/build.gradle.kts` |
| **Screen & Form Factor** | `smallestScreenWidthDp >= 600` (`largeScreens="true"`, `xlargeScreens="true"`, `smallScreens="false"`, `normalScreens="false"`) | `AndroidManifest.xml` `<supports-screens>` |
| **Supported ABIs** | `arm64-v8a` and `x86_64` | `ndk.abiFilters` (`cargo-ndk`) |
| **ELF Page Alignment** | **16 KB ELF page alignment** with uncompressed native libraries (`useLegacyPackaging = false`) | Android 15+ 16 KB page-size compatibility |
| **Sandbox Isolation** | `dev.rocx.sandbox.IsolatedSandboxService` (`android:isolatedProcess="true"`) | Zero storage/network permissions; `RXSB` v1 IPC |
| **Package IDs** | `dev.rocx.app` (Community), `pro.rocx.app` (Pro), `pro.rocx.app.airgapped` (Pro Enterprise Air-Gapped `.apk`) | Gradle `edition` product flavors & air-gapped release build |
| **Release Artifacts** | Google Play App Bundle (`.aab`) and signed APK (`.apk`) via `.github/workflows/release-android.yml` (`v<version>-android`) | Automated checksums (`SHA256SUMS.txt`) & CycloneDX 1.5 SBOM |

---

## Android Enterprise Managed Configurations (`app_restrictions.xml`)

In **Rocx Pro Enterprise**, administrators configure device policy declaratively via Android Enterprise Managed Configurations (`RestrictionsManager` / `app_restrictions.xml`), mapped directly into `AndroidPolicyConfig` and engine `SessionPolicy`:

| Restriction Key | Type | Default | Description & Enforcement |
| --- | --- | --- | --- |
| `disabled_commands` | `string-array` / string list | `[]` | Command identifiers blocked from execution in the editor session (for example `file.exportPdf`, `review.redact`, or `file.print`). Case-insensitive trimmed matching. |
| `disabled_export_formats` | `string-array` / string list | `[]` | Export format identifiers blocked from export (for example `pdf`, `html`, `epub`, `md`). Blocks matching targets in Save As / Export flows. |
| `block_external_network` | `bool` | `false` | Disallows all external network endpoints from the app (for example disabling on-demand dictionary/thesaurus pack downloads and remote TSA requests). |
| `locked_watermark` | `string` | unset | Enforces a mandatory locked watermark text string across opened and newly created documents. Empty/whitespace strings are ignored. |
| `mandatory_template_uri` | `string` | unset | Enforces a mandatory corporate `.dotx` template URI or sandbox-accessible path (`mandatory_template_path` in `AndroidPolicyConfig`) for new documents. |
| `require_audit_logging` | `bool` | `false` | Requires compliance-relevant actions to emit structured records to the active `AndroidAuditSink`. |
| `lock_managed_compliance_packs` | `bool` | `false` | Prevents users from disabling or bypassing IT-managed compliance rule packs. |
| `block_user_compliance_packs` | `bool` | `false` | Prevents users from installing or removing custom compliance rule packs. |
| `managed_compliance_pack_uris` | `string` / string list | `[]` | Comma-separated or JSON array of `content://` URIs or local paths to corporate compliance pack JSON files (staged to `<profile>/managed/compliance/`, capped at `1 MiB` each on staging and `512 KiB` on compile). |

### Microsoft Intune Managed App Configuration Example

Deploy as an Android Enterprise Managed Configuration JSON profile targeting `pro.rocx.app` (or `pro.rocx.app.airgapped`):

```json
{
  "kind": "androidenterprise#managedConfiguration",
  "productId": "app:pro.rocx.app",
  "managedProperty": [
    {
      "key": "disabled_commands",
      "valueStringArray": [
        "file.exportMulti",
        "tools.downloadProofPacks"
      ]
    },
    {
      "key": "disabled_export_formats",
      "valueStringArray": [
        "html",
        "epub",
        "md"
      ]
    },
    {
      "key": "block_external_network",
      "valueBool": true
    },
    {
      "key": "locked_watermark",
      "valueString": "CONFIDENTIAL — INTERNAL USE ONLY"
    },
    {
      "key": "mandatory_template_uri",
      "valueString": "content://com.example.mdm.templates/corporate/Normal.dotx"
    },
    {
      "key": "require_audit_logging",
      "valueBool": true
    },
    {
      "key": "lock_managed_compliance_packs",
      "valueBool": true
    },
    {
      "key": "block_user_compliance_packs",
      "valueBool": true
    },
    {
      "key": "managed_compliance_pack_uris",
      "valueStringArray": [
        "content://com.example.mdm.compliance/corporate-brand.json"
      ]
    }
  ]
}
```

### VMware Workspace ONE UEM Managed Configuration Example

```json
{
  "ApplicationConfiguration": {
    "PackageId": "pro.rocx.app",
    "Restrictions": {
      "disabled_commands": [
        "file.exportMulti",
        "tools.downloadProofPacks"
      ],
      "disabled_export_formats": [
        "html",
        "epub",
        "md"
      ],
      "block_external_network": true,
      "locked_watermark": "CONFIDENTIAL — INTERNAL USE ONLY",
      "mandatory_template_uri": "content://com.example.mdm.templates/corporate/Normal.dotx",
      "require_audit_logging": true,
      "lock_managed_compliance_packs": true,
      "block_user_compliance_packs": true,
      "managed_compliance_pack_uris": [
        "content://com.example.mdm.compliance/corporate-brand.json"
      ]
    }
  }
}
```

---

## X.509 Document Signing (`KeyChain` & PKCS#12)

Rocx Pro Enterprise supports ISO 32000-2 / PAdES-B-B & PAdES-B-T PDF digital signatures and OOXML XML-DSig / XAdES package signatures (`.docx` / `.dotx`) on Android 13+ tablets using two offline-capable credential sources:

1. **Android `KeyChain` (MDM-Provisioned & Hardware-Backed Keys):**
   - Integrates with `android.security.KeyChain` (`KeyChain.choosePrivateKeyAlias`) so certificates pushed by Microsoft Intune, Workspace ONE, or Android Enterprise Device Policy Controllers (DPCs) remain inside the Android Keystore / StrongBox hardware enclave without exporting raw private keys.
2. **PKCS#12 (`.p12` / `.pfx`) Bundles:**
   - Supports user-selected or MDM-deployed PKCS#12 archives imported via Storage Access Framework (SAF) for PAdES PDF and XML-DSig `.docx` signing.
   - Optional RFC 3161 Timestamp Authority (TSA) token embedding (`PAdES-B-T` / `XAdES-T`) operates when `block_external_network` is `false`; in air-gapped or network-blocked configurations (`block_external_network = true`), signing produces deterministic offline `PAdES-B-B` / `XAdES-B-B` signatures without network calls.

---

## Tamper-Evident Audit Logging (`AuditSink` JSONL Schema)

When `require_audit_logging` is `true`, compliance-relevant events are forwarded through `AndroidAuditSinkAdapter` to `AndroidAuditSink::record(AndroidAuditRecord)` and persisted as an append-only **SHA-256 hash-chained JSONL** audit log (`HashChainedAuditSink` format):

### Tracked Event Categories (`kind`)

| `kind` | Trigger |
| --- | --- |
| `redaction_applied` | Document redaction applied or flattened redacted PDF exported |
| `privacy_scrub_applied` | Privacy metadata scrub executed on the active document |
| `document_exported` | Document exported to an external file or compliance profile |
| `protection_changed` | Document protection or AES-256 encryption state changed |
| `policy_blocked_command` | A command or export format was blocked by `SessionPolicy` |
| `compliance_pack_changed` | A user compliance pack was installed or removed (logs pack `id` / `language` metadata only) |
| `<custom>` | Extension-defined audit category (`AuditEventKind::Custom`) |

### JSONL Record Schema

Each line in the JSONL audit log is a self-contained JSON object chained to the preceding record's SHA-256 digest (starting from the 64-zero genesis hash):

```json
{
  "seq": 1,
  "timestamp_utc": "2026-12-10T20:15:00Z",
  "kind": "document_exported",
  "document_id": "doc-42",
  "detail": "pdfa",
  "prev_hash": "0000000000000000000000000000000000000000000000000000000000000000",
  "entry_hash": "9f3c7a1d8b2e4f0612a9c4d7e8b10356a7c9e2f14d8b3a6c5e0f1a2b3c4d5e6f"
}
```

- **`seq`**: Monotonic 1-based sequence number.
- **`timestamp_utc`**: UTC RFC 3339 timestamp recorded when the sink appends the entry.
- **`kind` / `document_id` / `detail`**: Non-secret fields mapped from `AndroidAuditRecord` (no document body text or credentials are logged).
- **`prev_hash`**: Lowercase hex SHA-256 digest of the previous entry (`64` zeroes for `seq = 1`).
- **`entry_hash`**: Lowercase hex SHA-256 digest computed over `seq`, `timestamp_utc`, `kind`, `document_id`, `detail`, and `prev_hash`, allowing mid-chain edits, deletions, or reordering to be detected offline (and verified on desktop/server via `rocx-pro-cli audit-verify`).

---

## Air-Gapped `.apk` Deployment (`pro.rocx.app.airgapped`)

For classified, defense, healthcare, or zero-connectivity tablet fleets without Google Play Services or internet access:

1. **Dedicated Package ID (`pro.rocx.app.airgapped`):**
   - Distributed as a standalone signed `.apk` alongside `SHA256SUMS.txt` and a CycloneDX 1.5 JSON SBOM.
   - Contains zero Google Play Core / Play Billing / Play Store runtime dependencies.
2. **Offline License Provisioning (`.rocxlic`):**
   - Provision Ed25519-signed `.rocxlic` seat license files via MDM file push or SAF import (`AndroidAppRuntime::install_license_bytes`), verified offline against embedded public keys.
3. **Zero-Network Lockdown:**
   - Set `block_external_network = true` in `app_restrictions.xml` to block all outbound network requests (such as optional dictionary pack downloads).
   - All 26 Latin metric-twin fonts, 26 spelling dictionaries and thesauri covering all 24 official EU languages (including UK and US English and Brazilian and European Portuguese), 8 hyphenation packs, 18 language compliance packs plus 8 opt-in academic compliance packs, and 34 UI locales run locally on-device.
4. **Desktop/Server Companion Tooling:**
   - Use desktop/server `rocx-pro-license` and `rocx-pro-cli audit-verify` in your air-gapped administration enclave to issue `.rocxlic` files and verify exported tablet audit logs.
