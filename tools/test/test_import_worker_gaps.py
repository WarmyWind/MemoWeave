"""Unit tests for structured import parse gaps in workers/import/worker.py."""
from __future__ import annotations

import hashlib
import io
import json
from pathlib import Path
import sys
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "workers/import"))

import worker as import_worker  # noqa: E402


DEFAULT_LIMITS = json.loads(
    (ROOT / "specs/ingestion/format-limits.json").read_text(encoding="utf-8")
)


def _build_docx(
    *,
    external_links: int = 0,
    include_header: bool = False,
    include_footer: bool = False,
    include_footnote: bool = False,
    include_merged_table: bool = False,
    include_deleted: bool = False,
) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.writestr(
            "[Content_Types].xml",
            '<?xml version="1.0" encoding="UTF-8"?>'
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/>'
            "</Types>",
        )
        if external_links > 0:
            rels = "".join(
                f'<Relationship Id="rId{i + 10}" '
                'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" '
                f'Target="https://example.invalid/doc-{i}" TargetMode="External"/>'
                for i in range(external_links)
            )
            zf.writestr(
                "word/_rels/document.xml.rels",
                '<?xml version="1.0" encoding="UTF-8"?>'
                f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>',
            )
        if include_header:
            zf.writestr(
                "word/header1.xml",
                '<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>页眉标题</w:t></w:r></w:p></w:hdr>',
            )
        if include_footer:
            zf.writestr(
                "word/footer1.xml",
                '<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>第 1 页</w:t></w:r></w:p></w:ftr>',
            )
        if include_footnote:
            zf.writestr(
                "word/footnotes.xml",
                '<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:footnote w:id="1"><w:p><w:r><w:t>脚注说明</w:t></w:r></w:p></w:footnote></w:footnotes>',
            )
        table_xml = ""
        if include_merged_table:
            table_xml = (
                "<w:tbl>"
                "<w:tr><w:tc><w:tcPr><w:gridSpan w:val=\"2\"/></w:tcPr>"
                "<w:p><w:r><w:t>季度汇总表</w:t></w:r></w:p></w:tc></w:tr>"
                "<w:tr><w:tc><w:p><w:r><w:t>项目A</w:t></w:r></w:p></w:tc>"
                "<w:tc><w:p><w:r><w:t>1200.50</w:t></w:r></w:p></w:tc></w:tr>"
                "</w:tbl>"
            )
        del_xml = "<w:del><w:r><w:delText>旧草稿</w:delText></w:r></w:del>" if include_deleted else ""
        zf.writestr(
            "word/document.xml",
            '<?xml version="1.0" encoding="UTF-8"?>'
            '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
            "<w:body>"
            "<w:p><w:r><w:t>正文第一段：项目评审纪要。</w:t></w:r></w:p>"
            f"<w:p><w:r><w:t>正文第二段：参考链接说明。</w:t></w:r>{del_xml}</w:p>"
            f"{table_xml}"
            "</w:body>"
            "</w:document>",
        )
    return buf.getvalue()


def _build_xlsx(sheet_count: int, rows_per_sheet: int) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.writestr(
            "[Content_Types].xml",
            '<?xml version="1.0" encoding="UTF-8"?>'
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>',
        )
        sheets_xml = "".join(
            f'<sheet name="Sheet{i + 1}" sheetId="{i + 1}"/>'
            for i in range(sheet_count)
        )
        zf.writestr(
            "xl/workbook.xml",
            '<?xml version="1.0" encoding="UTF-8"?>'
            f'<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheets>{sheets_xml}</sheets></workbook>',
        )
        for i in range(sheet_count):
            rows = "".join(
                f'<row r="{r + 1}"><c t="inlineStr"><is><t>Sheet{i + 1}-Row{r + 1}-{"X" * 80}</t></is></c></row>'
                for r in range(rows_per_sheet)
            )
            zf.writestr(
                f"xl/worksheets/sheet{i + 1}.xml",
                '<?xml version="1.0" encoding="UTF-8"?>'
                f'<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>',
            )
    return buf.getvalue()


def _build_pptx(slide_count: int) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.writestr(
            "[Content_Types].xml",
            '<?xml version="1.0" encoding="UTF-8"?>'
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>',
        )
        zf.writestr(
            "ppt/presentation.xml",
            '<?xml version="1.0" encoding="UTF-8"?>'
            '<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"/>',
        )
        for i in range(1, slide_count + 1):
            zf.writestr(
                f"ppt/slides/slide{i}.xml",
                '<?xml version="1.0" encoding="UTF-8"?>'
                '<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" '
                'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">'
                f"<a:t>Slide {i} content {'Y' * 200}</a:t></p:sld>",
            )
    return buf.getvalue()


def _build_two_page_pdf_one_text_one_blank() -> bytes:
    """Builds a minimal valid 2-page PDF: page 1 has text, page 2 is blank."""
    objects = [
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n",
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>\nendobj\n",
        b"4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 7 0 R >>\nendobj\n",
        b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
    ]
    stream1 = b"BT /F1 14 Tf 20 100 Td (MemoWeave Page One) Tj ET\n"
    objects.append(
        f"6 0 obj\n<< /Length {len(stream1)} >>\nstream\n".encode("ascii")
        + stream1
        + b"endstream\nendobj\n"
    )
    objects.append(b"7 0 obj\n<< /Length 0 >>\nstream\n\nendstream\nendobj\n")

    out = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for obj in objects:
        offsets.append(len(out))
        out.extend(obj)
    xref_pos = len(out)
    out.extend(f"xref\n0 {len(offsets)}\n".encode("ascii"))
    out.extend(b"0000000000 65535 f \n")
    for off in offsets[1:]:
        out.extend(f"{off:010d} 00000 n \n".encode("ascii"))
    out.extend(
        f"trailer\n<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n".encode(
            "ascii"
        )
    )
    return bytes(out)


class ImportWorkerStructuredGapsTests(unittest.TestCase):
    def test_docx_extracts_body_and_emits_structured_gap_codes(self) -> None:
        raw = _build_docx(
            external_links=2,
            include_header=True,
            include_footer=True,
            include_footnote=True,
            include_merged_table=True,
            include_deleted=True,
        )
        units, gaps = import_worker.docx_units(raw, DEFAULT_LIMITS)
        texts = [u["text"] for u in units]
        self.assertIn("正文第一段：项目评审纪要。", texts)
        self.assertIn("正文第二段：参考链接说明。", texts)
        self.assertIn("季度汇总表", texts)
        self.assertIn("1200.50", texts)

        codes = [g.get("code") for g in gaps]
        self.assertIn("docx_external_link", codes)
        self.assertIn("docx_header_footer", codes)
        self.assertIn("docx_complex_table", codes)
        self.assertIn("docx_hidden_or_deleted", codes)
        for g in gaps:
            self.assertEqual(g["reason"], "unsupported")

        ext = next(g for g in gaps if g["code"] == "docx_external_link")
        self.assertIn("2", ext.get("detail", ""))

    def test_pdf_blank_page_emits_scanned_or_blank_code_with_page_number(self) -> None:
        raw = _build_two_page_pdf_one_text_one_blank()
        units, gaps = import_worker.pdf_units(raw, DEFAULT_LIMITS)
        self.assertEqual(len(units), 1)
        self.assertEqual(units[0]["unit"], {"kind": "pdf_page", "page_one_based": 1})
        self.assertIn("MemoWeave Page One", units[0]["text"])

        self.assertEqual(len(gaps), 1)
        self.assertEqual(gaps[0]["reason"], "unsupported")
        self.assertEqual(gaps[0]["code"], "scanned_or_blank_pdf_page")
        self.assertEqual(gaps[0]["unit"], {"kind": "pdf_page", "page_one_based": 2})
        self.assertEqual(gaps[0]["detail"], "第 2 页")

    def test_xlsx_and_pptx_truncation_emit_valid_reason_and_code(self) -> None:
        tight_limits = dict(DEFAULT_LIMITS, text_utf8_bytes=4500)
        xlsx_bytes = _build_xlsx(sheet_count=5, rows_per_sheet=15)
        units, gaps = import_worker.xlsx_units(xlsx_bytes, tight_limits)
        self.assertEqual(len(units), 1)
        self.assertEqual(len(gaps), 1)
        self.assertEqual(gaps[0]["reason"], "unsupported")
        self.assertEqual(gaps[0]["code"], "truncated_size_limit")

        pptx_bytes = _build_pptx(slide_count=10)
        p_units, p_gaps = import_worker.pptx_units(pptx_bytes, tight_limits)
        self.assertEqual(len(p_units), 1)
        self.assertEqual(len(p_gaps), 1)
        self.assertEqual(p_gaps[0]["reason"], "unsupported")
        self.assertEqual(p_gaps[0]["code"], "truncated_size_limit")

    def test_import_runtime_pin_matches_worker_py(self) -> None:
        manifest = json.loads(
            (ROOT / "specs/ingestion/import-runtime.json").read_text(encoding="utf-8")
        )
        entry = next(
            f
            for f in manifest["files"]
            if f["root"] == "workspace" and f["path"] == "workers/import/worker.py"
        )
        raw = (ROOT / "workers/import/worker.py").read_bytes()
        self.assertEqual(entry["bytes"], len(raw))
        self.assertEqual(entry["sha256"], hashlib.sha256(raw).hexdigest())


if __name__ == "__main__":
    unittest.main()
