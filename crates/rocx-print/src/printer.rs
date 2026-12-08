use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::PrintError;

/// Canonical fallback printer name returned when OS discovery fails or finds no printers.
pub const SYSTEM_DEFAULT_PRINTER_NAME: &str = "System Default";

/// Maximum accepted UTF-8 byte length for a printer name or paper tray identifier.
pub const MAX_PRINTER_IDENTIFIER_BYTES: usize = 128;

const MAX_DISCOVERY_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_DISCOVERY_ITEMS: usize = 256;
const MAX_JSON_DEPTH: usize = 16;
#[cfg(target_os = "windows")]
const WINDOWS_DISCOVER_COMMAND: &str = concat!(
    "try { Add-Type -AssemblyName System.Drawing; ",
    "[System.Drawing.Printing.PrinterSettings]::InstalledPrinters | Select-Object -First 256 | ForEach-Object { ",
    "try { $ps = New-Object System.Drawing.Printing.PrinterSettings; $ps.PrinterName = $_; ",
    "[PSCustomObject]@{ Name = $_; Default = $ps.IsDefaultPrinter; SupportsDuplex = $ps.CanDuplex; SupportsColor = $ps.SupportsColor; ",
    "Trays = @($ps.PaperSources | ForEach-Object { $_.SourceName }) } } ",
    "catch { [PSCustomObject]@{ Name = $_; Default = $false } } } | ConvertTo-Json -Compress -Depth 4 } ",
    "catch { Get-Printer | Select-Object -First 256 Name,Default | ConvertTo-Json -Compress }"
);
#[cfg(target_os = "windows")]
const WINDOWS_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(target_os = "macos")]
const MACOS_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(3);

/// Paper tray / input slot metadata exposed by a [`PrinterCapabilityInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PaperTrayInfo {
    /// OS/CUPS input slot identifier passed to the spooler (e.g., `"Tray1"`, `"Auto"`).
    pub id: String,
    /// Human-readable tray label shown in print dialogs.
    pub display_name: String,
}

/// Discovered physical or virtual printer and its hardware capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrinterCapabilityInfo {
    /// Validated OS printer queue / device name.
    pub name: String,
    /// Whether this printer is the OS default destination.
    pub is_default: bool,
    /// Whether the printer supports double-sided (`DuplexMode`) printing.
    pub supports_duplex: bool,
    /// Whether the printer supports color output.
    pub supports_color: bool,
    /// Available paper trays / input slots reported for this printer.
    pub trays: Vec<PaperTrayInfo>,
}

/// Returns the fallback [`PrinterCapabilityInfo`] representing the OS default printer.
#[must_use]
pub fn system_default_printer() -> PrinterCapabilityInfo {
    PrinterCapabilityInfo {
        name: SYSTEM_DEFAULT_PRINTER_NAME.to_owned(),
        is_default: true,
        supports_duplex: true,
        supports_color: true,
        trays: Vec::new(),
    }
}

/// Strategy trait for discovering available OS printers without coupling `rocx-print`
/// unit tests to live spooler processes.
pub trait PrinterDiscoveryProvider {
    /// Discovers available printers, falling back to `"System Default"` on failure.
    fn discover_printers(&self) -> Vec<PrinterCapabilityInfo>;
}

/// Native OS printer discovery backend (Windows `Get-Printer` / macOS `lpstat`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OsPrinterDiscovery;

impl PrinterDiscoveryProvider for OsPrinterDiscovery {
    fn discover_printers(&self) -> Vec<PrinterCapabilityInfo> {
        discover_os_printers_impl()
    }
}

/// Validates a printer queue name or paper tray identifier against shell/argument
/// injection payloads and length limits before OS spooler dispatch.
///
/// Note: OS queue names containing shell metacharacters (`'`, `&`, `$`, `;`, etc.)
/// are intentionally filtered out as a defense-in-depth safeguard.
pub fn validate_printer_identifier(raw: &str, label: &str) -> Result<String, PrintError> {
    if raw.len() > MAX_PRINTER_IDENTIFIER_BYTES {
        return Err(PrintError::PlatformPrint(format!(
            "{label} exceeds maximum length ({MAX_PRINTER_IDENTIFIER_BYTES} bytes)"
        )));
    }
    if raw.chars().any(char::is_control) {
        return Err(PrintError::PlatformPrint(format!(
            "{label} contains forbidden control character"
        )));
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PrintError::PlatformPrint(format!(
            "{label} cannot be empty"
        )));
    }
    if trimmed.starts_with('-') {
        return Err(PrintError::PlatformPrint(format!(
            "{label} cannot begin with '-'"
        )));
    }
    if let Some(ch) = trimmed
        .chars()
        .find(|&ch| matches!(ch, '"' | '\'' | ';' | '&' | '|' | '`' | '$'))
    {
        return Err(PrintError::PlatformPrint(format!(
            "{label} contains forbidden character `{ch}`"
        )));
    }

    Ok(trimmed.to_owned())
}

#[cfg(target_os = "windows")]
fn discover_os_printers_impl() -> Vec<PrinterCapabilityInfo> {
    let args = [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        WINDOWS_DISCOVER_COMMAND,
    ];
    match run_bounded_command("powershell.exe", &args, WINDOWS_DISCOVERY_TIMEOUT) {
        Some(stdout) => parse_windows_get_printer_json(&stdout),
        None => vec![system_default_printer()],
    }
}

#[cfg(target_os = "macos")]
fn discover_os_printers_impl() -> Vec<PrinterCapabilityInfo> {
    let start = Instant::now();
    let args = ["-p", "-d"];
    let mut printers = match run_bounded_command("lpstat", &args, MACOS_DISCOVERY_TIMEOUT) {
        Some(stdout) => parse_macos_lpstat_output(&stdout),
        None => return vec![system_default_printer()],
    };
    if printers.len() == 1 && printers[0].name == SYSTEM_DEFAULT_PRINTER_NAME {
        return printers;
    }
    for printer in printers.iter_mut().take(16) {
        let Some(remaining) = MACOS_DISCOVERY_TIMEOUT.checked_sub(start.elapsed()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        if let Some(lp_out) =
            run_bounded_command("lpoptions", &["-p", &printer.name, "-l"], remaining)
        {
            let (duplex, color, trays) = parse_macos_lpoptions_output(&lp_out);
            printer.supports_duplex = duplex;
            printer.supports_color = color;
            printer.trays = trays;
        }
    }
    printers
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn discover_os_printers_impl() -> Vec<PrinterCapabilityInfo> {
    vec![system_default_printer()]
}

#[cfg_attr(
    not(any(target_os = "windows", target_os = "macos", test)),
    allow(dead_code)
)]
fn run_bounded_command(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let cap = (MAX_DISCOVERY_OUTPUT_BYTES + 1) as u64;
        let _ = stdout.take(cap).read_to_end(&mut buf);
        buf
    });

    if !wait_child_bounded(&mut child, timeout) {
        return None;
    }

    let bytes = reader.join().ok()?;
    if bytes.len() > MAX_DISCOVERY_OUTPUT_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg_attr(
    not(any(target_os = "windows", target_os = "macos", test)),
    allow(dead_code)
)]
fn wait_child_bounded(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Parses bounded JSON output from PowerShell `Get-Printer | Select-Object Name,Default | ConvertTo-Json -Compress`,
/// returning `"System Default"` if empty or invalid.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub(crate) fn parse_windows_get_printer_json(raw: &str) -> Vec<PrinterCapabilityInfo> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" || trimmed.len() > MAX_DISCOVERY_OUTPUT_BYTES {
        return vec![system_default_printer()];
    }

    let mut cursor = JsonCursor::new(trimmed.as_bytes());
    let Some(root) = cursor.parse_value(0) else {
        return vec![system_default_printer()];
    };

    let mut printers = Vec::new();
    let mut seen = BTreeSet::new();
    match root {
        JsonVal::Object(obj) => push_windows_printer_obj(&obj, &mut seen, &mut printers),
        JsonVal::Array(items) => {
            for item in items.into_iter().take(MAX_DISCOVERY_ITEMS) {
                if let JsonVal::Object(obj) = item {
                    push_windows_printer_obj(&obj, &mut seen, &mut printers);
                }
            }
        }
        _ => {}
    }

    if printers.is_empty() {
        vec![system_default_printer()]
    } else {
        printers
    }
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn push_windows_printer_obj(
    obj: &BTreeMap<String, JsonVal>,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<PrinterCapabilityInfo>,
) {
    let Some(JsonVal::Str(raw_name)) = obj.get("Name") else {
        return;
    };
    let Ok(name) = validate_printer_identifier(raw_name, "printer_name") else {
        return;
    };
    if !seen.insert(name.clone()) {
        return;
    }

    let is_default = matches!(obj.get("Default"), Some(JsonVal::Bool(true)));
    let supports_duplex = read_optional_bool(obj, &["SupportsDuplex", "Duplex"], true);
    let supports_color = read_optional_bool(obj, &["SupportsColor", "Color"], true);
    let trays = parse_json_trays(obj.get("Trays"));

    out.push(PrinterCapabilityInfo {
        name,
        is_default,
        supports_duplex,
        supports_color,
        trays,
    });
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn read_optional_bool(obj: &BTreeMap<String, JsonVal>, keys: &[&str], default: bool) -> bool {
    for key in keys {
        if let Some(JsonVal::Bool(flag)) = obj.get(*key) {
            return *flag;
        }
    }
    default
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn parse_json_trays(val: Option<&JsonVal>) -> Vec<PaperTrayInfo> {
    let Some(JsonVal::Array(items)) = val else {
        return Vec::new();
    };
    let mut trays = Vec::new();
    let mut seen = BTreeSet::new();
    for item in items.iter().take(64) {
        if let Some(tray) = parse_single_json_tray(item)
            && seen.insert(tray.id.clone())
        {
            trays.push(tray);
        }
    }
    trays
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn parse_single_json_tray(item: &JsonVal) -> Option<PaperTrayInfo> {
    match item {
        JsonVal::Str(raw) => {
            let id = validate_printer_identifier(raw, "tray").ok()?;
            Some(PaperTrayInfo {
                display_name: id.clone(),
                id,
            })
        }
        JsonVal::Object(obj) => {
            let JsonVal::Str(raw_id) = obj.get("Id").or_else(|| obj.get("id"))? else {
                return None;
            };
            let id = validate_printer_identifier(raw_id, "tray").ok()?;
            let display_name = match obj.get("DisplayName").or_else(|| obj.get("displayName")) {
                Some(JsonVal::Str(label)) if !label.trim().is_empty() => label.trim().to_owned(),
                _ => id.clone(),
            };
            Some(PaperTrayInfo { id, display_name })
        }
        _ => None,
    }
}

/// Parses bounded output from macOS CUPS `lpstat -p -d`, returning `"System Default"`
/// if empty or unparseable.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) fn parse_macos_lpstat_output(raw: &str) -> Vec<PrinterCapabilityInfo> {
    if raw.len() > MAX_DISCOVERY_OUTPUT_BYTES {
        return vec![system_default_printer()];
    }

    let mut printers = Vec::new();
    let mut seen = BTreeSet::new();
    let mut default_name: Option<String> = None;

    for line in raw.lines().take(MAX_DISCOVERY_ITEMS * 2) {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("printer ") {
            if let Some(token) = rest.split_whitespace().next()
                && let Ok(name) = validate_printer_identifier(token, "printer_name")
                && seen.insert(name.clone())
                && printers.len() < MAX_DISCOVERY_ITEMS
            {
                printers.push(PrinterCapabilityInfo {
                    name,
                    is_default: false,
                    supports_duplex: true,
                    supports_color: true,
                    trays: Vec::new(),
                });
            }
        } else if let Some(rest) = trimmed.strip_prefix("system default destination:")
            && let Ok(name) = validate_printer_identifier(rest, "printer_name")
        {
            default_name = Some(name);
        }
    }

    if printers.is_empty() {
        return vec![system_default_printer()];
    }
    if let Some(def) = default_name.as_deref() {
        for printer in &mut printers {
            printer.is_default = printer.name == def;
        }
    }
    printers
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) fn parse_macos_lpoptions_output(raw: &str) -> (bool, bool, Vec<PaperTrayInfo>) {
    if raw.trim().is_empty() || raw.len() > MAX_DISCOVERY_OUTPUT_BYTES {
        return (true, true, Vec::new());
    }
    let mut seen_duplex_line = false;
    let mut supports_duplex = false;
    let mut seen_color_line = false;
    let mut supports_color = true;
    let mut trays = Vec::new();
    let mut seen_trays = BTreeSet::new();

    for line in raw.lines().take(256) {
        let Some((key_part, values_part)) = line.split_once(':') else {
            continue;
        };
        let key_name = key_part
            .split('/')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match key_name.as_str() {
            "duplex" | "jclduplex" => {
                seen_duplex_line = true;
                supports_duplex = parse_lpoptions_duplex(values_part);
            }
            "colormodel" | "colormode" | "outputmode" => {
                seen_color_line = true;
                supports_color = parse_lpoptions_color(values_part);
            }
            "inputslot" | "mediasource" => {
                collect_lpoptions_trays(values_part, &mut seen_trays, &mut trays);
            }
            _ => {}
        }
    }

    if !seen_duplex_line {
        supports_duplex = false;
    }
    if !seen_color_line {
        supports_color = true;
    }
    (supports_duplex, supports_color, trays)
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn parse_lpoptions_duplex(values_part: &str) -> bool {
    values_part.split_whitespace().any(|tok| {
        let opt = tok.trim_start_matches('*').to_ascii_lowercase();
        !opt.is_empty() && opt != "none" && opt != "false" && opt != "off"
    })
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn parse_lpoptions_color(values_part: &str) -> bool {
    values_part.split_whitespace().any(|tok| {
        let opt = tok.trim_start_matches('*').to_ascii_lowercase();
        opt.contains("rgb")
            || opt.contains("cmyk")
            || opt.contains("color")
            || opt.contains("cmy")
            || opt.contains("photo")
    })
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn collect_lpoptions_trays(
    values_part: &str,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<PaperTrayInfo>,
) {
    for tok in values_part.split_whitespace() {
        if out.len() >= 64 {
            break;
        }
        let cleaned = tok.trim_start_matches('*');
        if let Ok(id) = validate_printer_identifier(cleaned, "tray")
            && seen.insert(id.clone())
        {
            out.push(PaperTrayInfo {
                display_name: id.clone(),
                id,
            });
        }
    }
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
#[derive(Debug)]
enum JsonVal {
    Null,
    Bool(bool),
    Str(String),
    Array(Vec<JsonVal>),
    Object(BTreeMap<String, JsonVal>),
    Other,
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
impl<'a> JsonCursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn parse_value(&mut self, depth: usize) -> Option<JsonVal> {
        if depth > MAX_JSON_DEPTH {
            return None;
        }
        self.skip_ws();
        match self.peek()? {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string().map(JsonVal::Str),
            b't' => self.consume_literal(b"true", JsonVal::Bool(true)),
            b'f' => self.consume_literal(b"false", JsonVal::Bool(false)),
            b'n' => self.consume_literal(b"null", JsonVal::Null),
            b'-' | b'0'..=b'9' => self.skip_number(),
            _ => None,
        }
    }

    fn consume_literal(&mut self, expected: &[u8], val: JsonVal) -> Option<JsonVal> {
        if self.bytes.get(self.pos..self.pos + expected.len()) == Some(expected) {
            self.pos += expected.len();
            Some(val)
        } else {
            None
        }
    }

    fn skip_number(&mut self) -> Option<JsonVal> {
        let start = self.pos;
        while matches!(
            self.peek(),
            Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
        ) {
            self.pos += 1;
        }
        (self.pos > start).then_some(JsonVal::Other)
    }

    fn parse_array(&mut self, depth: usize) -> Option<JsonVal> {
        self.next()?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.next();
            return Some(JsonVal::Array(items));
        }
        for _ in 0..MAX_DISCOVERY_OUTPUT_BYTES {
            if items.len() < MAX_DISCOVERY_ITEMS {
                let val = self.parse_value(depth)?;
                items.push(val);
            } else {
                self.skip_value(depth)?;
            }
            self.skip_ws();
            match self.next()? {
                b',' => continue,
                b']' => return Some(JsonVal::Array(items)),
                _ => return None,
            }
        }
        None
    }

    fn skip_value(&mut self, depth: usize) -> Option<()> {
        if depth > MAX_JSON_DEPTH || self.pos >= MAX_DISCOVERY_OUTPUT_BYTES {
            return None;
        }
        self.skip_ws();
        match self.peek()? {
            b'{' => self.skip_object(depth + 1),
            b'[' => self.skip_array(depth + 1),
            b'"' => self.parse_string().map(|_| ()),
            b't' => self.consume_literal(b"true", JsonVal::Other).map(|_| ()),
            b'f' => self.consume_literal(b"false", JsonVal::Other).map(|_| ()),
            b'n' => self.consume_literal(b"null", JsonVal::Other).map(|_| ()),
            b'-' | b'0'..=b'9' => self.skip_number().map(|_| ()),
            _ => None,
        }
    }

    fn skip_array(&mut self, depth: usize) -> Option<()> {
        self.next()?;
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.next();
            return Some(());
        }
        for _ in 0..MAX_DISCOVERY_OUTPUT_BYTES {
            self.skip_value(depth)?;
            self.skip_ws();
            match self.next()? {
                b',' => continue,
                b']' => return Some(()),
                _ => return None,
            }
        }
        None
    }

    fn skip_object(&mut self, depth: usize) -> Option<()> {
        self.next()?;
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.next();
            return Some(());
        }
        for _ in 0..MAX_DISCOVERY_OUTPUT_BYTES {
            self.skip_ws();
            let _ = self.parse_string()?;
            self.skip_ws();
            if self.next()? != b':' {
                return None;
            }
            self.skip_value(depth)?;
            self.skip_ws();
            match self.next()? {
                b',' => continue,
                b'}' => return Some(()),
                _ => return None,
            }
        }
        None
    }

    fn parse_object(&mut self, depth: usize) -> Option<JsonVal> {
        self.next()?;
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.next();
            return Some(JsonVal::Object(map));
        }
        for _ in 0..MAX_DISCOVERY_ITEMS {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.next()? != b':' {
                return None;
            }
            let val = self.parse_value(depth)?;
            map.insert(key, val);
            self.skip_ws();
            match self.next()? {
                b',' => continue,
                b'}' => return Some(JsonVal::Object(map)),
                _ => return None,
            }
        }
        None
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.next()? != b'"' {
            return None;
        }
        let mut raw_bytes = Vec::new();
        while let Some(b) = self.next() {
            if raw_bytes.len() > MAX_DISCOVERY_OUTPUT_BYTES {
                return None;
            }
            match b {
                b'"' => return String::from_utf8(raw_bytes).ok(),
                b'\\' => self.push_escape(&mut raw_bytes)?,
                _ => raw_bytes.push(b),
            }
        }
        None
    }

    fn push_escape(&mut self, out: &mut Vec<u8>) -> Option<()> {
        let esc = self.next()?;
        match esc {
            b'"' | b'\\' | b'/' => out.push(esc),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0c),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'u' => self.push_unicode_escape(out)?,
            _ => return None,
        }
        Some(())
    }

    fn push_unicode_escape(&mut self, out: &mut Vec<u8>) -> Option<()> {
        let code = self.read_hex4()?;
        let ch = if (0xD800..=0xDBFF).contains(&code) {
            if self.next()? != b'\\' || self.next()? != b'u' {
                return None;
            }
            let low = self.read_hex4()?;
            if !(0xDC00..=0xDFFF).contains(&low) {
                return None;
            }
            let combined =
                0x10000 + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
            char::from_u32(combined)?
        } else {
            char::from_u32(u32::from(code))?
        };
        let mut buf = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        Some(())
    }

    fn read_hex4(&mut self) -> Option<u16> {
        let slice = self.bytes.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        let text = std::str::from_utf8(slice).ok()?;
        u16::from_str_radix(text, 16).ok()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        OsPrinterDiscovery, PaperTrayInfo, PrinterCapabilityInfo, PrinterDiscoveryProvider,
        SYSTEM_DEFAULT_PRINTER_NAME, parse_macos_lpoptions_output, parse_macos_lpstat_output,
        parse_windows_get_printer_json, run_bounded_command, system_default_printer,
        validate_printer_identifier,
    };
    use crate::PrintError;

    struct MockDiscovery(Vec<PrinterCapabilityInfo>);

    impl PrinterDiscoveryProvider for MockDiscovery {
        fn discover_printers(&self) -> Vec<PrinterCapabilityInfo> {
            self.0.clone()
        }
    }

    #[test]
    fn printer_validation_blocks_injection_and_parses_discovery_with_fallback() {
        let hostile = [
            "",
            "   ",
            "; calc.exe",
            "$(whoami)",
            "`id`",
            "-o evil",
            "  -P evil",
            "HP | cat",
            "HP & calc",
            "HP\"Laser",
            "HP'Laser",
            "HP\nLaser",
            "HP\rLaser",
            "HP\0Laser",
            "HP\tLaser",
        ];
        for payload in hostile {
            assert!(
                matches!(
                    validate_printer_identifier(payload, "printer_name"),
                    Err(PrintError::PlatformPrint(_))
                ),
                "expected rejection for payload: {payload:?}"
            );
        }

        let too_long = "A".repeat(129);
        assert!(matches!(
            validate_printer_identifier(&too_long, "tray"),
            Err(PrintError::PlatformPrint(_))
        ));

        assert_eq!(
            validate_printer_identifier("  Microsoft Print to PDF  ", "printer_name").unwrap(),
            "Microsoft Print to PDF"
        );
        assert_eq!(
            validate_printer_identifier("HP165E0E (HP ENVY Inspire 7200 series)", "printer_name")
                .unwrap(),
            "HP165E0E (HP ENVY Inspire 7200 series)"
        );
        assert_eq!(
            validate_printer_identifier(r"\\printserver\HP_LaserJet", "printer_name").unwrap(),
            r"\\printserver\HP_LaserJet"
        );
    }

    #[test]
    fn discovery_parsers_handle_windows_macos_mock_and_fallback() {
        let single_win =
            parse_windows_get_printer_json(r#"{"Name":"Microsoft Print to PDF","Default":true}"#);
        assert_eq!(single_win.len(), 1);
        assert_eq!(single_win[0].name, "Microsoft Print to PDF");
        assert!(single_win[0].is_default);

        let array_win = parse_windows_get_printer_json(
            r#"[{"Name":"A887","Default":null},{"Name":"HP165E0E (HP ENVY Inspire 7200 series)","Default":false},{"Name":"; calc.exe","Default":true}]"#,
        );
        assert_eq!(array_win.len(), 2);
        assert_eq!(array_win[0].name, "A887");
        assert!(!array_win[0].is_default);

        let fallback_win = parse_windows_get_printer_json("null");
        assert_eq!(fallback_win.len(), 1);
        assert_eq!(fallback_win[0].name, SYSTEM_DEFAULT_PRINTER_NAME);
        assert!(fallback_win[0].is_default);

        let lpstat_sample = "printer HP_LaserJet is idle.  enabled since Mon Jan 01 12:00:00 2026\nprinter Canon_PRO disabled\nsystem default destination: HP_LaserJet\n";
        let mac_printers = parse_macos_lpstat_output(lpstat_sample);
        assert_eq!(mac_printers.len(), 2);
        assert_eq!(mac_printers[0].name, "HP_LaserJet");
        assert!(mac_printers[0].is_default);
        assert_eq!(mac_printers[1].name, "Canon_PRO");
        assert!(!mac_printers[1].is_default);

        let mac_fallback = parse_macos_lpstat_output("no system default destination\n");
        assert_eq!(mac_fallback.len(), 1);
        assert_eq!(mac_fallback[0].name, SYSTEM_DEFAULT_PRINTER_NAME);

        let mock = MockDiscovery(vec![PrinterCapabilityInfo {
            name: "Studio_Color".to_owned(),
            is_default: true,
            supports_duplex: true,
            supports_color: true,
            trays: vec![PaperTrayInfo {
                id: "Tray1".to_owned(),
                display_name: "Tray 1".to_owned(),
            }],
        }]);
        assert_eq!(mock.discover_printers()[0].trays[0].id, "Tray1");

        let live = OsPrinterDiscovery.discover_printers();
        assert!(!live.is_empty());
    }

    #[test]
    fn windows_json_parser_handles_escapes_trays_duplicates_and_hostile_input() {
        let rich = r#"{
            "Name": "\\\\server\\Share\u00201",
            "Default": true,
            "SupportsDuplex": false,
            "SupportsColor": false,
            "Trays": ["Auto", {"Id": "Tray2", "DisplayName": "Lower Tray"}, "; evil"]
        }"#;
        let parsed = parse_windows_get_printer_json(rich);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, r"\\server\Share 1");
        assert!(parsed[0].is_default);
        assert!(!parsed[0].supports_duplex);
        assert!(!parsed[0].supports_color);
        assert_eq!(parsed[0].trays.len(), 2);
        assert_eq!(parsed[0].trays[1].display_name, "Lower Tray");

        // Duplicates collapse deterministically; malformed JSON falls back cleanly.
        let dup = parse_windows_get_printer_json(
            r#"[{"Name":"P1","Default":false},{"Name":"P1","Default":true}]"#,
        );
        assert_eq!(dup.len(), 1);
        assert_eq!(
            parse_windows_get_printer_json("{broken"),
            vec![system_default_printer()]
        );
        assert_eq!(
            parse_windows_get_printer_json(""),
            vec![system_default_printer()]
        );
        assert!(
            run_bounded_command(
                "__rocx_missing_printer_cmd__",
                &[],
                Duration::from_millis(50)
            )
            .is_none()
        );
    }

    #[test]
    fn windows_json_parser_truncates_cleanly_above_256_items_without_fallback() {
        let items: Vec<String> = (1..=260)
            .map(|i| {
                let is_def = if i == 1 { "true" } else { "false" };
                if i == 258 {
                    format!(
                        r#"{{"Name":"Printer_{i:03}","Default":{is_def},"Trays":["Auto",{{"Id":"T1","DisplayName":"Tray 1"}}]}}"#
                    )
                } else {
                    format!(r#"{{"Name":"Printer_{i:03}","Default":{is_def}}}"#)
                }
            })
            .collect();
        let json = format!("[{}]", items.join(","));
        let parsed = parse_windows_get_printer_json(&json);

        assert_eq!(parsed.len(), 256);
        assert_eq!(parsed[0].name, "Printer_001");
        assert!(parsed[0].is_default);
        assert_eq!(parsed[255].name, "Printer_256");
        assert!(!parsed[255].is_default);
        assert!(
            parsed.iter().all(|p| p.name != SYSTEM_DEFAULT_PRINTER_NAME),
            "must not fall back to System Default when >256 printers exist"
        );

        // Malformed tail after 256th item still rejects and falls back cleanly.
        let mut bad_items = items[..256].to_vec();
        bad_items.push(r#"{"Name":"Broken""#.to_owned());
        let bad_json = format!("[{}]", bad_items.join(","));
        assert_eq!(
            parse_windows_get_printer_json(&bad_json),
            vec![system_default_printer()]
        );
    }

    #[test]
    fn windows_system_drawing_json_and_macos_lpoptions_parse_capabilities_and_trays() {
        let drawing_json = concat!(
            r#"[{"Name":"Microsoft Print to PDF","Default":false,"SupportsDuplex":false,"SupportsColor":true,"Trays":[]},"#,
            r#"{"Name":"Office Duplex Mono","Default":true,"SupportsDuplex":true,"SupportsColor":false,"Trays":["Auto","Main Tray","; evil"]}]"#
        );
        let parsed = parse_windows_get_printer_json(drawing_json);
        assert_eq!(parsed.len(), 2);
        assert!(!parsed[0].supports_duplex);
        assert!(parsed[0].supports_color);
        assert!(parsed[0].trays.is_empty());
        assert!(parsed[1].is_default);
        assert!(parsed[1].supports_duplex);
        assert!(!parsed[1].supports_color);
        assert_eq!(parsed[1].trays.len(), 2);
        assert_eq!(parsed[1].trays[1].id, "Main Tray");

        let lpoptions = concat!(
            "PageSize/Media Size: *Letter A4\n",
            "Duplex/2-Sided Printing: *None DuplexNoTumble DuplexTumble\n",
            "ColorModel/Color Mode: *Gray RGB\n",
            "InputSlot/Media Source: *Auto Tray1 -bad ;evil Tray2\n"
        );
        let (duplex, color, trays) = parse_macos_lpoptions_output(lpoptions);
        assert!(duplex);
        assert!(color);
        let tray_ids: Vec<&str> = trays.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(tray_ids, vec!["Auto", "Tray1", "Tray2"]);

        let mono_simplex = "Duplex/2-Sided: *None\nColorModel/Mode: *Gray\n";
        let (duplex2, color2, trays2) = parse_macos_lpoptions_output(mono_simplex);
        assert!(!duplex2);
        assert!(!color2);
        assert!(trays2.is_empty());
    }
}
