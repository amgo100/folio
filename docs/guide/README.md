# Folio user guide

Folio turns one source into a question paper and its mark scheme, as PDF,
and a lesson into slides that you present live and hand out as PDF. Word
and PowerPoint files are there too, for a paper or a deck that someone
else has to edit.
This guide is for the teacher who writes the paper, and for the AI coding
agent who helps them. It describes Folio today.

Every page starts with a short example. Every example is a real project in
[`examples/`](examples/), and a test builds each one, so what the guide
shows is what Folio does today.

## Pages

1. [Getting started](getting-started.md): install Folio, make an exam with
   `folio new exam`, build it, and preview it as you type.
2. [Markup](markup.md): paragraphs, headings, lists, emphasis, labels and
   references, footnotes, maths, quantities and units, images and figures,
   citations, and scripting.
3. [Variants](variants.md): the exam and the mark scheme from one source,
   shared numbering, content for one variant only, shuffled versions, and
   the leak check.
4. [The exam component](exam.md): questions, parts, marks, answer lines,
   the mark scheme, its table and the paper's total.
5. [The physics component](physics.md): constants by name, such as `h`
   and `N_A`, and units beyond SI, such as light-years and parsecs.
6. [Stylesheets](stylesheets.md): how a document looks: fonts, pages,
   spacing, numbering and the look of each variant.
7. [Slides](slides.md): a lesson's slides, presented live, as PDF step
   pages and as a PowerPoint deck: masters and layouts, steps, speaker notes, timers and
   controls, live regions, drawings in three dimensions and the handout.
8. [The command line](cli.md): every `folio` command and its options.
9. [Folio Studio](studio.md): the editor: open or start a project, edit it
   on its pages, make its PDFs, present it live and export it.
10. [Reporting a problem](reporting.md): what to send, and what to keep
    private.

## Words this guide uses

| Word | Meaning |
| --- | --- |
| Project | A folder with a `folio.toml` file, content files (`.fol`) and stylesheets (`.fsty`) |
| Element | A kind of thing in a document: a heading, a paragraph, a figure, a question |
| Variant | A named output of one source, such as `exam` or `markscheme` |
| Numbering group | Variants that number their questions, figures or equations alike |
| Version | One order of a shuffled document, such as A or B |
| Label | A name given to an element, such as `<fig:ramp>`, that references use |

The full rules are in the [specification](../SPEC.md). Each page links to
the sections it summarises. The specification also describes later
releases, so where it and this guide differ, the guide says what Folio does today.
