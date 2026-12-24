//! Pure deterministic rendering. No paths, network, subprocesses or executable templates.
use crate::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub const TEMPLATE_VERSION: &str = "memoweave-report-v1";
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderedDocument {
    pub template_version: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub ast_sha256: String,
}
fn rendered(
    ast: &ReportAst,
    bytes: Vec<u8>,
    mime: &str,
) -> Result<RenderedDocument, ReportingError> {
    Ok(RenderedDocument {
        template_version: TEMPLATE_VERSION.into(),
        mime_type: mime.into(),
        bytes,
        ast_sha256: format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(ast).map_err(|_| ReportingError::Rendering)?)
        ),
    })
}
fn normalized(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}
fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn md(text: &str, linebreak: &str) -> String {
    let mut out = String::new();
    for c in normalized(text).chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' => out.push_str(linebreak),
            '\\' | '`' | '*' | '_' | '{' | '}' | '[' | ']' | '(' | ')' | '#' | '+' | '-' | '.'
            | '!' | '|' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}
fn source_text(sources: &[String]) -> Option<String> {
    (!sources.is_empty()).then(|| format!("来源：{}", sources.join("，")))
}
pub fn render_markdown(ast: &ReportAst) -> Result<RenderedDocument, ReportingError> {
    ast.validate()?;
    let mut out = format!("# {}\n\n", md(&ast.title, "  \n"));
    for block in &ast.blocks {
        let sources = match block {
            ReportBlock::Heading { level, text } => {
                out.push_str(&format!(
                    "{} {}\n\n",
                    "#".repeat(*level as usize),
                    md(text, "  \n")
                ));
                None
            }
            ReportBlock::Paragraph { text, sources } => {
                out.push_str(&md(text, "  \n"));
                out.push_str("\n\n");
                source_text(sources)
            }
            ReportBlock::List { items, sources } => {
                for item in items {
                    out.push_str("- ");
                    out.push_str(&md(item, "  \n  "));
                    out.push('\n');
                }
                out.push('\n');
                source_text(sources)
            }
            ReportBlock::Table {
                headers,
                rows,
                sources,
            } => {
                let mut row = |cells: &[String]| {
                    out.push('|');
                    for cell in cells {
                        out.push(' ');
                        out.push_str(&md(cell, "<br/>"));
                        out.push_str(" |");
                    }
                    out.push('\n');
                };
                row(headers);
                out.push('|');
                for _ in headers {
                    out.push_str(" --- |");
                }
                out.push('\n');
                for cells in rows {
                    out.push('|');
                    for cell in cells {
                        out.push(' ');
                        out.push_str(&md(cell, "<br/>"));
                        out.push_str(" |");
                    }
                    out.push('\n');
                }
                out.push('\n');
                source_text(sources)
            }
        };
        if let Some(source) = sources {
            out.push_str(&md(&source, "  \n"));
            out.push_str("\n\n");
        }
    }
    if !ast.source_index.is_empty() {
        out.push_str("## 来源索引\n\n");
        for source in &ast.source_index {
            out.push_str(&format!(
                "- {}：{}\n",
                md(&source.id, "  \n  "),
                md(&source.label, "  \n  ")
            ));
        }
    }
    rendered(ast, out.into_bytes(), "text/markdown; charset=utf-8")
}
fn paragraph(text: &str, style: &str, list: bool) -> String {
    let numbering = if list {
        "<w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"1\"/></w:numPr>"
    } else {
        ""
    };
    let mut content = xml(&normalized(text));
    content = content
        .replace('\n', "</w:t><w:br/><w:t xml:space=\"preserve\">")
        .replace('\t', "</w:t><w:tab/><w:t xml:space=\"preserve\">");
    format!(
        "<w:p><w:pPr><w:pStyle w:val=\"{style}\"/>{numbering}</w:pPr><w:r><w:t xml:space=\"preserve\">{content}</w:t></w:r></w:p>"
    )
}
pub fn render_docx(ast: &ReportAst) -> Result<RenderedDocument, ReportingError> {
    ast.validate()?;
    let mut body = paragraph(&ast.title, "Title", false);
    for block in &ast.blocks {
        let sources = match block {
            ReportBlock::Heading { level, text } => {
                body.push_str(&paragraph(text, &format!("Heading{level}"), false));
                None
            }
            ReportBlock::Paragraph { text, sources } => {
                body.push_str(&paragraph(text, "Normal", false));
                source_text(sources)
            }
            ReportBlock::List { items, sources } => {
                for item in items {
                    body.push_str(&paragraph(item, "ListParagraph", true));
                }
                source_text(sources)
            }
            ReportBlock::Table {
                headers,
                rows,
                sources,
            } => {
                body.push_str("<w:tbl><w:tblPr><w:tblW w:w=\"0\" w:type=\"auto\"/><w:tblBorders><w:top w:val=\"single\" w:sz=\"4\"/><w:left w:val=\"single\" w:sz=\"4\"/><w:bottom w:val=\"single\" w:sz=\"4\"/><w:right w:val=\"single\" w:sz=\"4\"/><w:insideH w:val=\"single\" w:sz=\"4\"/><w:insideV w:val=\"single\" w:sz=\"4\"/></w:tblBorders></w:tblPr><w:tblGrid>");
                let width = 9026 / headers.len();
                for _ in headers {
                    body.push_str(&format!("<w:gridCol w:w=\"{width}\"/>"));
                }
                body.push_str("</w:tblGrid>");
                for (index, cells) in std::iter::once(headers).chain(rows).enumerate() {
                    body.push_str("<w:tr>");
                    if index == 0 {
                        body.push_str("<w:trPr><w:tblHeader/></w:trPr>");
                    }
                    for cell in cells {
                        body.push_str(&format!(
                            "<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\"/></w:tcPr>"
                        ));
                        body.push_str(&paragraph(
                            cell,
                            if index == 0 { "TableHeader" } else { "Normal" },
                            false,
                        ));
                        body.push_str("</w:tc>");
                    }
                    body.push_str("</w:tr>");
                }
                body.push_str("</w:tbl>");
                source_text(sources)
            }
        };
        if let Some(source) = sources {
            body.push_str(&paragraph(&source, "Source", false));
        }
    }
    if !ast.source_index.is_empty() {
        body.push_str(&paragraph("来源索引", "Heading1", false));
        for source in &ast.source_index {
            body.push_str(&paragraph(
                &format!("{}：{}", source.id, source.label),
                "Source",
                false,
            ));
        }
    }
    body.push_str("<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\"/></w:sectPr>");
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:document xmlns:w=\"{W}\"><w:body>{body}</w:body></w:document>"
    );
    let content_types = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let doc_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/></Relationships>"#;
    let mut styles = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><w:styles xmlns:w=\"{W}\"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"DengXian\"/><w:sz w:val=\"22\"/><w:lang w:val=\"zh-CN\" w:eastAsia=\"zh-CN\"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:pPr><w:spacing w:after=\"120\" w:line=\"300\" w:lineRule=\"auto\"/></w:pPr></w:style>"
    );
    for (id, name, size, bold) in [
        ("Title", "Title", 36, true),
        ("Heading1", "heading 1", 30, true),
        ("Heading2", "heading 2", 26, true),
        ("Heading3", "heading 3", 24, true),
        ("Heading4", "heading 4", 22, true),
        ("Heading5", "heading 5", 22, true),
        ("Heading6", "heading 6", 22, true),
        ("ListParagraph", "List Paragraph", 22, false),
        ("TableHeader", "Table Header", 22, true),
        ("Source", "Source", 18, false),
    ] {
        styles.push_str(&format!("<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"{name}\"/><w:basedOn w:val=\"Normal\"/><w:rPr><w:sz w:val=\"{size}\"/>{}</w:rPr></w:style>",if bold {"<w:b/>"}else{""}));
    }
    styles.push_str("</w:styles>");
    let numbering = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><w:numbering xmlns:w=\"{W}\"><w:abstractNum w:abstractNumId=\"0\"><w:multiLevelType w:val=\"singleLevel\"/><w:lvl w:ilvl=\"0\"><w:start w:val=\"1\"/><w:numFmt w:val=\"bullet\"/><w:lvlText w:val=\"•\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"720\" w:hanging=\"360\"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num></w:numbering>"
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("[Content_Types].xml", content_types),
        ("_rels/.rels", rels),
        ("word/document.xml", document.as_str()),
        ("word/styles.xml", styles.as_str()),
        ("word/numbering.xml", numbering.as_str()),
        ("word/_rels/document.xml.rels", doc_rels),
    ] {
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
        )
        .map_err(|_| ReportingError::Rendering)?;
        zip.write_all(data.as_bytes())
            .map_err(|_| ReportingError::Rendering)?;
    }
    rendered(
        ast,
        zip.finish()
            .map_err(|_| ReportingError::Rendering)?
            .into_inner(),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocxParagraph {
    pub style: Option<String>,
    pub text: String,
    pub list_item: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocxReadback {
    pub paragraphs: Vec<DocxParagraph>,
    pub tables: Vec<Vec<Vec<String>>>,
}
fn text_of(node: roxmltree::Node<'_, '_>) -> String {
    let mut text = String::new();
    for child in node.descendants() {
        if child.has_tag_name((W, "t")) {
            text.push_str(child.text().unwrap_or(""));
        } else if child.has_tag_name((W, "br")) {
            text.push('\n');
        } else if child.has_tag_name((W, "tab")) {
            text.push('\t');
        }
    }
    text
}
/// Independent XML/ZIP parsing of the emitted, deliberately limited package.
pub fn readback_docx(bytes: &[u8]) -> Result<DocxReadback, ReportingError> {
    if bytes.len() > 8 << 20 {
        return Err(ReportingError::Invalid);
    }
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| ReportingError::Invalid)?;
    let allowed = [
        "[Content_Types].xml",
        "_rels/.rels",
        "word/document.xml",
        "word/styles.xml",
        "word/numbering.xml",
        "word/_rels/document.xml.rels",
    ];
    if zip.len() != allowed.len() {
        return Err(ReportingError::Invalid);
    }
    let mut document = None;
    let mut total = 0;
    for index in 0..zip.len() {
        let mut file = zip.by_index(index).map_err(|_| ReportingError::Invalid)?;
        let name = file
            .name()
            .map_err(|_| ReportingError::Invalid)?
            .into_owned();
        if !allowed.contains(&name.as_str()) || file.size() > 4 << 20 {
            return Err(ReportingError::Invalid);
        }
        total += file.size();
        if total > 8 << 20 {
            return Err(ReportingError::Invalid);
        }
        let mut xml = String::new();
        file.by_ref()
            .take((4 << 20) + 1)
            .read_to_string(&mut xml)
            .map_err(|_| ReportingError::Invalid)?;
        if xml.len() > 4 << 20 || xml.contains("<!DOCTYPE") {
            return Err(ReportingError::Invalid);
        }
        let parsed = roxmltree::Document::parse(&xml).map_err(|_| ReportingError::Invalid)?;
        if parsed.descendants().any(|node| {
            node.attribute("TargetMode")
                .is_some_and(|value| value.eq_ignore_ascii_case("External"))
        }) {
            return Err(ReportingError::Invalid);
        }
        if name == "word/document.xml" {
            document = Some(xml);
        }
    }
    let xml = document.ok_or(ReportingError::Invalid)?;
    let parsed = roxmltree::Document::parse(&xml).map_err(|_| ReportingError::Invalid)?;
    let body = parsed
        .descendants()
        .find(|node| node.has_tag_name((W, "body")))
        .ok_or(ReportingError::Invalid)?;
    let mut output = DocxReadback {
        paragraphs: vec![],
        tables: vec![],
    };
    for node in body.children() {
        if node.has_tag_name((W, "p")) {
            let style = node
                .descendants()
                .find(|node| node.has_tag_name((W, "pStyle")))
                .and_then(|node| node.attribute((W, "val")))
                .map(str::to_owned);
            output.paragraphs.push(DocxParagraph {
                style,
                text: text_of(node),
                list_item: node.descendants().any(|n| n.has_tag_name((W, "numPr"))),
            });
        } else if node.has_tag_name((W, "tbl")) {
            let rows = node
                .children()
                .filter(|node| node.has_tag_name((W, "tr")))
                .map(|row| {
                    row.children()
                        .filter(|node| node.has_tag_name((W, "tc")))
                        .map(text_of)
                        .collect()
                })
                .collect();
            output.tables.push(rows);
        }
    }
    Ok(output)
}
