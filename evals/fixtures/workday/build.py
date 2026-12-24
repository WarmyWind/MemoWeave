"""Build and inspect an offline import corpus from the workday scenario and Windows voices."""

import argparse
from collections import Counter
import csv
import ctypes
from dataclasses import asdict, dataclass
import hashlib
import json
from math import gcd
from pathlib import Path
import subprocess
import tempfile
import textwrap
import zipfile

import av
from docx import Document
from docx.shared import Pt
import numpy as np
from PIL import Image, ImageDraw, ImageFont
import pypdfium2 as pdf
from scipy.signal import butter, resample_poly, sosfilt
import soundfile as sf

from scenarios import DOCUMENTS, RECORDINGS, SCREENS, SPEAKERS


HERE = Path(__file__).resolve().parent
FONT_DIRECTORY = Path("C:/Windows/Fonts")
IMPORT_DIRECTORY = "导入资料"
SCENARIO_NAME = "澄湾协作·双周项目样本"


@dataclass
class FileEntry:
    id: str
    path: str
    title: str
    business_date: str | None
    format: str
    bytes: int
    sha256: str
    media: dict


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def location(root, folder, identifier, date, title, extension):
    return root / directory_for(folder) / f"{date or '日期未知'}_{identifier}_{title}.{extension}"


def directory_for(folder):
    return Path(IMPORT_DIRECTORY) / folder


def paragraphs_for(identifier, date, paragraphs):
    return [f"资料编号 {identifier} | {SCENARIO_NAME}", f"业务日期：{date or '未提供'}（北京时间）", *paragraphs]


def write_docx(path, title, paragraphs, table):
    output = Document()
    output.core_properties.title = title
    output.core_properties.author = "MemoWeave fictional workday fixture"
    output.styles["Normal"].font.name = "Microsoft YaHei"
    output.styles["Normal"].font.size = Pt(11)
    output.add_heading(title, 0)
    for paragraph in paragraphs:
        output.add_paragraph(paragraph)
    if table:
        grid = output.add_table(rows=len(table), cols=len(table[0]))
        grid.style = "Table Grid"
        for cells, row in zip(grid.rows, table):
            for cell, value in zip(cells.cells, row):
                cell.text = value
    output.save(path)


def write_pdf(path, title, paragraphs, table):
    raw = pdf.raw
    document = pdf.PdfDocument.new()
    font_bytes = (FONT_DIRECTORY / "simhei.ttf").read_bytes()
    buffer = (ctypes.c_ubyte * len(font_bytes)).from_buffer_copy(font_bytes)
    font = raw.FPDFText_LoadFont(document, buffer, len(font_bytes), raw.FPDF_FONT_TRUETYPE, True)
    if not font:
        raise RuntimeError("PDF font unavailable")
    page = document.new_page(595, 842)

    def line(value, x, y, size, color):
        obj = raw.FPDFPageObj_CreateTextObj(document, font, size)
        encoded = ctypes.create_string_buffer(value.encode("utf-16-le") + b"\0\0")
        if not raw.FPDFText_SetText(obj, ctypes.cast(encoded, raw.FPDF_WIDESTRING)):
            raise RuntimeError(f"PDF line could not be written: {value}")
        raw.FPDFPageObj_SetFillColor(obj, *color, 255)
        raw.FPDFPageObj_Transform(obj, 1, 0, 0, 1, x, y)
        raw.FPDFPage_InsertObject(page, obj)

    line("澄湾协作 / 项目资料", 48, 797, 11, (57, 104, 132))
    line(title, 48, 755, 24, (21, 46, 67))
    y = 714
    for paragraph in paragraphs:
        for value in textwrap.wrap(paragraph, width=36):
            line(value, 48, y, 13, (39, 57, 71))
            y -= 21
        y -= 9
    if table:
        y -= 12
        for index, row in enumerate(table):
            for col, value in enumerate(row):
                line(value, 48 + col * 156, y, 12, (41, 102, 134) if index == 0 else (39, 57, 71))
            y -= 27
    if y < 58:
        raise RuntimeError("PDF fixture content exceeded one page")
    line("导入评审资料 · 业务数据为虚构", 48, 49, 10, (85, 107, 122))
    page.gen_content()
    document.save(path)
    page.close()
    raw.FPDFFont_Close(font)
    document.close()


def write_text(path, title, paragraphs, table):
    markdown = path.suffix == ".md"
    lines = ["# " + title if markdown else title, "", "\n\n".join(paragraphs)]
    if table:
        lines.append("")
        for index, row in enumerate(table):
            lines.append("| " + " | ".join(row) + " |" if markdown else "　".join(row))
            if markdown and index == 0:
                lines.append("| " + " | ".join(["---"] * len(row)) + " |")
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def write_screen(path, identifier, date, title, subtitle, rows, footer):
    image = Image.new("RGB", (1280, 790), "#edf3f8")
    canvas = ImageDraw.Draw(image)
    font_file = FONT_DIRECTORY / "msyh.ttc"

    def label(position, text, size, color):
        canvas.text(position, text, font=ImageFont.truetype(str(font_file), size), fill=color)

    canvas.rectangle((0, 0, 1280, 88), fill="#193852")
    label((40, 22), "澄湾协作  ·  工作台", 30, "#ffffff")
    label((1018, 26), f"{date}  {identifier}", 20, "#cbd9e6")
    label((52, 128), title.replace("_", " · "), 41, "#17364e")
    label((53, 190), subtitle, 24, "#526e86")
    canvas.rounded_rectangle((48, 260, 1232, 668), radius=22, fill="#ffffff", outline="#cddbe8", width=2)
    label((85, 287), "检查事项", 21, "#526e86")
    label((466, 287), "当前记录", 21, "#526e86")
    label((966, 287), "状态", 21, "#526e86")
    for index, row in enumerate(rows):
        y = 338 + index * 71
        canvas.line((82, y - 10, 1196, y - 10), fill="#e2e9f1", width=2)
        label((85, y + 5), row[0], 25, "#233f54")
        label((466, y + 5), row[1], 28, "#193852")
        complete = row[2] in {"已通过", "必填", "含税"}
        canvas.rounded_rectangle((957, y, 1148, y + 51), radius=11, fill="#e3f2e9" if complete else "#fbefdc")
        label((973, y + 10), row[2], 23, "#23664a" if complete else "#774819")
    label((52, 701), footer, 23, "#435f76")
    options = {"quality": 91} if path.suffix == ".jpg" else {}
    image.save(path, **options)


def synthesize(work):
    requests = [
        {"id": f"{identifier}-{index:02}", "voice": SPEAKERS[speaker], "text": text}
        for _, identifier, _, _, _, _, utterances in RECORDINGS
        for index, (speaker, text) in enumerate(utterances, start=1)
    ]
    request_path = work / "utterances.json"
    request_path.write_text(json.dumps(requests, ensure_ascii=False), encoding="utf-8")
    subprocess.run(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File",
         str(HERE / "synthesize.ps1"), "-Requests", str(request_path), "-OutputDirectory", str(work)],
        check=True, timeout=240, creationflags=subprocess.CREATE_NO_WINDOW,
    )


def write_recording(path, identifier, shape, utterances, work):
    rate = 48_000 if path.suffix == ".ogg" else 24_000 if shape == "stereo" else 16_000
    channels = 2 if shape == "stereo" else 1
    start = int(rate * .25)
    parts = [np.zeros((channels, start), np.float32)]
    timeline = []
    for index, (speaker, text) in enumerate(utterances, start=1):
        samples, input_rate = sf.read(work / f"{identifier}-{index:02}.wav", dtype="float32")
        common = gcd(rate, input_rate)
        samples = resample_poly(samples, rate // common, input_rate // common)
        if shape == "phone":
            band = butter(3, (270, 3350), btype="bandpass", fs=rate, output="sos")
            samples = sosfilt(band, samples)
        samples = (samples * (.69 / np.max(np.abs(samples)))).astype(np.float32)
        if channels == 2:
            left, right = (.97, .57) if index % 2 else (.57, .97)
            parts.append(np.stack([samples * left, samples * right]))
        else:
            parts.append(samples.reshape(1, -1))
        timeline.append({
            "speaker": speaker, "text": text,
            "start_ms": round(start * 1000 / rate), "end_ms": round((start + len(samples)) * 1000 / rate),
        })
        gap = int(rate * (.33 if shape == "phone" else .52))
        parts.append(np.zeros((channels, gap), np.float32))
        start += len(samples) + gap
    audio = np.concatenate(parts, axis=1)
    if shape in {"phone", "room", "stereo"}:
        noise = np.random.default_rng(int(identifier[2:])).normal(0, .003 if shape == "phone" else .0014, audio.shape)
        audio = (audio + noise).astype(np.float32)
    if path.suffix in {".wav", ".flac"}:
        sf.write(path, audio.T, rate, subtype="PCM_16")
    else:
        codec, container = ("libmp3lame", "mp3") if path.suffix == ".mp3" else ("libopus", "ogg")
        with av.open(str(path), "w", format=container) as output:
            stream = output.add_stream(codec, rate)
            stream.layout = "mono"
            stream.bit_rate = 48_000
            frame = av.AudioFrame.from_ndarray(audio, format="fltp", layout="mono")
            frame.sample_rate = rate
            for packet in stream.encode(frame):
                output.mux(packet)
            for packet in stream.encode(None):
                output.mux(packet)
    with av.open(str(path)) as decoded:
        actual_rate = decoded.streams.audio[0].codec_context.sample_rate
        actual_channels = decoded.streams.audio[0].codec_context.channels
        actual_samples = sum(frame.samples for frame in decoded.decode(audio=0))
    seconds = round(actual_samples / actual_rate, 2)
    if actual_channels != channels or abs(seconds - len(audio[0]) / rate) > .15:
        raise RuntimeError(f"Audio round-trip mismatch: {path.name}")
    if shape == "dry" and not 8 <= seconds <= 30:
        raise RuntimeError(f"Single-speaker fixture outside 8 to 30 seconds: {path.name}")
    return {"duration_seconds": seconds, "sample_rate": actual_rate, "channels": actual_channels,
            "synthetic": True, "sound_profile": shape, "utterances": timeline}


def describe(root, path, identifier, date, title, media):
    return FileEntry(identifier, path.relative_to(root).as_posix(), title, date, path.suffix[1:],
                     path.stat().st_size, sha(path), media)


def create_corpus(root, work):
    entries = []
    for folder, identifier, kind, date, title, paragraphs, table in DOCUMENTS:
        path = location(root, folder, identifier, date, title, kind)
        path.parent.mkdir(parents=True, exist_ok=True)
        body = paragraphs_for(identifier, date, paragraphs)
        if kind == "docx":
            write_docx(path, title, body, table)
            reopened = Document(path)
            assert identifier in " ".join(p.text for p in reopened.paragraphs)
            assert bool(reopened.tables) == bool(table)
        elif kind == "pdf":
            write_pdf(path, title, body, table)
            with pdf.PdfDocument(path) as reopened:
                assert identifier in reopened[0].get_textpage().get_text_bounded()
        else:
            write_text(path, title, body, table)
            assert identifier in path.read_text(encoding="utf-8")
        entries.append(describe(root, path, identifier, date, title, {"kind": "document"}))
    for folder, identifier, kind, date, title, subtitle, rows, footer in SCREENS:
        path = location(root, folder, identifier, date, title, kind)
        path.parent.mkdir(parents=True, exist_ok=True)
        write_screen(path, identifier, date, title, subtitle, rows, footer)
        with Image.open(path) as checked:
            assert checked.size == (1280, 790)
            checked.verify()
        entries.append(describe(root, path, identifier, date, title,
                                {"kind": "screenshot", "visible_rows": rows, "footer": footer}))
    synthesize(work)
    for folder, identifier, kind, date, title, shape, turns in RECORDINGS:
        path = location(root, folder, identifier, date, title, kind)
        media = write_recording(path, identifier, shape, turns, work)
        entries.append(describe(root, path, identifier, date, title, {"kind": "audio", **media}))
    return sorted(entries, key=lambda entry: entry.path)


def write_guide(root, entries):
    count = Counter(entry.format for entry in entries)
    time = round(sum(entry.media.get("duration_seconds", 0) for entry in entries), 1)
    kinds = Counter(entry.media["kind"] for entry in entries)
    guide = (HERE / "guide.md").read_text(encoding="utf-8").replace(
        "{{stats}}", f"共 {len(entries)} 个导入文件，{kinds['document']} 份文档、"
        f"{kinds['screenshot']} 张截图和 {kinds['audio']} 段音频，音频合计 {time:g} 秒。")
    (root / "导入说明和验收对照.md").write_text(guide, encoding="utf-8")
    with (root / "文件清单.csv").open("w", encoding="utf-8-sig", newline="") as stream:
        rows = csv.writer(stream)
        rows.writerow(["编号", "业务日期", "标题", "格式", "相对路径", "字节数", "SHA256"])
        rows.writerows([entry.id, entry.business_date or "", entry.title, entry.format, entry.path, entry.bytes, entry.sha256]
                       for entry in entries)
    transcript = ["# 合成会议录音台本", "", "时间为本地音频起点偏移。逐段文字为生成输入，人工核对转录时使用。", ""]
    for entry in entries:
        if entry.media["kind"] != "audio":
            continue
        transcript.extend([f"## {entry.id} · {entry.title}", "", f"`{entry.path}`", ""])
        transcript.extend(
            f"- {turn['start_ms']/1000:.2f}–{turn['end_ms']/1000:.2f} 秒 · {turn['speaker']}。{turn['text']}"
            for turn in entry.media["utterances"]
        )
        transcript.append("")
    (root / "合成音频台本.md").write_text("\n".join(transcript) + "\n", encoding="utf-8")
    manifest = {"version": 1, "scenario": SCENARIO_NAME, "origin": "authored fictional data and locally synthesized speech",
                "files": len(entries), "by_format": dict(sorted(count.items())), "audio_seconds": time,
                "entries": [asdict(entry) for entry in entries]}
    (root / "manifest.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New directory for the corpus and sibling ZIP")
    args = parser.parse_args()
    output = args.output.resolve()
    archive = output.with_suffix(".zip")
    if output.exists() or archive.exists():
        parser.error("the corpus directory and ZIP must be new")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="workday-corpus-", dir=output.parent) as temporary:
        work = Path(temporary).resolve()
        assert work.parent == output.parent
        corpus = work / output.name
        entries = create_corpus(corpus, work)
        assert len(entries) == 48 and len({entry.sha256 for entry in entries}) == len(entries)
        manifest = write_guide(corpus, entries)
        zipped = work / archive.name
        with zipfile.ZipFile(zipped, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=5) as result:
            for file in sorted(corpus.rglob("*")):
                if file.is_file():
                    result.write(file, file.relative_to(work).as_posix())
        with zipfile.ZipFile(zipped) as result:
            assert result.testzip() is None
            for entry in entries:
                with result.open(f"{output.name}/{entry.path}") as value:
                    assert hashlib.file_digest(value, "sha256").hexdigest() == entry.sha256
        assert corpus.resolve().parent == work and zipped.resolve().parent == work
        corpus.rename(output)
        zipped.rename(archive)
    print(json.dumps({key: manifest[key] for key in ("files", "by_format", "audio_seconds")}, ensure_ascii=False))
    print(json.dumps({"zip": str(archive), "sha256": sha(archive), "bytes": archive.stat().st_size}, ensure_ascii=False))


if __name__ == "__main__":
    main()
