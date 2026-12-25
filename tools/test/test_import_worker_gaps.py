"""Unit tests for structured import parse gaps in workers/import/worker.py."""
from __future__ import annotations

import hashlib
import io
import json
from pathlib import Path
import struct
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


def _forge_zip_uncompressed_sizes(raw_zip: bytes, forged_sizes: dict[str, int]) -> bytes:
    """Overwrites uncompressed_size in BOTH Local File Headers and Central Directory."""
    data = bytearray(raw_zip)
    with zipfile.ZipFile(io.BytesIO(raw_zip), "r") as zf:
        infos = list(zf.infolist())
    # Patch local file headers (signature PK\x03\x04, uncompressed size at +22..+26).
    for info in infos:
        if info.filename in forged_sizes:
            off = info.header_offset
            assert data[off : off + 4] == b"PK\x03\x04"
            struct.pack_into("<I", data, off + 22, forged_sizes[info.filename])
    # Patch central directory headers (signature PK\x01\x02, uncompressed size at +24..+28).
    pos = data.find(b"PK\x01\x02")
    while pos != -1:
        name_len, extra_len, comment_len = struct.unpack_from("<HHH", data, pos + 28)
        name = bytes(data[pos + 46 : pos + 46 + name_len]).decode("utf-8")
        if name in forged_sizes:
            struct.pack_into("<I", data, pos + 24, forged_sizes[name])
        next_off = pos + 46 + name_len + extra_len + comment_len
        pos = data.find(b"PK\x01\x02", next_off)
    return bytes(data)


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

    def test_forged_zip_header_bomb_rejected_by_actual_stream_ratio_and_budget(self) -> None:
        # 1. Forged small file_size whose actual DEFLATE expansion violates docx_expansion_ratio.
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
            zf.writestr(
                "[Content_Types].xml",
                '<?xml version="1.0" encoding="UTF-8"?>'
                '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>',
            )
            bomb_xml = (
                '<?xml version="1.0" encoding="UTF-8"?>'
                '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
                f"<w:body><w:p><w:r><w:t>{'A' * 600_000}</w:t></w:r></w:p></w:body>"
                "</w:document>"
            )
            zf.writestr("word/document.xml", bomb_xml)
        forged_ratio_docx = _forge_zip_uncompressed_sizes(
            buf.getvalue(), {"word/document.xml": 16}
        )
        with self.assertRaises(ValueError) as ctx:
            import_worker.docx_units(forged_ratio_docx, DEFAULT_LIMITS)
        self.assertEqual(str(ctx.exception), "docx_expansion_limit")

        # 2. Forged small file_size across two members whose cumulative actual bytes exceed expanded_docx_bytes.
        buf2 = io.BytesIO()
        with zipfile.ZipFile(buf2, "w", zipfile.ZIP_DEFLATED) as zf:
            zf.writestr(
                "[Content_Types].xml",
                '<?xml version="1.0" encoding="UTF-8"?>'
                '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>',
            )
            zf.writestr(
                "xl/workbook.xml",
                '<?xml version="1.0" encoding="UTF-8"?>'
                '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
                '<sheets><sheet name="S1" sheetId="1"/><sheet name="S2" sheetId="2"/></sheets>'
                "</workbook>",
            )
            big_row = (
                '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
                f'<sheetData><row r="1"><c t="inlineStr"><is><t>{"B" * 35_000}</t></is></c></row></sheetData>'
                "</worksheet>"
            )
            zf.writestr("xl/worksheets/sheet1.xml", big_row)
            zf.writestr("xl/worksheets/sheet2.xml", big_row)
        forged_budget_xlsx = _forge_zip_uncompressed_sizes(
            buf2.getvalue(),
            {"xl/worksheets/sheet1.xml": 16, "xl/worksheets/sheet2.xml": 16},
        )
        tight_budget = dict(
            DEFAULT_LIMITS, expanded_docx_bytes=50_000, docx_expansion_ratio=10_000
        )
        with self.assertRaises(ValueError) as ctx2:
            import_worker.xlsx_units(forged_budget_xlsx, tight_budget)
        self.assertEqual(str(ctx2.exception), "docx_expansion_limit")

        # 3. Same forged-header protection on pptx_units.
        buf3 = io.BytesIO()
        with zipfile.ZipFile(buf3, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
            zf.writestr(
                "[Content_Types].xml",
                '<?xml version="1.0" encoding="UTF-8"?>'
                '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>',
            )
            zf.writestr(
                "ppt/presentation.xml",
                '<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"/>',
            )
            zf.writestr(
                "ppt/slides/slide1.xml",
                '<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" '
                'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">'
                f"<a:t>{'C' * 600_000}</a:t></p:sld>",
            )
        forged_pptx = _forge_zip_uncompressed_sizes(
            buf3.getvalue(), {"ppt/slides/slide1.xml": 16}
        )
        with self.assertRaises(ValueError) as ctx3:
            import_worker.pptx_units(forged_pptx, DEFAULT_LIMITS)
        self.assertEqual(str(ctx3.exception), "docx_expansion_limit")

    def test_printer_settings_bin_allowed_while_active_content_still_rejected(self) -> None:
        # Clean XLSX with xl/printerSettings/printerSettings1.bin
        xlsx_buf = io.BytesIO()
        with zipfile.ZipFile(xlsx_buf, "w", zipfile.ZIP_DEFLATED) as zf:
            with zipfile.ZipFile(io.BytesIO(_build_xlsx(1, 2)), "r") as src:
                for item in src.infolist():
                    zf.writestr(item, src.read(item))
            zf.writestr("xl/printerSettings/printerSettings1.bin", b"\x00\x01\x02DEVMODE")
        x_units, x_gaps = import_worker.xlsx_units(xlsx_buf.getvalue(), DEFAULT_LIMITS)
        self.assertEqual(len(x_units), 1)
        self.assertEqual(x_gaps, [])

        # Clean DOCX with word/printerSettings/printerSettings1.bin (mixed case)
        docx_buf = io.BytesIO()
        with zipfile.ZipFile(docx_buf, "w", zipfile.ZIP_DEFLATED) as zf:
            with zipfile.ZipFile(io.BytesIO(_build_docx()), "r") as src:
                for item in src.infolist():
                    zf.writestr(item, src.read(item))
            zf.writestr("word/PrinterSettings/printerSettings1.BIN", b"\x00\x01\x02DEVMODE")
        d_units, d_gaps = import_worker.docx_units(docx_buf.getvalue(), DEFAULT_LIMITS)
        self.assertTrue(any("项目评审纪要" in u["text"] for u in d_units))
        self.assertEqual(d_gaps, [])

        # Dangerous members MUST still be rejected with docx_active_content
        for bad_member, base_bytes, parser_fn in [
            ("word/vbaProject.bin", _build_docx(), import_worker.docx_units),
            ("xl/activeX/activeX1.bin", _build_xlsx(1, 1), import_worker.xlsx_units),
            ("word/embeddings/oleObject1.bin", _build_docx(), import_worker.docx_units),
            ("word/embeddings/embedded.xlsx", _build_docx(), import_worker.docx_units),
            ("word/macro.vba", _build_docx(), import_worker.docx_units),
            ("word/unknown.bin", _build_docx(), import_worker.docx_units),
            ("word/printerSettings/vbaProject.bin", _build_docx(), import_worker.docx_units),
        ]:
            bad_buf = io.BytesIO()
            with zipfile.ZipFile(bad_buf, "w", zipfile.ZIP_DEFLATED) as zf:
                with zipfile.ZipFile(io.BytesIO(base_bytes), "r") as src:
                    for item in src.infolist():
                        zf.writestr(item, src.read(item))
                zf.writestr(bad_member, b"payload")
            with self.assertRaises(ValueError, msg=f"expected rejection for {bad_member}") as ctx:
                parser_fn(bad_buf.getvalue(), DEFAULT_LIMITS)
            self.assertEqual(str(ctx.exception), "docx_active_content")

    def test_docx_complex_table_gap_deduplicated_once_per_table(self) -> None:
        buf = io.BytesIO()
        merged_rows = "".join(
            f'<w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr>'
            f"<w:p><w:r><w:t>合并单元格-{i}</w:t></w:r></w:p></w:tc></w:tr>"
            for i in range(20)
        )
        with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
            zf.writestr(
                "[Content_Types].xml",
                '<?xml version="1.0" encoding="UTF-8"?>'
                '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>',
            )
            zf.writestr(
                "word/document.xml",
                '<?xml version="1.0" encoding="UTF-8"?>'
                '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
                f"<w:body><w:tbl>{merged_rows}</w:tbl></w:body>"
                "</w:document>",
            )
        units, gaps = import_worker.docx_units(buf.getvalue(), DEFAULT_LIMITS)
        self.assertEqual(len(units), 20)
        complex_gaps = [g for g in gaps if g.get("code") == "docx_complex_table"]
        self.assertEqual(len(complex_gaps), 1)
        self.assertEqual(complex_gaps[0]["detail"], "第 1 个表格")

    def test_docx_extracts_text_inside_sdt_content_controls(self) -> None:
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
            zf.writestr(
                "[Content_Types].xml",
                '<?xml version="1.0" encoding="UTF-8"?>'
                '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>',
            )
            zf.writestr(
                "word/document.xml",
                '<?xml version="1.0" encoding="UTF-8"?>'
                '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
                "<w:body>"
                "<w:sdt><w:sdtContent>"
                "<w:p><w:r><w:t>内容控件主段落</w:t></w:r></w:p>"
                "<w:sdt><w:sdtContent>"
                "<w:p><w:r><w:t>嵌套内容控件段落</w:t></w:r></w:p>"
                "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>控件内表格单元格</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"
                "</w:sdtContent></w:sdt>"
                "</w:sdtContent></w:sdt>"
                "</w:body>"
                "</w:document>",
            )
        units, gaps = import_worker.docx_units(buf.getvalue(), DEFAULT_LIMITS)
        texts = [u["text"] for u in units]
        self.assertEqual(texts, ["内容控件主段落", "嵌套内容控件段落", "控件内表格单元格"])
        self.assertEqual(gaps, [])

    def test_text_units_decodes_utf16le_and_utf16be_with_bom_and_rejects_binary(self) -> None:
        sample = "MemoWeave 织记 UTF-16 测试\r\n第二行内容"
        le_bytes = b"\xff\xfe" + sample.encode("utf-16-le")
        be_bytes = b"\xfe\xff" + sample.encode("utf-16-be")

        le_units, le_gaps = import_worker.text_units(le_bytes)
        self.assertEqual(le_gaps, [])
        self.assertEqual(le_units[0]["text"], sample)
        self.assertFalse(le_units[0]["text"].startswith("\ufeff"))

        be_units, be_gaps = import_worker.text_units(be_bytes)
        self.assertEqual(be_gaps, [])
        self.assertEqual(be_units[0]["text"], sample)
        self.assertFalse(be_units[0]["text"].startswith("\ufeff"))

        with self.assertRaises(ValueError) as ctx:
            import_worker.text_units(b"ELF\x00\x01\x02\x00binary")
        self.assertEqual(str(ctx.exception), "binary_not_text")

    def test_corrupted_archive_and_malformed_xml_emit_granular_safe_error_codes(self) -> None:
        # 1. Corrupted ZIP bytes -> archive_corrupted (never raw traceback or source bytes)
        with self.assertRaises(zipfile.BadZipFile) as z_ctx:
            import_worker.docx_units(b"NOT_A_VALID_ZIP_SECRET_CONTENT_12345", DEFAULT_LIMITS)
        self.assertEqual(import_worker._classify_parse_error(z_ctx.exception), "archive_corrupted")

        # 2. Malformed XML inside valid DOCX container -> xml_malformed
        bad_xml_buf = io.BytesIO()
        with zipfile.ZipFile(bad_xml_buf, "w", zipfile.ZIP_DEFLATED) as zf:
            zf.writestr(
                "[Content_Types].xml",
                '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>',
            )
            zf.writestr("word/document.xml", "<w:document><w:body><unclosed_secret_tag>")
        try:
            import_worker.docx_units(bad_xml_buf.getvalue(), DEFAULT_LIMITS)
            self.fail("Expected XMLSyntaxError for malformed XML")
        except Exception as exc:
            self.assertEqual(import_worker._classify_parse_error(exc), "xml_malformed")

        # 3. Unknown exceptions still map safely to parse_failed without leaking message
        self.assertEqual(
            import_worker._classify_parse_error(RuntimeError("sensitive user document text")),
            "parse_failed",
        )


if __name__ == "__main__":
    unittest.main()
