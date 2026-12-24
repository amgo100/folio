# Reporting a problem

A good report lets someone else see the same problem. It has four parts:

1. **The version.** In Folio Studio, *Help > About Folio Studio…* and
   *Copy*. For the command, what `folio --version` prints.
2. **What you did**, step by step, from opening the project.
3. **What you expected, and what happened instead.** Give the whole text
   of any error. For a wrong page, add a screenshot or the exported file,
   and say whether you saw it in the PDF, while presenting, in Word or in PowerPoint.
4. **The project**, as a zip: right-click its folder in File Explorer and
   choose *Compress to ZIP file*. If you can, first cut a copy down to the
   smallest project that still shows the problem.

## What must stay private

Folio's issues on GitHub are **public**: anyone can read them, and what is
posted there can be copied before you delete it.

**Never put these into a public issue**, as text, as a screenshot or in a
zip:

- an exam paper or mark scheme that pupils have not sat yet, or one you may
  use again,
- pupils' names, work, marks or any other data about them,
- anything whose copyright is someone else's, such as an exam board's
  questions.

Make a small project that shows the same problem with invented text
instead, and attach that. `folio new exam` is a good start. If the problem
shows only in the real project, say so in the issue without attaching it,
and give the project privately to the person who looks into it.

A zip of a project folder holds everything in it, the `out` folder and its
finished papers too. Look through it before you attach it.
