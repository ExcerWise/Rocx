"""Validate the shipped source catalogs before fallback or JSON key deduplication."""
import argparse
import json
from pathlib import Path
import re
import sys
import xml.etree.ElementTree as ET
from xml.sax.saxutils import escape

ROOT = Path(__file__).resolve().parents[1]
I18N = ROOT / "crates/rocx-i18n"


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate key {key}")
        result[key] = value
    return result


def flatten(node, prefix=""):
    for key, value in node.items():
        name = prefix + key
        if isinstance(value, dict):
            yield from flatten(value, name + ".")
        elif not name.startswith("_"):
            yield name, value


def load(folder, tag):
    path = I18N / folder / f"{tag}.json"
    try:
        data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)
        if folder == "locales" and data.get("_lang") != tag:
            raise ValueError("wrong _lang")
        return unique(flatten(data))
    except ValueError as exc:
        raise ValueError(f"{path}: {exc}") from exc


def placeholders(text):
    return set(re.findall(r"\{([A-Za-z_][A-Za-z_0-9.]*)(?=\}|,\s*plural,)", text))


def check_android(tag, desktop, common, sync):
    qualifier = {"en": "", "pt-PT": "-pt-rPT", "pt-BR": "-pt-rBR",
                 "zh-CN": "-zh-rCN", "he": "-iw", "id": "-in"}.get(tag, "-" + tag)
    path = ROOT / f"apps/rocx-android/app/src/main/res/values{qualifier}/languages.xml"
    expected = {
        "locale_interface": desktop.get("desktop.interfaceLanguage"),
        "locale_scope": desktop.get("proofing.languageScope"),
        "locale_selection": desktop.get("proofing.languageScopeSel"),
        "locale_document": desktop.get("proofing.languageScopeDoc"),
        "locale_find": desktop.get("findReplace.findTab"),
        "locale_title": desktop.get("styleInspector.language"),
        "locale_no_proof": desktop.get("proofing.doNotCheck"),
        "locale_apply": common.get("common.apply"),
        "locale_cancel": common.get("common.cancel"),
    }
    if sync and all(expected.values()):
        path.parent.mkdir(parents=True, exist_ok=True)
        lines = ["<resources>"]
        for name, value in expected.items():
            text = escape(value).replace("'", "\\'").replace('"', '\\"')
            lines.append(f'    <string name="{name}">{text}</string>')
        path.write_text("\n".join(lines + ["</resources>", ""]), encoding="utf-8")
    actual = unique((elem.attrib["name"], (elem.text or "").replace("\\'", "'").replace('\\"', '"'))
                    for elem in ET.parse(path).getroot())
    return [f"{path}: inconsistent Android label {name}"
            for name in expected.keys() | actual.keys() if expected.get(name) != actual.get(name)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["check", "coverage", "missing", "sync-android"])
    parser.add_argument("--locale")
    args = parser.parse_args()
    registry = (I18N / "src/catalog.rs").read_text(encoding="utf-8")
    tags = set(re.findall(r'^\s+\w+ "([a-zA-Z-]+)" "', registry, re.M))
    if args.locale and args.locale not in tags:
        parser.error("unregistered locale")
    android = ROOT / "apps/rocx-android/app/src/main/res/xml/locales_config.xml"
    android_tags = [next(iter(item.attrib.values())) for item in ET.parse(android).getroot()]
    if sorted(android_tags) != sorted(tags):
        sys.exit("Android locale list differs from Rust")
    errors = []
    for folder in ("locales", "desktop"):
        files = {path.stem for path in (I18N / folder).glob("*.json")}
        if files != tags:
            sys.exit(f"{folder}: unregistered or missing files {files ^ tags}")
        english = load(folder, "en")
        for tag in sorted(tags if not args.locale else [args.locale]):
            entries = load(folder, tag)
            if folder == "desktop":
                errors.extend(check_android(tag, entries, load("locales", tag), args.command == "sync-android"))
            same = 0
            for key in sorted(english.keys() | entries.keys()):
                value = entries.get(key)
                source = english.get(key)
                label = f"{folder}/{tag}: {key}"
                if not isinstance(value, str) or not value.strip() or source is None:
                    errors.append(f"{label}: missing, empty or unexpected")
                elif placeholders(value) != placeholders(source):
                    errors.append(f"{label}: inconsistent placeholders")
                elif ", plural," in source and (", plural," not in value or "other {" not in value):
                    errors.append(f"{label}: missing plural selector or default branch")
                elif key.startswith(("toolbar.export", "exportLoss.format.")) and (
                    re.search(r"\(\.[a-z]+\)$", source) and source.split("(.")[-1][:-1] not in value.lower()
                ):
                    errors.append(f"{label}: incorrect file extension")
                elif value == source and tag != "en":
                    same += 1
                    if args.command == "missing":
                        print(f"{label}: identical to English (review)")
            if args.command == "coverage":
                print(f"{folder}/{tag}: {len(entries)}/{len(english)} keys, {same} English matches")
    if errors:
        sys.exit("\n".join(errors))
    if args.command == "check":
        print(f"Catalog checks passed for {args.locale or str(len(tags)) + ' locales'}")


if __name__ == "__main__":
    main()
