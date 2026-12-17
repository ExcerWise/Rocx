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
mod tests;
