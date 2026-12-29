#!/usr/bin/env python3
"""Generate deterministic synthetic DOCX/directory fixtures for Rocx UX testing.

Writes strictly into --out (never modifies repository files or ../rocx-data).
"""
from __future__ import annotations

import argparse
import pathlib
import struct
import zlib
import zipfile

WML_NS = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
R_NS = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
REL_NS = "http://schemas.openxmlformats.org/package/2006/relationships"
CT_NS = "http://schemas.openxmlformats.org/package/2006/content-types"
WP_NS = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
A_NS = "http://schemas.openxmlformats.org/drawingml/2006/main"
PIC_NS = "http://schemas.openxmlformats.org/drawingml/2006/picture"


def make_portrait_png(width: int = 80, height: int = 120) -> bytes:
    """Create a tiny valid RGB PNG (solid teal gradient with border)."""
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        for x in range(width):
            if x < 4 or x >= width - 4 or y < 4 or y >= height - 4:
                raw.extend((30, 50, 70))
            else:
                raw.extend((40 + (x * 120) // width, 110 + (y * 100) // height, 170))

    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b"")


def write_docx(path: pathlib.Path, parts: dict[str, bytes]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for name in sorted(parts):
            info = zipfile.ZipInfo(name, date_time=(2026, 12, 29, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            zf.writestr(info, parts[name])


def base_styles() -> bytes:
    return f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}">
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
</w:styles>""".encode("utf-8")


def core_xml(creator: str, company: str = "Acme Example Corp") -> bytes:
    return f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
  xmlns:dc="http://purl.org/dc/elements/1.1/"
  xmlns:dcterms="http://purl.org/dc/terms/"
  xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <dc:title>UX Study Sample</dc:title>
  <dc:creator>{creator}</dc:creator>
  <cp:lastModifiedBy>{creator}</cp:lastModifiedBy>
  <dc:description>Synthetic test document ({company})</dc:description>
  <dcterms:created xsi:type="dcterms:W3CDTF">2026-12-01T10:00:00Z</dcterms:created>
  <dcterms:modified xsi:type="dcterms:W3CDTF">2026-12-28T15:30:00Z</dcterms:modified>
</cp:coreProperties>""".encode("utf-8")


def app_xml(company: str = "Acme Example Corp") -> bytes:
    return f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">
  <Application>Synthetic Fixture Generator</Application>
  <Company>{company}</Company>
</Properties>""".encode("utf-8")


def build_review_sample(out_path: pathlib.Path) -> None:
    ct = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="{CT_NS}">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
  <Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>
  <Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/>
  <Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/>
  <Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/>
  <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
  <Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>
</Types>""".encode("utf-8")
    root_rels = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{REL_NS}">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/>
</Relationships>""".encode("utf-8")
    doc_rels = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{REL_NS}">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>
  <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
  <Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>
  <Relationship Id="rId6" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/portrait.png"/>
</Relationships>""".encode("utf-8")
    doc = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Quarterly Review Sample</w:t></w:r></w:p>
    <w:p>
      <w:commentRangeStart w:id="0"/>
      <w:r><w:t xml:space="preserve">Body occurrence of TARGET_TERM and </w:t></w:r>
      <w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r>
      <w:del w:id="1" w:author="Alice" w:date="2026-12-20T09:00:00Z"><w:r><w:delText>deprecated clause </w:delText></w:r></w:del>
      <w:ins w:id="2" w:author="Bob" w:date="2026-12-21T10:00:00Z"><w:r><w:t>updated clause</w:t></w:r></w:ins>
      <w:r><w:t xml:space="preserve">. Secret token: </w:t></w:r>
      <w:commentRangeStart w:id="1"/>
      <w:r><w:t>CONFIDENTIAL_REDACT_9942</w:t></w:r>
      <w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r>
      <w:r><w:footnoteReference w:id="1"/></w:r>
    </w:p>
    <w:tbl>
      <w:tblPr><w:tblW w:w="5000" w:type="pct"/></w:tblPr>
      <w:tr><w:tc><w:p><w:r><w:t>Metric</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Value</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:p><w:r><w:t>Target</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>TARGET_TERM</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">
      <wp:extent cx="762000" cy="1143000"/><wp:docPr id="1" name="Portrait"/>
      <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
        <pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="portrait.png"/><pic:cNvPicPr/></pic:nvPicPr>
          <pic:blipFill><a:blip r:embed="rId6"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
          <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="762000" cy="1143000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>
        </pic:pic>
      </a:graphicData></a:graphic>
    </wp:inline></w:drawing></w:r></w:p>
    <w:p><w:pPr><w:sectPr>
      <w:headerReference w:type="default" r:id="rId4"/>
      <w:pgSz w:w="12240" w:h="15840"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>
      <w:cols w:num="1" w:space="720"/>
    </w:sectPr></w:pPr></w:p>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Section Two (A4 Two-Column)</w:t></w:r></w:p>
    <w:p><w:r><w:t>Section two carries custom A4 margins and two columns. Editing only orientation must preserve them.</w:t></w:r></w:p>
    <w:sectPr>
      <w:pgSz w:w="11906" w:h="16838"/>
      <w:pgMar w:top="900" w:right="880" w:bottom="1200" w:left="1100" w:header="720" w:footer="720" w:gutter="120"/>
      <w:cols w:num="2" w:space="360" w:sep="1"/>
    </w:sectPr>
  </w:body>
</w:document>""".encode("utf-8")
    comments = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:comments xmlns:w="{WML_NS}">
  <w:comment w:id="0" w:author="Alice" w:date="2026-12-20T09:05:00Z"><w:p><w:r><w:t>Alice comment mentioning TARGET_TERM.</w:t></w:r></w:p></w:comment>
  <w:comment w:id="1" w:author="Bob" w:date="2026-12-21T10:15:00Z"><w:p><w:r><w:t>Bob comment: check redaction before release.</w:t></w:r></w:p></w:comment>
</w:comments>""".encode("utf-8")
    header = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header copy of TARGET_TERM</w:t></w:r></w:p></w:hdr>""".encode("utf-8")
    footnotes = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:footnotes xmlns:w="{WML_NS}">
  <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
  <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
  <w:footnote w:id="1"><w:p><w:r><w:t>Footnote copy of TARGET_TERM.</w:t></w:r></w:p></w:footnote>
</w:footnotes>""".encode("utf-8")
    settings = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>""".encode("utf-8")
    write_docx(out_path, {
        "[Content_Types].xml": ct,
        "_rels/.rels": root_rels,
        "word/_rels/document.xml.rels": doc_rels,
        "word/document.xml": doc,
        "word/styles.xml": base_styles(),
        "word/settings.xml": settings,
        "word/comments.xml": comments,
        "word/header1.xml": header,
        "word/footnotes.xml": footnotes,
        "word/media/portrait.png": make_portrait_png(),
        "docProps/core.xml": core_xml("Jane Doe"),
        "docProps/app.xml": app_xml(),
    })


def build_simple_docx(out_path: pathlib.Path, paragraphs: list[tuple[str, str]], author: str = "Jane Doe") -> None:
    ct = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="{CT_NS}">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
  <Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>
  <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
</Types>""".encode("utf-8")
    root_rels = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{REL_NS}">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
</Relationships>""".encode("utf-8")
    doc_rels = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{REL_NS}">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
</Relationships>""".encode("utf-8")
    body = []
    for style, text in paragraphs:
        ppr = f'<w:pPr><w:pStyle w:val="{style}"/></w:pPr>' if style else ""
        body.append(f'<w:p>{ppr}<w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>')
    body.append('<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>')
    doc = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body>{"".join(body)}</w:body></w:document>'.encode("utf-8")
    settings = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>'.encode("utf-8")
    write_docx(out_path, {
        "[Content_Types].xml": ct,
        "_rels/.rels": root_rels,
        "word/_rels/document.xml.rels": doc_rels,
        "word/document.xml": doc,
        "word/styles.xml": base_styles(),
        "word/settings.xml": settings,
        "docProps/core.xml": core_xml(author),
    })


def generate_all(out_dir: pathlib.Path) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    build_review_sample(out_dir / "review-sample.docx")
    build_simple_docx(out_dir / "merge-base.docx", [
        ("Heading1", "Shared Project Plan"),
        ("", "Deadline: 15 March 2027."),
        ("", "Budget stays unchanged."),
    ], "Base Author")
    build_simple_docx(out_dir / "merge-ours.docx", [
        ("Heading1", "Shared Project Plan"),
        ("", "Deadline: 22 March 2027."),
        ("", "Budget stays unchanged. Added QA review step."),
    ], "Your Name")
    build_simple_docx(out_dir / "merge-theirs.docx", [
        ("Heading1", "Shared Project Plan"),
        ("", "Deadline: 29 March 2027."),
        ("", "Budget stays unchanged."),
    ], "Colleague Name")
    chapters = []
    for idx in range(1, 6):
        chapters.append(("Heading1", f"Chapter {idx}: Overview"))
        for p in range(1, 6):
            chapters.append(("", f"Synthetic paragraph {p} in chapter {idx} for master document split testing. " * 4))
    build_simple_docx(out_dir / "master-split.docx", chapters, "Split Author")
    batch_out = out_dir / "batch-out"
    batch_out.mkdir(parents=True, exist_ok=True)
    (batch_out / "review-sample.md").write_text("existing-content\n", encoding="utf-8")
    (batch_out / "review-sample.txt").mkdir(parents=True, exist_ok=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=pathlib.Path, required=True, help="Output directory outside the repository")
    args = parser.parse_args()
    generate_all(args.out.resolve())
    print(f"Generated UX usability fixtures in {args.out.resolve()}")


if __name__ == "__main__":
    main()
