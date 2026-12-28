//! Tables (SPEC §11.2): `w:tbl` in named table styles, their header rows
//! repeated.
//!
//! A [`Table`] is a grid of columns of preferred widths and rows of cells,
//! each cell spanning columns (`w:gridSpan`) and rows (`w:vMerge`), and
//! holding blocks: paragraphs and tables. How the table looks, its
//! borders, cell margins and shading, is its [`TableStyle`]'s; a cell
//! that looks otherwise says so in its own [`CellFormat`], which is
//! direct formatting.

use crate::theme::Rgb;
use crate::xml::XmlWriter;

use super::body::Block;

/// The style of a line: a border or a rule.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum LineStyle {
    /// A solid line (`single`).
    Single,
    /// A dashed line.
    Dashed,
    /// A dotted line.
    Dotted,
}

impl LineStyle {
    /// Its name in WordprocessingML.
    pub(super) fn val(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Dashed => "dashed",
            Self::Dotted => "dotted",
        }
    }
}

/// A border of a table or cell.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Line {
    /// Its width in eighths of a point, from 2 to 96 as Word draws them:
    /// a thinner line is drawn a quarter of a point wide, the thinnest
    /// Word draws.
    pub width: u32,
    /// Its colour.
    pub color: Rgb,
    /// Its style.
    pub style: LineStyle,
}

impl Line {
    /// A line of a width in eighths of a point, clamped to what Word
    /// draws.
    pub fn new(width: u32, color: Rgb, style: LineStyle) -> Self {
        Self {
            width: width.clamp(2, 96),
            color,
            style,
        }
    }
}

/// Writes a side of a border: the line, or `nil` for none.
fn write_side(w: &mut XmlWriter, name: &str, line: Option<&Line>) {
    match line {
        Some(line) => {
            let width = line.width.clamp(2, 96).to_string();
            let color = line.color.hex();
            w.empty(
                name,
                &[
                    ("w:val", line.style.val()),
                    ("w:sz", &width),
                    ("w:space", "0"),
                    ("w:color", &color),
                ],
            );
        }
        None => w.empty(name, &[("w:val", "nil")]),
    }
}

/// The four sides of a box, in twentieths of a point.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub struct Margins {
    /// Above the content.
    pub top: u32,
    /// Left of it.
    pub left: u32,
    /// Below it.
    pub bottom: u32,
    /// Right of it.
    pub right: u32,
}

impl Margins {
    fn write(&self, w: &mut XmlWriter, name: &str) {
        w.start(name, &[]);
        for (side, value) in [
            ("w:top", self.top),
            ("w:left", self.left),
            ("w:bottom", self.bottom),
            ("w:right", self.right),
        ] {
            let value = value.to_string();
            w.empty(side, &[("w:w", &value), ("w:type", "dxa")]);
        }
        w.end(name);
    }
}

/// The borders of a cell: each side the style's (`None`), or a line or
/// none (`Some`).
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub struct CellBorders {
    /// The top side.
    pub top: Option<Option<Line>>,
    /// The left side.
    pub left: Option<Option<Line>>,
    /// The bottom side.
    pub bottom: Option<Option<Line>>,
    /// The right side.
    pub right: Option<Option<Line>>,
}

impl CellBorders {
    fn write(&self, w: &mut XmlWriter) {
        w.start("w:tcBorders", &[]);
        for (name, side) in [
            ("w:top", &self.top),
            ("w:left", &self.left),
            ("w:bottom", &self.bottom),
            ("w:right", &self.right),
        ] {
            if let Some(line) = side {
                write_side(w, name, line.as_ref());
            }
        }
        w.end("w:tcBorders");
    }
}

/// What a cell says of its look beyond its table's style: direct
/// formatting. `None` leaves each to the style.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct CellFormat {
    /// Its borders, every side.
    pub borders: Option<CellBorders>,
    /// Its shading: a fill, or `Some(None)` for none.
    pub shading: Option<Option<Rgb>>,
    /// Its margins (padding).
    pub margins: Option<Margins>,
    /// Where its content stands in a cell taller than it: `None` at the
    /// top.
    pub align: Option<CellAlign>,
}

/// Where a cell's content stands in a cell taller than it (`w:vAlign`).
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum CellAlign {
    /// In the middle.
    Center,
    /// At the foot.
    Bottom,
}

impl CellFormat {
    /// Whether it says nothing beyond the style.
    pub fn is_empty(&self) -> bool {
        self.borders.is_none()
            && self.shading.is_none()
            && self.margins.is_none()
            && self.align.is_none()
    }
}

/// How a cell takes part in a merge of rows (`w:vMerge`).
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub enum RowMerge {
    /// It is not merged.
    #[default]
    None,
    /// It starts a cell that spans rows below it.
    Restart,
    /// It continues the cell above it: it holds nothing of its own.
    Continue,
}

/// A cell of a row.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Cell {
    /// The columns it spans, at least one.
    pub span: u32,
    /// How it takes part in a merge of rows.
    pub merge: RowMerge,
    /// Its width in twentieths of a point: the widths of the columns it
    /// spans.
    pub width: u32,
    /// What it says of its look beyond the table's style.
    pub format: CellFormat,
    /// Its blocks. A cell that holds none, or ends with a table, gets an
    /// empty paragraph after them, as Word requires.
    pub content: Vec<Block>,
}

impl Cell {
    /// An empty cell of one column.
    pub fn new(width: u32) -> Self {
        Self {
            span: 1,
            merge: RowMerge::None,
            width,
            format: CellFormat::default(),
            content: Vec::new(),
        }
    }
}

/// A row of a table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Row {
    /// Whether it is a header row, repeated at the top of every page the
    /// table continues on (`w:tblHeader`). Header rows are the first rows.
    pub header: bool,
    /// Whether it is kept on one page (`w:cantSplit`).
    pub cant_split: bool,
    /// Its least height in twentieths of a point, if any.
    pub min_height: Option<u32>,
    /// Its cells, which cover every column: a cell of a merge of rows
    /// stands in each row it spans.
    pub cells: Vec<Cell>,
}

/// How wide a table is (`w:tblW`).
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub enum TableWidth {
    /// As wide as its columns together.
    #[default]
    Columns,
    /// As wide as its content needs, its columns' widths Word's to choose.
    Auto,
    /// As wide as the text around it.
    Full,
}

/// A table.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Table {
    /// The id of its table style.
    pub style: String,
    /// How far from the start of its column it stands, in twentieths of a
    /// point (`w:tblInd`).
    pub indent: u32,
    /// How wide it is.
    pub width: TableWidth,
    /// Whether it stands in the middle of its column (`w:jc`).
    pub centered: bool,
    /// The width of each column, in twentieths of a point.
    pub columns: Vec<u32>,
    /// Its rows, each covering every column.
    pub rows: Vec<Row>,
}

/// A table style (`w:style w:type="table"`): the borders, cell margins
/// and shading of a table, and the rule below its first row.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TableStyle {
    /// Its id.
    pub id: String,
    /// Its name, as Word shows it.
    pub name: String,
    /// Whether it is the document's default table style, which tables
    /// inserted in Word take.
    pub default: bool,
    /// The table's outer borders and the lines between its rows
    /// (`insideH`) and columns (`insideV`).
    pub borders: TableBorders,
    /// The margins of its cells.
    pub margins: Margins,
    /// The fill of the table, if any.
    pub fill: Option<Rgb>,
    /// The fill of its cells, if any.
    pub cell_fill: Option<Rgb>,
    /// The rule below the first row, where the table has a header row
    /// (`w:tblStylePr w:type="firstRow"`).
    pub header_rule: Option<Line>,
    /// Whether the text of a header row is bold.
    pub header_bold: bool,
    /// The fill of a header row, if any.
    pub header_fill: Option<Rgb>,
}

/// The borders of a table.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub struct TableBorders {
    /// Above the first row.
    pub top: Option<Line>,
    /// Left of the first column.
    pub left: Option<Line>,
    /// Below the last row.
    pub bottom: Option<Line>,
    /// Right of the last column.
    pub right: Option<Line>,
    /// Between rows.
    pub inside_h: Option<Line>,
    /// Between columns.
    pub inside_v: Option<Line>,
}

impl TableStyle {
    /// Writes the style.
    pub(crate) fn write(&self, w: &mut XmlWriter) {
        let mut attrs = vec![("w:type", "table")];
        if self.default {
            attrs.push(("w:default", "1"));
        }
        attrs.push(("w:styleId", &self.id));
        w.start("w:style", &attrs);
        w.empty("w:name", &[("w:val", &self.name)]);
        w.empty("w:uiPriority", &[("w:val", "59")]);
        w.start("w:tblPr", &[]);
        w.start("w:tblBorders", &[]);
        let b = &self.borders;
        write_side(w, "w:top", b.top.as_ref());
        write_side(w, "w:left", b.left.as_ref());
        write_side(w, "w:bottom", b.bottom.as_ref());
        write_side(w, "w:right", b.right.as_ref());
        write_side(w, "w:insideH", b.inside_h.as_ref());
        write_side(w, "w:insideV", b.inside_v.as_ref());
        w.end("w:tblBorders");
        if let Some(fill) = self.fill {
            write_shading(w, Some(fill));
        }
        self.margins.write(w, "w:tblCellMar");
        w.end("w:tblPr");
        if let Some(fill) = self.cell_fill {
            w.start("w:tcPr", &[]);
            write_shading(w, Some(fill));
            w.end("w:tcPr");
        }
        if self.header_rule.is_some() || self.header_bold || self.header_fill.is_some() {
            w.start("w:tblStylePr", &[("w:type", "firstRow")]);
            if self.header_bold {
                w.start("w:rPr", &[]);
                w.empty("w:b", &[]);
                w.end("w:rPr");
            }
            if self.header_rule.is_some() || self.header_fill.is_some() {
                w.start("w:tcPr", &[]);
                if let Some(rule) = &self.header_rule {
                    w.start("w:tcBorders", &[]);
                    write_side(w, "w:bottom", Some(rule));
                    w.end("w:tcBorders");
                }
                if let Some(fill) = self.header_fill {
                    write_shading(w, Some(fill));
                }
                w.end("w:tcPr");
            }
            w.end("w:tblStylePr");
        }
        w.end("w:style");
    }
}

/// Writes a fill, or no fill.
fn write_shading(w: &mut XmlWriter, fill: Option<Rgb>) {
    let fill = fill.map_or_else(|| "auto".to_owned(), |f| f.hex());
    w.empty(
        "w:shd",
        &[("w:val", "clear"), ("w:color", "auto"), ("w:fill", &fill)],
    );
}

/// Writes table styles into `styles.xml`, after its paragraph styles.
pub(crate) fn write_styles(w: &mut XmlWriter, styles: &[TableStyle]) {
    for style in styles {
        style.write(w);
    }
}

impl Table {
    /// Writes the table: its properties, grid and rows. `block` writes
    /// each block of a cell.
    pub(crate) fn write<E>(
        &self,
        w: &mut XmlWriter,
        block: &mut dyn FnMut(&mut XmlWriter, &Block) -> Result<(), E>,
    ) -> Result<(), E> {
        w.start("w:tbl", &[]);
        w.start("w:tblPr", &[]);
        w.empty("w:tblStyle", &[("w:val", &self.style)]);
        let total: u32 = self.columns.iter().sum();
        let total = total.to_string();
        // The widths are preferred: Word widens a column whose words do
        // not fit, as they may not in a face it puts in place of a missing
        // one.
        match self.width {
            TableWidth::Columns => w.empty("w:tblW", &[("w:w", &total), ("w:type", "dxa")]),
            TableWidth::Auto => w.empty("w:tblW", &[("w:w", "0"), ("w:type", "auto")]),
            TableWidth::Full => w.empty("w:tblW", &[("w:w", "5000"), ("w:type", "pct")]),
        }
        if self.centered {
            w.empty("w:jc", &[("w:val", "center")]);
        }
        if self.indent > 0 {
            let indent = self.indent.to_string();
            w.empty("w:tblInd", &[("w:w", &indent), ("w:type", "dxa")]);
        }
        let header = self.rows.first().is_some_and(|r| r.header);
        // The first row's look is the style's where it is a header row.
        let (val, first) = match header {
            true => ("0620", "1"),
            false => ("0600", "0"),
        };
        w.empty(
            "w:tblLook",
            &[
                ("w:val", val),
                ("w:firstRow", first),
                ("w:lastRow", "0"),
                ("w:firstColumn", "0"),
                ("w:lastColumn", "0"),
                ("w:noHBand", "1"),
                ("w:noVBand", "1"),
            ],
        );
        w.end("w:tblPr");
        w.start("w:tblGrid", &[]);
        for column in &self.columns {
            let column = column.to_string();
            w.empty("w:gridCol", &[("w:w", &column)]);
        }
        w.end("w:tblGrid");
        for row in &self.rows {
            w.start("w:tr", &[]);
            if row.header || row.cant_split || row.min_height.is_some() {
                w.start("w:trPr", &[]);
                if row.cant_split {
                    w.empty("w:cantSplit", &[]);
                }
                if let Some(height) = row.min_height {
                    let height = height.to_string();
                    w.empty("w:trHeight", &[("w:val", &height), ("w:hRule", "atLeast")]);
                }
                if row.header {
                    w.empty("w:tblHeader", &[]);
                }
                w.end("w:trPr");
            }
            for cell in &row.cells {
                w.start("w:tc", &[]);
                w.start("w:tcPr", &[]);
                let width = cell.width.to_string();
                match self.width {
                    TableWidth::Auto => w.empty("w:tcW", &[("w:w", "0"), ("w:type", "auto")]),
                    _ => w.empty("w:tcW", &[("w:w", &width), ("w:type", "dxa")]),
                }
                if cell.span > 1 {
                    let span = cell.span.to_string();
                    w.empty("w:gridSpan", &[("w:val", &span)]);
                }
                match cell.merge {
                    RowMerge::None => {}
                    RowMerge::Restart => w.empty("w:vMerge", &[("w:val", "restart")]),
                    RowMerge::Continue => w.empty("w:vMerge", &[]),
                }
                if let Some(borders) = &cell.format.borders {
                    borders.write(w);
                }
                if let Some(fill) = cell.format.shading {
                    write_shading(w, fill);
                }
                if let Some(margins) = &cell.format.margins {
                    margins.write(w, "w:tcMar");
                }
                if let Some(align) = cell.format.align {
                    let val = match align {
                        CellAlign::Center => "center",
                        CellAlign::Bottom => "bottom",
                    };
                    w.empty("w:vAlign", &[("w:val", val)]);
                }
                w.end("w:tcPr");
                let content: &[Block] = match cell.merge {
                    RowMerge::Continue => &[],
                    _ => &cell.content,
                };
                for item in content {
                    block(w, item)?;
                }
                // A cell ends with a paragraph.
                if !matches!(content.last(), Some(Block::Paragraph(_))) {
                    w.start("w:p", &[]);
                    w.end("w:p");
                }
                w.end("w:tc");
            }
            w.end("w:tr");
        }
        w.end("w:tbl");
        Ok(())
    }
}
