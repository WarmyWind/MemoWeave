use memoweave_reporting::*;
use pulldown_cmark::{Event, Options, Parser};
use std::path::Path;

fn fixtures() -> Vec<ReportAst> {
    [
        ("中文阶段汇报", "灯塔预算核对：已完成初稿，尚未交付。"),
        (
            "数字与金额",
            "2026-11-20；120,000.50元；同比-3.5%；并非全部完成。",
        ),
        (
            "XML保留字符",
            "<w:p> & <script>alert('literal')</script> \"双引号\"",
        ),
        (
            "Markdown标点",
            "[普通文字](javascript:literal) **星号** _下划线_ `代码` #标题",
        ),
        (
            "Windows路径文本",
            r"C:\工作资料\预算表.docx；../outside.txt；$(literal)",
        ),
        (
            "混合语言",
            "Review PR #128: API v2.0 & SQLite，用户只复核数据。",
        ),
        ("多行段落", "第一行\n第二行\t对齐字段\n第三行"),
        ("CRLF来源", "Windows第一行\r\nWindows第二行\r第三行"),
        ("表格分隔符", "A|B；A\\B；1 < 2；3 > 2"),
        ("Unicode符号", "预算￥100；α→β；①；📄；全角【】与中文标点。"),
        (
            "待确认结果",
            "负责人未知；原始日期未知；未发现交付回执，不能推断未完成。",
        ),
        (
            "范围与来源",
            "团队完成方案，用户只核对第三节；计划和实际行动分列。",
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (title, text))| ReportAst {
        schema_version: 1,
        title: title.into(),
        blocks: vec![
            ReportBlock::Heading {
                level: 1,
                text: "工作记录".into(),
            },
            ReportBlock::Paragraph {
                text: text.into(),
                sources: vec!["S1".into()],
            },
            ReportBlock::List {
                items: vec![
                    format!("事项{}：保留原始依据", index + 1),
                    "尚未确认的事项\n需要继续核对".into(),
                ],
                sources: vec![],
            },
            ReportBlock::Table {
                headers: vec!["阶段".into(), "依据与说明".into()],
                rows: vec![
                    vec!["初稿".into(), text.into()],
                    vec!["交付".into(), "尚未交付\n下一步确认".into()],
                ],
                sources: vec!["S1".into()],
            },
        ],
        source_index: vec![SourceLabel {
            id: "S1".into(),
            label: "自编虚构验证材料（不代表真实工作）".into(),
        }],
    })
    .collect()
}
fn normalized(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}
fn visible_markdown(bytes: &[u8]) -> String {
    let text = std::str::from_utf8(bytes).unwrap();
    let mut output = String::new();
    for event in Parser::new_ext(text, Options::ENABLE_TABLES) {
        match event {
            Event::Text(text) | Event::Code(text) => output.push_str(&text),
            Event::HardBreak | Event::SoftBreak => output.push('\n'),
            Event::InlineHtml(html) | Event::Html(html) => {
                assert_eq!(html.as_ref(), "<br/>", "unexpected active markup");
                output.push('\n');
            }
            Event::End(_) => output.push('\n'),
            _ => (),
        }
    }
    output
}
#[test]
fn twelve_documents_roundtrip_titles_paragraphs_lists_and_table_cells() {
    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("artifacts/reports");
    std::fs::create_dir_all(&dest).unwrap();
    for (index, ast) in fixtures().into_iter().enumerate() {
        let markdown = render_markdown(&ast).unwrap();
        let docx = render_docx(&ast).unwrap();
        let parsed = readback_docx(&docx.bytes).unwrap();
        let visible = visible_markdown(&markdown.bytes);
        assert_eq!(parsed.paragraphs[0].text, ast.title);
        assert_eq!(parsed.paragraphs[0].style.as_deref(), Some("Title"));
        assert!(visible.contains(&ast.title));
        for block in &ast.blocks {
            match block {
                ReportBlock::Heading { level, text } => {
                    assert!(parsed.paragraphs.iter().any(|p| p.text == *text
                        && p.style.as_deref() == Some(&format!("Heading{level}"))));
                    assert!(visible.contains(text));
                }
                ReportBlock::Paragraph { text, .. } => {
                    assert!(parsed.paragraphs.iter().any(|p| p.text == normalized(text)));
                    assert!(visible.contains(&normalized(text)), "{index}: {visible}");
                }
                ReportBlock::List { items, .. } => {
                    for item in items {
                        assert!(
                            parsed
                                .paragraphs
                                .iter()
                                .any(|p| p.list_item && p.text == normalized(item))
                        );
                        assert!(visible.contains(&normalized(item)));
                    }
                }
                ReportBlock::Table { headers, rows, .. } => {
                    let expected: Vec<Vec<String>> = std::iter::once(headers)
                        .chain(rows)
                        .map(|row| row.iter().map(|cell| normalized(cell)).collect())
                        .collect();
                    assert_eq!(parsed.tables[0], expected);
                    for row in &expected {
                        for cell in row {
                            assert!(visible.contains(cell), "{index}: {visible}");
                        }
                    }
                }
            }
        }
        assert_eq!(render_docx(&ast).unwrap().bytes, docx.bytes);
        assert_eq!(render_markdown(&ast).unwrap().bytes, markdown.bytes);
        std::fs::write(
            dest.join(format!("fixture-{:02}.docx", index + 1)),
            &docx.bytes,
        )
        .unwrap();
        std::fs::write(
            dest.join(format!("fixture-{:02}.md", index + 1)),
            &markdown.bytes,
        )
        .unwrap();
        std::fs::write(
            dest.join(format!("fixture-{:02}.json", index + 1)),
            serde_json::to_vec_pretty(&ast).unwrap(),
        )
        .unwrap();
    }
}
#[test]
fn invalid_structure_controls_and_unknown_sources_are_rejected_without_filesystem_effects() {
    let mut ast = fixtures().remove(0);
    ast.blocks.push(ReportBlock::Paragraph {
        text: "正文".into(),
        sources: vec!["missing".into()],
    });
    assert!(render_docx(&ast).is_err());
    assert!(render_markdown(&ast).is_err());
    let mut ast = fixtures().remove(0);
    ast.title = "非法\0标题".into();
    assert!(render_docx(&ast).is_err());
    let mut ast = fixtures().remove(0);
    ast.blocks = vec![ReportBlock::Table {
        headers: vec!["A".into()],
        rows: vec![vec!["A".into(), "B".into()]],
        sources: vec![],
    }];
    assert!(render_docx(&ast).is_err());
    assert!(readback_docx(b"not a zip").is_err());
}
