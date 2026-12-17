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
