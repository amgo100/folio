# Folio Studio

Folio Studio edits a Folio project on its pages: you see the paper as it
prints and type into it. It works on the same files as the `folio` command,
so you can use both on one project. It writes the PDFs, presents a deck
live, and exports Word and PowerPoint files.
[Getting started](getting-started.md#install-folio) says how to install it.

## Open or start a project

- **An existing project:** *File > Open Project…* (*Ctrl+O*), then choose
  the project's folder, the one that holds `folio.toml`.
- **A new project:** *File > New Project…* (*Ctrl+N*). Choose *exam*,
  *notes* or *slides* and any components you need, then an empty folder.
  *exam* gives a short paper with its mark scheme.

The list at the top left chooses which output the pages show, such as the
paper or the mark scheme. *Compare* puts another one beside it.

## Edit

Click in the text and type. The rest works on the place you clicked:

| To | Do this |
| --- | --- |
| Select a word, or several | Double-click it, and drag on for more |
| Make text strong or emphasised | *Ctrl+B*, *Ctrl+I* |
| Copy, cut or paste | *Ctrl+C*, *Ctrl+X*, *Ctrl+V* |
| Turn a paragraph into a heading or a list | *Format* menu |
| Insert a question, part, figure or other element | The toolbar at the caret, *Insert…* |
| Insert an image, a table or a reference | *Insert* menu |
| Go to the next table cell, or back | Tab, Shift+Tab (Escape, then Tab, leaves the page) |
| Write a formula | *Format > Formula* (*Alt+=*); double-click one to change it |
| Change a drawing | Double-click it |
| Change marks, labels and other fields | The *Element* tab on the right |
| Change how things look | The *Style* tab on the right |
| Change the language, the variants or the outputs | *File > Project Settings…* |
| Undo | *Ctrl+Z* |

Text copied on the pages keeps its bold, italic, links, formulas and
references when you paste it in Studio; headings and lists are pasted as
paragraphs of text. Other programs get the plain text, and what you copy in
them is pasted as plain text.

What was computed, such as a question's number or the paper's total,
cannot be typed over. *Source* at the foot of the window shows the file
itself, for whatever the pages cannot change, and *Problems* lists what is
wrong and where. *Ctrl+Shift+P* finds any command by its name.

**Studio saves by itself**, one second after you stop typing, and before
you close the window, quit or open another project; undo still works
afterwards. *Ctrl+S* saves at once. The bottom of the window says *Unsaved
changes* while there are any. Studio asks before it closes only where it
could not save, or where another program changed a file you were editing.

## Make the PDFs

*File > Export…* (*Ctrl+E*) lists every file the project makes, for each
variant: tick the PDFs you want. They go to the project's `out` folder, as
`folio build` writes them. In a project with a paper and its mark scheme,
Studio also checks that no answer reached the paper, and says so if one
did.

## Present live

In a project with slides, *View > Present* (*F5*) shows them from the slide
you are on. With a second screen, the slides go there and yours shows the
presenter view: the current and the next step, your notes and the time.

- The arrow keys, Space, Page Up and Page Down move, as most clickers do.
- A slide longer than its page is shown page by page, the rest of it on the
  next press.
- Countdowns, sliders and other controls run on the slides: click or drag
  them. S starts a countdown that waits for you, and K pauses the countdowns
  and videos on the slide and plays them on.
- B blanks the screen. *Pointer* in the presenter view shows a pointer on
  the slide.
- *Escape* ends the presentation. After you click a control, the first
  *Escape* lets go of it and the second ends the presentation.

`folio present` shows the same presentation in a browser, which helps
where the projector is on another window or browser tab;
[Presenting live](slides.md#presenting-live) says how.

## Export to Word and PowerPoint

*File > Export…* lists these files too, where a variant has them among its
outputs in *File > Project Settings…*. *Word and PowerPoint files* in the
dialog chooses how they are written, for the whole project:

- *Easy to edit*: with Word's and PowerPoint's own styles, lists, tables and
  layouts, for a file that you or a colleague will go on working on. Pages
  may break elsewhere than in the PDF.
- *Look like the PDF*: as close to the PDF as Office allows, which makes the
  file harder to edit.

[Word and PowerPoint](getting-started.md#word-and-powerpoint) says more. The
dialog lists what each file shows differently from the PDF.

## After an update

A project remembers the version of Folio it was made with. After you update
Studio, it still opens. A notice at the foot of the window names both
versions, and *Pin Folio …* beside it moves the project to the new one.
Look through the pages once afterwards, as the layout may have changed.

*Help > About Folio Studio…* names the version, for
[reporting a problem](reporting.md).
