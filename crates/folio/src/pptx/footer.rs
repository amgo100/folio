//! The footer of the deck's slide master, and of each slide (SPEC
//! §11.3).

use ecow::EcoString;
use folio_core::db::{Build, Db};
use folio_core::diag::{self, Diagnostic};
use folio_core::pipeline::slides::SlideMaster;
use folio_ooxml::deck::FooterPiece;
use folio_syntax::Span;

/// The text a footer's pieces write, and the slide-number prompt `‹#›`,
/// which the master's slide-number placeholder shows whenever there is a
/// footer; `None` for no footer.
pub(super) fn footer_text(pieces: &[FooterPiece]) -> Option<String> {
    if pieces.is_empty() {
        return None;
    }
    let mut text = String::from("\u{2039}#\u{203a}");
    for piece in pieces {
        match piece {
            FooterPiece::Text(t) | FooterPiece::Field(t) | FooterPiece::Count(t) => {
                text.push_str(t)
            }
            _ => {}
        }
    }
    Some(text)
}

/// The master's footer (SPEC §11.3): what its `footer` placeholder's
/// `content` holds, `footer { content: field(doc.title) " · "
/// slide-number(); }`: text, the document's title or subject
/// (`field(doc.title)`, `field(doc.subject)`), and the slide's number
/// (`slide-number()`, or `page-number()`, which a slide's page number is),
/// and the deck's `slide_count` as text (`page-count()`, D-1330-1).
/// `content: none`, or no footer, gives none; anything else is left out
/// with a warning.
/// A piece of the master's footer, which may read its slide (#1638).
enum FooterPart {
    /// The same on every slide.
    Fixed(FooterPiece),
    /// A field of the slide (`field(slide.name)`, D-1638-1).
    Slide(EcoString),
    /// The number of the slide's outermost deck section
    /// (`section-number()`, D-1638-2).
    Section,
}

/// The master's footer (SPEC §11.3): the deck's, and where it reads its
/// slide, each slide's by its index among the build's slides.
pub(super) fn footer(
    db: &dyn Db,
    build: Build<'_>,
    master: &SlideMaster,
    slide_count: usize,
) -> (Vec<FooterPiece>, Option<Vec<Vec<FooterPiece>>>) {
    let parts = footer_parts(db, build, master, slide_count);
    let fixed = |parts: &[FooterPart],
                 slide: Option<(Option<usize>, &folio_core::layout::SlideFields)>| {
        let mut out: Vec<FooterPiece> = Vec::new();
        for part in parts {
            match (part, slide) {
                (FooterPart::Fixed(piece), _) => out.push(piece.clone()),
                (FooterPart::Slide(name), Some((_, fields))) => {
                    if let Some((_, text)) = fields.iter().find(|(n, _)| n == name) {
                        out.push(FooterPiece::Field(text.to_string()));
                    }
                }
                (FooterPart::Section, Some((Some(section), _))) => {
                    out.push(FooterPiece::Text(section.to_string()));
                }
                _ => {}
            }
        }
        out
    };
    let deck = fixed(&parts, None);
    if parts.iter().all(|p| matches!(p, FooterPart::Fixed(_))) {
        return (deck, None);
    }
    let Some(read) = folio_core::layout::slide_furniture(db, build) else {
        return (deck, None);
    };
    let slides = read
        .slides
        .iter()
        .map(|(section, fields)| fixed(&parts, Some((*section, fields))))
        .collect();
    (deck, Some(slides))
}

fn footer_parts(
    db: &dyn Db,
    build: Build<'_>,
    master: &SlideMaster,
    slide_count: usize,
) -> Vec<FooterPart> {
    use folio_syntax::ast::{self, AstNode};
    let Some(rule) = master
        .placeholder("footer")
        .and_then(|p| p.rule.cast::<ast::PlaceholderRule<'_>>())
    else {
        return Vec::new();
    };
    let warn = |span: Span, message: &str| {
        diag::report(
            db,
            Diagnostic::warning(span, message).with_code("pptx-footer-unsupported"),
        );
    };
    // The footer takes the master's look; its own properties are not
    // written yet.
    // A declaration with a syntax error is reported by the parser.
    let declarations = || {
        rule.declarations()
            .filter(|d| !d.to_untyped().diagnosis().errors)
    };
    for decl in declarations() {
        if decl.namespace().is_some() || decl.property().get() != "content" {
            warn(
                decl.span(),
                "a PowerPoint footer shows only its `content` and takes its look from the \
                 master, so this declaration has no effect on it",
            );
        }
    }
    let Some(content) =
        declarations().rfind(|d| d.namespace().is_none() && d.property().get() == "content")
    else {
        return Vec::new();
    };
    let (title, subject) = crate::pipeline::doc_metadata(db, build);
    let mut out = Vec::new();
    let unsupported = |span: Span| {
        warn(
            span,
            "a PowerPoint footer shows text, `field(doc.title)`, `field(doc.subject)`, \
             `field(slide.<name>)`, `slide-number()`, `page-count()`, `section-number()` and \
             `section-count()`, so this is left out of it",
        );
    };
    let mut groups = content.groups().into_iter();
    let first = groups.next().unwrap_or_default();
    // `content: none` alone is no footer.
    if let [ast::Expr::None(_)] = first.as_slice() {
        return Vec::new();
    }
    for expr in groups.flatten() {
        unsupported(expr.span());
    }
    for expr in first {
        match expr {
            ast::Expr::Str(text) => {
                out.push(FooterPart::Fixed(FooterPiece::Text(text.get().to_string())))
            }
            ast::Expr::FuncCall(call) => {
                let name = match call.callee() {
                    ast::Expr::Ident(ident) => ident.get().clone(),
                    _ => {
                        unsupported(expr.span());
                        continue;
                    }
                };
                match name.as_str() {
                    // PowerPoint's slide-number placeholder holds one
                    // number (#1067).
                    "slide-number" | "page-number"
                        if out
                            .iter()
                            .any(|p| matches!(p, FooterPart::Fixed(FooterPiece::SlideNumber))) =>
                    {
                        // The words that went with it go with it.
                        while matches!(out.last(), Some(FooterPart::Fixed(FooterPiece::Text(_)))) {
                            out.pop();
                        }
                        warn(
                            expr.span(),
                            "a PowerPoint footer shows the slide number once, in its slide-number \
                             placeholder, so this second one, and the text between the two, are \
                             left out of it",
                        );
                    }
                    "slide-number" | "page-number" => {
                        out.push(FooterPart::Fixed(FooterPiece::SlideNumber))
                    }
                    "section-number" => out.push(FooterPart::Section),
                    // The deck's outermost sections, the same on every
                    // slide (D-1638-2).
                    "section-count" => {
                        let count = folio_core::layout::slide_furniture(db, build)
                            .map_or(0, |read| read.sections.len());
                        if count > 0 {
                            out.push(FooterPart::Fixed(FooterPiece::Text(count.to_string())));
                        }
                    }
                    // PowerPoint has no field for the slide count, so it is
                    // written as text (D-1330-1).
                    "page-count" => out.push(FooterPart::Fixed(FooterPiece::Count(
                        slide_count.to_string(),
                    ))),
                    "field" => {
                        let field = call.args().items().next().and_then(|arg| match arg {
                            ast::Arg::Pos(ast::Expr::FieldAccess(access)) => {
                                match access.target() {
                                    ast::Expr::Ident(of)
                                        if matches!(of.get().as_str(), "doc" | "slide") =>
                                    {
                                        Some((of.get().clone(), access.field().get().clone()))
                                    }
                                    _ => None,
                                }
                            }
                            _ => None,
                        });
                        // A slide's field, on each slide (D-1638-1).
                        if let Some((of, name)) = &field
                            && of == "slide"
                        {
                            out.push(FooterPart::Slide(name.clone()));
                            continue;
                        }
                        let own;
                        let value = match field.as_ref().map(|(_, name)| name.as_str()) {
                            Some("title") => &title,
                            Some("subject") => &subject,
                            // What the document says of itself (D-2053-1).
                            Some(name) => {
                                own = crate::pipeline::doc_field(db, build, name);
                                &own
                            }
                            None => {
                                unsupported(expr.span());
                                continue;
                            }
                        };
                        match value {
                            Some(text) => {
                                out.push(FooterPart::Fixed(FooterPiece::Field(text.to_string())))
                            }
                            None => warn(
                                expr.span(),
                                "the document gives no such field (`#doc(title: ..)`), so the \
                                 footer shows nothing for it",
                            ),
                        }
                    }
                    _ => unsupported(expr.span()),
                }
            }
            _ => unsupported(expr.span()),
        }
    }
    out
}
