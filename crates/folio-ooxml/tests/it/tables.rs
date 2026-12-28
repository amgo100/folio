//! Word tables (SPEC §11.2): `w:tbl` with its grid, rows and cells in the
//! order the schema asks for, header rows and rows kept whole, cells
//! spanning columns and rows, a table in a cell, and the table styles in
//! `styles.xml`.

use std::io::{Cursor, Read};

use folio_ooxml::ZipOptions;
use folio_ooxml::content::Run;
use folio_ooxml::docx::tables::{CellBorders, CellFormat, Line, LineStyle, Margins, TableBorders};
use folio_ooxml::docx::{
    Block, Cell, Docx, Inline, Paragraph, Row, RowMerge, Table, TableStyle, TableWidth,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::Rgb;

fn text(text: &str, id: u32) -> Block {
    Block::Paragraph(Paragraph {
        content: vec![Inline::Run(Run::new(text, ProvenanceId(id)).into())],
        ..Paragraph::default()
    })
}

fn cell(content: Vec<Block>) -> Cell {
    Cell {
        content,
        ..Cell::new(1440)
    }
}

fn docx() -> Docx {
    let rule = Line::new(4, Rgb(0x80, 0x80, 0x80), LineStyle::Single);
    let inner = Table {
        width: TableWidth::Columns,
        centered: false,
        style: "Inner".into(),
        indent: 0,
        columns: vec![720, 720],
        rows: vec![Row {
            cells: vec![
                Cell::new(720),
                Cell {
                    content: vec![text("inner", 4)],
                    ..Cell::new(720)
                },
            ],
            ..Row::default()
        }],
    };
    let table = Table {
        width: TableWidth::Columns,
        centered: false,
        style: "Results".into(),
        indent: 0,
        columns: vec![1440, 1440],
        rows: vec![
            Row {
                header: true,
                cant_split: true,
                cells: vec![cell(vec![text("Run", 0)]), cell(vec![text("Time", 1)])],
                ..Row::default()
            },
            Row {
                cant_split: true,
                min_height: Some(400),
                cells: vec![
                    Cell {
                        merge: RowMerge::Restart,
                        format: CellFormat {
                            borders: Some(CellBorders {
                                bottom: Some(Some(rule)),
                                left: Some(None),
                                ..CellBorders::default()
                            }),
                            shading: Some(Some(Rgb(0xFF, 0xCC, 0x00))),
                            margins: Some(Margins::default()),
                            align: None,
                        },
                        ..cell(vec![text("1", 2)])
                    },
                    cell(vec![Block::Table(inner)]),
                ],
                ..Row::default()
            },
            Row {
                cells: vec![
                    Cell {
                        merge: RowMerge::Continue,
                        // A continued cell holds nothing of its own.
                        ..cell(vec![text("hidden", 9)])
                    },
                    cell(vec![text("2.0 s", 3)]),
                ],
                ..Row::default()
            },
            Row {
                cells: vec![Cell {
                    span: 2,
                    ..Cell::new(2880)
                }],
                ..Row::default()
            },
        ],
    };
    let style = |id: &str, default: bool| TableStyle {
        header_bold: false,
        header_fill: None,
        id: id.into(),
        name: id.into(),
        default,
        borders: TableBorders {
            top: Some(Line::new(6, Rgb(0, 0, 0), LineStyle::Single)),
            inside_h: Some(rule),
            ..TableBorders::default()
        },
        margins: Margins {
            top: 40,
            left: 80,
            bottom: 40,
            right: 80,
        },
        fill: None,
        cell_fill: Some(Rgb(0xEE, 0xEE, 0xEE)),
        header_rule: Some(Line::new(3, Rgb(0, 0, 0), LineStyle::Dashed)),
    };
    Docx {
        table_styles: vec![style("Results", true), style("Inner", false)],
        body: vec![text("Before.", 5), Block::Table(table), text("After.", 6)],
        ..Docx::default()
    }
}

fn parts(docx: &Docx) -> (String, String, folio_ooxml::Written) {
    let written = docx.write(&ZipOptions::default()).unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(written.bytes.clone())).unwrap();
    let mut read = |name: &str| {
        let mut file = archive.by_name(name).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    };
    (read("word/document.xml"), read("word/styles.xml"), written)
}

#[test]
fn tables_are_written_in_schema_order() {
    let (document, _, _) = parts(&docx());
    assert!(document.contains(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="Results"/><w:tblW w:w="2880" w:type="dxa"/><w:tblLook w:val="0620" w:firstRow="1""#
    ));
    assert!(
        document
            .contains(r#"<w:tblGrid><w:gridCol w:w="1440"/><w:gridCol w:w="1440"/></w:tblGrid>"#)
    );
    // Header rows repeat; rows kept whole; a least height.
    assert!(document.contains(r#"<w:tr><w:trPr><w:cantSplit/><w:tblHeader/></w:trPr>"#));
    assert!(
        document.contains(
            r#"<w:trPr><w:cantSplit/><w:trHeight w:val="400" w:hRule="atLeast"/></w:trPr>"#
        )
    );
    // A cell's own look after its width and merge, sides in order.
    assert!(document.contains(
        r#"<w:tcPr><w:tcW w:w="1440" w:type="dxa"/><w:vMerge w:val="restart"/><w:tcBorders><w:left w:val="nil"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="808080"/></w:tcBorders><w:shd w:val="clear" w:color="auto" w:fill="FFCC00"/><w:tcMar><w:top w:w="0" w:type="dxa"/>"#
    ), "{document}");
    // A continued cell is empty but for the paragraph a cell ends with.
    assert!(document.contains(
        r#"<w:tc><w:tcPr><w:tcW w:w="1440" w:type="dxa"/><w:vMerge/></w:tcPr><w:p></w:p></w:tc>"#
    ));
    assert!(!document.contains("hidden"));
    assert!(document.contains(r#"<w:gridSpan w:val="2"/>"#));
    // A table in a cell, then the paragraph a cell ends with; an empty
    // cell holds one too.
    assert!(document.contains("</w:tbl><w:p></w:p></w:tc>"));
    assert!(document.contains(r#"<w:tcW w:w="720" w:type="dxa"/></w:tcPr><w:p></w:p></w:tc>"#));
    // The paragraphs around the table.
    let (before, after) = (
        document.find("Before.").unwrap(),
        document.find("After.").unwrap(),
    );
    let table = document.find("<w:tbl>").unwrap();
    assert!(before < table && table < after);
}

#[test]
fn table_styles_join_the_paragraph_styles() {
    let (_, styles, _) = parts(&docx());
    assert!(styles.ends_with("</w:style></w:styles>"), "{styles}");
    assert!(styles.contains(
        r#"<w:style w:type="table" w:default="1" w:styleId="Results"><w:name w:val="Results"/><w:uiPriority w:val="59"/><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="6" w:space="0" w:color="000000"/><w:left w:val="nil"/>"#
    ), "{styles}");
    assert!(styles.contains(
        r#"<w:insideH w:val="single" w:sz="4" w:space="0" w:color="808080"/><w:insideV w:val="nil"/></w:tblBorders><w:tblCellMar><w:top w:w="40" w:type="dxa"/><w:left w:w="80" w:type="dxa"/><w:bottom w:w="40" w:type="dxa"/><w:right w:w="80" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="EEEEEE"/></w:tcPr><w:tblStylePr w:type="firstRow"><w:tcPr><w:tcBorders><w:bottom w:val="dashed" w:sz="3""#
    ), "{styles}");
    assert!(styles.contains(r#"<w:style w:type="table" w:styleId="Inner">"#));
    // The paragraph styles are still there, before them.
    assert!(
        styles.find(r#"w:styleId="Normal""#).unwrap()
            < styles.find(r#"w:styleId="Inner""#).unwrap()
    );
}

#[test]
fn cells_paragraphs_are_logged_in_document_order() {
    let (_, _, written) = parts(&docx());
    let paragraphs: Vec<(u32, String)> = written
        .provenance
        .paragraphs()
        .into_iter()
        .map(|(_, n, text)| (n, text))
        .collect();
    let texts: Vec<&str> = paragraphs.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(
        texts,
        ["Before.", "Run", "Time", "1", "inner", "2.0 s", "After."]
    );
    let numbers: Vec<u32> = paragraphs.iter().map(|(n, _)| *n).collect();
    assert!(numbers.is_sorted() && numbers.windows(2).all(|w| w[0] < w[1]));
    // The paragraphs a body or cell ends with are no one's.
    assert!(!texts.contains(&"hidden"));
}

#[test]
fn lines_are_as_wide_as_word_draws_them() {
    assert_eq!(Line::new(0, Rgb(0, 0, 0), LineStyle::Single).width, 2);
    assert_eq!(Line::new(500, Rgb(0, 0, 0), LineStyle::Single).width, 96);
}
