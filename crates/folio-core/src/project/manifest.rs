//! The project manifest, `folio.toml` (SPEC §4.1).

use ecow::{EcoString, eco_format};
use folio_syntax::{DiagSpan, DiagSpanKind, FileId};

use crate::diag::Fix;

use super::de::{Cx, Invalid, Table, Value, list};
use super::values::{
    ComponentName, Date, Edition, FIRST_PARTY_COMPONENTS, Lang, Name, PathPattern, ProjectPath,
    QualifiedName, RelativePath, Target, is_first_party, parse_component_name, parse_name,
    parse_qualified_name, parse_target,
};
use super::{ProjectError, Spanned};
use crate::diag::Diagnostic;
use crate::variants::condition;
use folio_component::{UNIVERSAL_FIELDS, suggest};

/// A parsed `folio.toml`: the project's entry point, pinned versions,
/// components, variants, numbering groups, formatting mode, output naming
/// and the leak check's allowlist.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Manifest {
    /// `[project]`.
    pub project: Project,
    /// `[components]`.
    pub components: Components,
    /// `[switches]`, in declaration order.
    pub switches: Vec<Switch>,
    /// `[variants.*]`, in declaration order.
    pub variants: Vec<Variant>,
    /// `[numbering-groups.*]`, in declaration order.
    pub numbering_groups: Vec<NumberingGroup>,
    /// `[formatting]`.
    pub formatting: Formatting,
    /// `[output]`.
    pub output: Output,
    /// `[leaks]`.
    pub leaks: Leaks,
}

/// `[project]`: the entry point, pinned versions, language and stylesheets.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Project {
    /// The content file that compilation starts from: the one `folio.toml`
    /// names, or the one chosen in its place, without a source location
    /// ([`Manifest::parse_for`]).
    pub entry: Spanned<ProjectPath>,
    /// The language edition (SPEC §2.4).
    pub edition: Spanned<Edition>,
    /// The compiler version that fixes output (SPEC §2.4).
    pub compiler: Spanned<semver::Version>,
    /// The document language, which chooses locale strings (SPEC §4.5).
    /// English when not given.
    pub lang: Spanned<Lang>,
    /// The project stylesheets, applied in order to every variant.
    pub styles: Vec<Spanned<ProjectPath>>,
    /// The date that scripts see as `today`, since there is no clock
    /// (SPEC §4.4). The command line can also supply one.
    pub today: Option<Spanned<Date>>,
    /// The shuffled versions, in declaration order (SPEC §6.4):
    /// every variant is built once for each. Empty when not given.
    pub versions: Vec<Spanned<Name>>,
}

/// `[components]`: the components a project uses (SPEC §3.6). First-party
/// components are declared without a source (`exam = {}`), others by path
/// or version; a project uses no component it does not declare
/// (D-1557-1).
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Components {
    /// Components declared by path or version, in declaration order.
    pub declared: Vec<ComponentDecl>,
    /// First-party components declared, in declaration order.
    pub first_party: Vec<Spanned<ComponentName>>,
    /// Where a declaration of a component the project does not declare
    /// yet goes in `folio.toml`, for the fix of an error that uses one;
    /// `None` when the file's `[components]` is written in a way the fix
    /// does not edit, such as an inline table.
    pub insert_at: Option<Insertion>,
}

impl Components {
    /// Whether a component is available: declared, first-party or not.
    pub fn is_enabled(&self, name: &str) -> bool {
        if FIRST_PARTY_COMPONENTS.contains(&name) {
            self.first_party.iter().any(|d| d.v.as_str() == name)
        } else {
            self.declared.iter().any(|d| d.name.v.as_str() == name)
        }
    }

    /// The fix that declares a first-party component in `folio.toml`: a
    /// line `name = {}` under `[components]`, which is added after the
    /// file's last line when it has none.
    pub fn declaration_fix(&self, component: &str) -> Option<Fix> {
        let insertion = self.insert_at.as_ref()?;
        let line = eco_format!("{component} = {{}}\n");
        let prefix = &insertion.prefix;
        let text = match insertion.header {
            true => eco_format!("{prefix}{line}"),
            false => eco_format!("{prefix}[components]\n{line}"),
        };
        let at = insertion.at;
        Some(Fix::replace(
            eco_format!("Declare the `{component}` component in folio.toml"),
            DiagSpan::from_range(insertion.file, at..at),
            text,
        ))
    }
}

/// Where [`Components::declaration_fix`] inserts a declaration.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Insertion {
    /// The manifest's file.
    pub file: FileId,
    /// The byte the declaration is inserted at.
    pub at: usize,
    /// Whether it goes under a `[components]` header already there;
    /// otherwise the header is inserted too.
    pub header: bool,
    /// What goes before the declaration, or before the header: line
    /// breaks, so that it starts a line, and a header a line after a blank
    /// one.
    pub prefix: EcoString,
}

impl Insertion {
    /// Where a declaration goes in a manifest's text: the start of the line
    /// after a `[components]` header, or the end of the file. `None` when
    /// the file declares components otherwise (`components = { .. }`,
    /// `components.exam = {}`).
    fn find(text: &str, file: FileId) -> Option<Self> {
        let mut at = 0;
        let mut other = false;
        for line in text.split_inclusive('\n') {
            let start = at;
            at += line.len();
            let code = line.split('#').next().unwrap_or("").trim();
            if let Some(header) = code.strip_prefix('[').and_then(|c| c.strip_suffix(']')) {
                let Some(key) = dotted_key(header) else {
                    continue;
                };
                if key == ["components"] && !other {
                    let ended = line.ends_with('\n');
                    return Some(Self {
                        file,
                        at: start + line.len(),
                        header: true,
                        prefix: if ended { "".into() } else { "\n".into() },
                    });
                }
                other |= key.first().is_some_and(|k| k == "components");
            } else if let Some((key, _)) = code.split_once('=') {
                other |= dotted_key(key)
                    .and_then(|key| key.into_iter().next())
                    .is_some_and(|k| k == "components");
            }
        }
        if other {
            return None;
        }
        let prefix = if text.is_empty() || text.ends_with("\n\n") {
            ""
        } else if text.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        Some(Self {
            file,
            at: text.len(),
            header: false,
            prefix: prefix.into(),
        })
    }
}

/// The parts of a TOML key written as `text`, a table's header without its
/// brackets or the left of an assignment, without spaces or quotes:
/// `["components", "exam"]` for ` "components" . exam `. `None` for a
/// key it cannot read so (`[[..]]`, quotes with escapes or dots inside).
fn dotted_key(text: &str) -> Option<Vec<String>> {
    if text.starts_with('[') {
        return None;
    }
    text.split('.')
        .map(|part| {
            let part = part.trim();
            let unquoted = part
                .strip_prefix('"')
                .and_then(|p| p.strip_suffix('"'))
                .or_else(|| part.strip_prefix('\'').and_then(|p| p.strip_suffix('\'')))
                .unwrap_or(part);
            (!unquoted.is_empty() && !unquoted.contains(['"', '\'', '\\']))
                .then(|| unquoted.to_owned())
        })
        .collect()
}

/// A component declared in `[components]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ComponentDecl {
    /// The component's name. Its namespace is the name, or the part after
    /// the scope for a scoped name (SPEC §3.6).
    pub name: Spanned<ComponentName>,
    /// Where it comes from.
    pub source: ComponentSource,
}

/// Where a declared component comes from.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum ComponentSource {
    /// A directory, relative to the project: `{ path = "../house-style" }`.
    Path(Spanned<RelativePath>),
    /// A published version: `{ version = "0.3" }`. The lockfile pins the
    /// exact version that matched.
    Version(Spanned<semver::VersionReq>),
}

/// A switch of `[switches]`: something that differs between variants, such
/// as who a copy is for, with the values it can have (SPEC §6.1, D-1329-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Switch {
    /// The switch's name, as `@variant[audience=teacher]`,
    /// `#in-variant(audience: ..)` and `switch.audience` write it.
    pub name: Spanned<Name>,
    /// Its values; at least one. The first is the value of a variant that
    /// gives none.
    pub values: Vec<Spanned<Name>>,
}

/// `[variants.<name>]`: a named output of the document (SPEC §6.1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Variant {
    /// The variant's name, as `@variant` rules and `variant` in scripts see
    /// it.
    pub name: Spanned<Name>,
    /// The targets it is built for; at least one.
    pub targets: Vec<Spanned<Target>>,
    /// Stylesheet overlays appended to the project styles, in order.
    pub styles: Vec<Spanned<ProjectPath>>,
    /// `outputs`: the packages' output files its PDF builds write beside
    /// the PDF, each named by the package's namespace and the output's
    /// name: `scan.marking` (D-1645-1).
    pub outputs: Vec<Spanned<QualifiedName>>,
    /// `office`: how its DOCX and PPTX outputs are written, in place of
    /// `[output] office` ([`Manifest::office`]).
    pub office: Option<Spanned<OfficeMode>>,
    /// The switches it gives a value, each with that value: `audience =
    /// "teacher"`. [`Manifest::switch_value`] adds the defaults.
    pub switches: Vec<(Name, Spanned<Name>)>,
}

/// `[numbering-groups.<name>]`: variants that agree on numbering (SPEC §6.1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct NumberingGroup {
    /// The group's name.
    pub name: Spanned<Name>,
    /// Its variants; each is declared, and in no other group.
    pub variants: Vec<Spanned<Name>>,
    /// The counters resolved on the group's common tree.
    pub shared_counters: Vec<Spanned<QualifiedName>>,
}

/// `[formatting]`: local or strict formatting (SPEC §5.4, §5.5).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Formatting {
    /// Whether content may carry formatting. Local when not given.
    pub mode: Spanned<FormattingMode>,
    /// In strict mode, the files it applies to; all files when empty.
    pub strict_paths: Vec<Spanned<PathPattern>>,
    /// The stylesheet that holds id rules for single elements.
    pub overrides_sheet: Option<Spanned<ProjectPath>>,
    /// Whether the overrides sheet may hold id rules in strict mode. True
    /// when not given.
    pub allow_overrides_sheet: Spanned<bool>,
    /// Whether a strict project may use components and packages that rely
    /// on local overrides. False when not given.
    pub allow_local_packages: Spanned<bool>,
    /// Whether strict mode's violations are listed as warnings rather than
    /// errors, in any mode: `folio build --strict=report` (SPEC §5.5).
    /// `folio.toml` cannot ask for it; it is false when parsed.
    pub report: bool,
}

impl Default for Formatting {
    fn default() -> Self {
        Self {
            mode: Spanned::detached(FormattingMode::Local),
            strict_paths: Vec::new(),
            overrides_sheet: None,
            allow_overrides_sheet: Spanned::detached(true),
            allow_local_packages: Spanned::detached(false),
            report: false,
        }
    }
}

/// Whether content may carry formatting (SPEC §5.5).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum FormattingMode {
    /// Local overrides in content are allowed and tracked.
    Local,
    /// Stylesheets are the only source of formatting.
    Strict,
}

/// `[leaks]`: whether builds run the leak check, and its allowlist (SPEC
/// §4.1, §6.4).
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Leaks {
    /// `check`: whether every build runs the leak check without being
    /// asked; `None` when not given, when a project with two or more
    /// variants in a numbering group runs it (D-602-1). Strict mode and CI
    /// builds run it whatever this says.
    pub check: Option<Spanned<bool>>,
    /// Phrases the text search may find in any output of the project
    /// without reporting a leak: a match that lies within one of them, as
    /// the search compares text (letters and digits, without case), is not
    /// reported. Each has a letter or a digit.
    pub allow: Vec<Spanned<EcoString>>,
}

/// `[output]`: where outputs are written (SPEC §6.4).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Output {
    /// The path of each output file.
    /// `out/{dir}/{stem}-{variant}-{version}.{ext}` when not given.
    pub path: Spanned<OutputPattern>,
    /// `embed-fonts`: whether DOCX and PPTX outputs embed the
    /// fonts they use, where the fonts' licences allow (SPEC §2.5,
    /// D-113-1, D-1885-1). `false` when not given.
    pub embed_fonts: Spanned<bool>,
    /// `pdf-standard`: the accessibility standard PDF outputs are written
    /// for (SPEC §11.1, D-162-1). PDF/UA-1 when not given.
    pub pdf_standard: Spanned<PdfStandard>,
    /// `office`: how DOCX and PPTX outputs are written (SPEC §11.5,
    /// D-2031-1), where a variant does not say ([`Manifest::office`]). To
    /// match the PDF when not given.
    pub office: Spanned<OfficeMode>,
}

/// How DOCX and PPTX outputs are written (SPEC §11.5, D-2031-1).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum OfficeMode {
    /// With Office's standard formatting, to be edited in Word and
    /// PowerPoint.
    #[default]
    Editable,
    /// As close to the PDF as Office allows.
    MatchPdf,
}

impl OfficeMode {
    /// The key of `[output]` and `[variants.<name>]` that chooses it.
    pub const KEY: &str = "office";

    /// The mode of a name, as `folio.toml` and `--office` write it.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "editable" => Some(Self::Editable),
            "match-pdf" => Some(Self::MatchPdf),
            _ => None,
        }
    }

    /// Its name, as `folio.toml` writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Editable => "editable",
            Self::MatchPdf => "match-pdf",
        }
    }

    fn parse(text: &str) -> Result<Self, Invalid> {
        Self::from_name(text).ok_or_else(|| {
            Invalid::new(eco_format!("unknown Office mode `{text}`"))
                .with_hint("the modes are `editable` and `match-pdf`")
        })
    }
}

/// The accessibility standard of PDF outputs (SPEC §11.1).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum PdfStandard {
    /// PDF/UA-1, as PDF 1.7.
    #[default]
    Ua1,
    /// PDF/UA-2, as PDF 2.0, with formulas as MathML.
    Ua2,
}

impl PdfStandard {
    /// The key of `[output]` that chooses it.
    pub const KEY: &str = "pdf-standard";

    fn parse(text: &str) -> Result<Self, Invalid> {
        match text {
            "ua-1" => Ok(Self::Ua1),
            "ua-2" => Ok(Self::Ua2),
            _ => Err(Invalid::new(eco_format!("unknown PDF standard `{text}`"))
                .with_hint("the standards are `ua-1` and `ua-2`")),
        }
    }
}

impl Default for Output {
    fn default() -> Self {
        Self {
            path: Spanned::detached(OutputPattern::default()),
            embed_fonts: Spanned::detached(false),
            pdf_standard: Spanned::detached(PdfStandard::default()),
            office: Spanned::detached(OfficeMode::default()),
        }
    }
}

/// The path of an output file, relative to the project, with the
/// placeholders `{dir}` (the entry file's directory in the project),
/// `{stem}` (its name without extension), `{variant}`, `{version}` and
/// `{ext}` (the target's file extension).
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct OutputPattern(EcoString);

impl OutputPattern {
    const PLACEHOLDERS: &[&str] = &["dir", "stem", "variant", "version", "ext"];

    /// The pattern as written, normalised.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the pattern uses a placeholder, given without braces.
    pub fn uses(&self, placeholder: &str) -> bool {
        self.0.contains(&format!("{{{placeholder}}}"))
    }

    /// The path of one output file. `variant` is `None` for a project
    /// without variants, which leaves `{variant}` out together with one
    /// separator (`-`, `_`, `.` or `/`): the one after it when it starts a
    /// path segment, the one before it otherwise; but where that would leave
    /// a file name without a stem, `{variant}` becomes `{stem}`. So
    /// `out/{stem}-{variant}.{ext}` gives `out/main.pdf`. `version` is
    /// `None` for a project without versions, which leaves `{version}` out
    /// in the same way, before `{variant}`. So is `{dir}`, first of all, for
    /// an `entry` at the top of the project.
    pub fn resolve(
        &self,
        entry: &ProjectPath,
        variant: Option<&str>,
        version: Option<&str>,
        ext: &str,
    ) -> EcoString {
        let (dir, stem) = (entry.directory(), entry.stem());
        let mut pattern = self.0.clone();
        if dir.is_empty() {
            pattern = without(&pattern, "{dir}");
        }
        if version.is_none() {
            pattern = without(&pattern, "{version}");
        }
        if variant.is_none() {
            pattern = without(&pattern, "{variant}");
        }
        // One pass, so braces in a substituted value are left alone.
        let mut out = EcoString::new();
        let mut rest = pattern.as_str();
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let close = rest[open..].find('}').map_or(rest.len(), |c| open + c);
            out.push_str(match &rest[open + 1..close] {
                "dir" => dir,
                "stem" => stem,
                "variant" => variant.unwrap_or_default(),
                "version" => version.unwrap_or_default(),
                "ext" => ext,
                other => other,
            });
            rest = rest.get(close + 1..).unwrap_or_default();
        }
        out.push_str(rest);
        out
    }

    fn parse(text: &str) -> Result<Self, Invalid> {
        if text.ends_with('/') {
            return Err(Invalid::new("the output path names a directory")
                .with_hint("end it with a file name, such as `out/{stem}-{variant}.{ext}`"));
        }
        let mut rest = text;
        while let Some(open) = rest.find(['{', '}']) {
            let after = &rest[open + 1..];
            let close = after.find('}').filter(|_| rest[open..].starts_with('{'));
            let Some(close) = close else {
                return Err(
                    Invalid::new(eco_format!("unmatched brace in `{text}`")).with_hint(
                        eco_format!("placeholders are {}", braced(Self::PLACEHOLDERS)),
                    ),
                );
            };
            let name = &after[..close];
            if !Self::PLACEHOLDERS.contains(&name) {
                let error = Invalid::new(eco_format!("unknown placeholder `{{{name}}}`"));
                return Err(match suggest(name, Self::PLACEHOLDERS) {
                    Some(close) => error.with_hint(eco_format!("did you mean `{{{close}}}`?")),
                    None => error.with_hint(eco_format!(
                        "placeholders are {}",
                        braced(Self::PLACEHOLDERS)
                    )),
                });
            }
            rest = &after[close + 1..];
        }
        let path = ProjectPath::parse(text).map_err(|mut invalid| {
            invalid
                .hints
                .push("outputs are written inside the project directory".into());
            invalid
        })?;
        Ok(Self(path.as_str().into()))
    }
}

/// An output pattern with every `placeholder` (`{dir}`, `{variant}` or `{version}`)
/// left out, with the separator after it when it starts a path segment, or
/// the one before it otherwise. One that would leave a file name without a
/// stem, as in `out/{variant}.{ext}`, becomes `{stem}` instead.
fn without(pattern: &str, placeholder: &str) -> EcoString {
    const SEPARATORS: &[char] = &['-', '_', '.', '/'];
    let mut out = EcoString::new();
    let mut rest = pattern;
    while let Some(at) = rest.find(placeholder) {
        let before = &rest[..at];
        let after = &rest[at + placeholder.len()..];
        let starts_segment = before.is_empty() || before.ends_with('/');
        let names_file = after.starts_with('.') && !after.contains('/');
        if starts_segment && names_file {
            out.push_str(before);
            out.push_str("{stem}");
            rest = after;
        } else if starts_segment {
            out.push_str(before);
            rest = after.strip_prefix(SEPARATORS).unwrap_or(after);
        } else {
            out.push_str(before.strip_suffix(SEPARATORS).unwrap_or(before));
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

impl Default for OutputPattern {
    fn default() -> Self {
        Self("out/{dir}/{stem}-{variant}-{version}.{ext}".into())
    }
}

impl std::fmt::Debug for OutputPattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.0.as_str(), f)
    }
}

fn braced(names: &[&str]) -> EcoString {
    let names: Vec<String> = names.iter().map(|n| format!("{{{n}}}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    list(&names)
}

impl Manifest {
    /// The compiler version that the text of a `folio.toml` pins, read
    /// without checking the rest of the file, or `None` when the file has no
    /// valid `project.compiler`. `file` is the id that the span points into.
    ///
    /// A host reads the pin this way before it parses the manifest, so that
    /// a manifest written for another compiler version, with keys or an
    /// edition this version does not know, is handed to the version it pins
    /// (SPEC §2.4).
    pub fn compiler_pin(text: &str, file: FileId) -> Option<Spanned<semver::Version>> {
        let mut cx = Cx::new(file);
        let doc = cx.parse(text);
        let project = Table::root(&doc)
            .get("project")?
            .table(&mut cx, "`[project]`".into())?;
        project.get("compiler")?.parse(&mut cx, parse_compiler)
    }

    /// Parse the text of a `folio.toml`. `file` is the id that the spans of
    /// the model and of errors point into.
    ///
    /// Returns every error found, in source order.
    pub fn parse(text: &str, file: FileId) -> Result<Self, Vec<ProjectError>> {
        Self::parse_for(text, file, None)
    }

    /// [`Manifest::parse`], with another content file of the project as the
    /// entry where `entry` is given, in place of the one `project.entry`
    /// names: a project that holds several documents, such as one per
    /// lesson, is built for the one chosen (SPEC §4.1, D-2097-1). The
    /// output path is checked for that entry, and must keep its outputs
    /// apart from the other documents'.
    pub fn parse_for(
        text: &str,
        file: FileId,
        entry: Option<&ProjectPath>,
    ) -> Result<Self, Vec<ProjectError>> {
        let mut cx = Cx::new(file);
        let doc = cx.parse(text);
        let root = Table::root(&doc);
        root.check_keys(
            &mut cx,
            &[
                "project",
                "components",
                "switches",
                "variants",
                "numbering-groups",
                "formatting",
                "output",
                "leaks",
            ],
        );

        let mut project = match root.get("project") {
            Some(value) => value
                .table(&mut cx, "`[project]`".into())
                .and_then(|table| read_project(&mut cx, &table)),
            None => {
                cx.error(0..0, "missing table `[project]`").hint(
                    "a manifest starts with `[project]`, which names at least `entry`, `edition` \
                     and `compiler`",
                );
                None
            }
        };

        // The entry `folio.toml` names, where another is built.
        let mut declared = None;
        if let (Some(project), Some(entry)) = (&mut project, entry) {
            let chosen = Spanned::detached(entry.clone());
            declared = Some(std::mem::replace(&mut project.entry, chosen).v);
        }

        let components = root
            .get("components")
            .and_then(|v| v.table(&mut cx, "`[components]`".into()))
            .map(|table| read_components(&mut cx, &table))
            .unwrap_or_default();
        let components = Components {
            insert_at: Insertion::find(text, file),
            ..components
        };

        let switches = root
            .get("switches")
            .and_then(|v| v.table(&mut cx, "`[switches]`".into()))
            .map(|table| read_switches(&mut cx, &table))
            .unwrap_or_default();

        let variants = root
            .get("variants")
            .and_then(|v| v.table(&mut cx, "`[variants]`".into()))
            .map(|table| read_variants(&mut cx, &table, &switches))
            .unwrap_or_default();

        let numbering_groups = root
            .get("numbering-groups")
            .and_then(|v| v.table(&mut cx, "`[numbering-groups]`".into()))
            .map(|table| read_numbering_groups(&mut cx, &table, &variants))
            .unwrap_or_default();

        let formatting = root
            .get("formatting")
            .and_then(|v| v.table(&mut cx, "`[formatting]`".into()))
            .map(|table| read_formatting(&mut cx, &table))
            .unwrap_or_default();

        let output = root
            .get("output")
            .and_then(|v| v.table(&mut cx, "`[output]`".into()))
            .map(|table| {
                let entry = project.as_ref().map(|p| &p.entry.v);
                let versions = project.as_ref().map_or(&[][..], |p| &p.versions[..]);
                read_output(
                    &mut cx,
                    &table,
                    &variants,
                    versions,
                    entry,
                    declared.as_ref(),
                    &components,
                )
            })
            .unwrap_or_default();

        let leaks = root
            .get("leaks")
            .and_then(|v| v.table(&mut cx, "`[leaks]`".into()))
            .map(|table| read_leaks(&mut cx, &table))
            .unwrap_or_default();

        // With the default output path, outputs can still meet in one file
        // through the names of variants and versions; it is reported at
        // the version that brings the second.
        if output.path.span.is_detached()
            && let Some(project) = &project
            && !project.versions.is_empty()
        {
            let files = output_files(
                &OutputPattern::default(),
                &variants,
                &project.versions,
                &project.entry.v,
            );
            if let Some((file, version)) = same_file(&files) {
                let range = match version.map(|v| v.span.get()) {
                    Some(DiagSpanKind::Range { range, .. }) => range,
                    _ => 0..0,
                };
                cx.error(
                    range,
                    eco_format!("two outputs would be written to `{file}`"),
                )
                .hint("rename a variant or version, or set `[output] path`");
            }
        }

        let manifest = project.map(|project| Self {
            project,
            components,
            switches,
            variants,
            numbering_groups,
            formatting,
            output,
            leaks,
        });
        cx.finish(manifest)
    }

    /// Warnings, for a build of `variant`, about a `lang` whose language is
    /// not an ISO 639 code (D-591-1). It does not depend on the variant any more, which the
    /// signature keeps for its callers. A declared component that cannot be
    /// hosted is reported with the components
    /// ([`crate::component::unhosted`]).
    pub fn not_implemented(&self, _variant: Option<&Name>) -> Vec<Diagnostic> {
        let given = |span: DiagSpan| !matches!(span.get(), DiagSpanKind::Detached);
        let mut out = Vec::new();
        // D-591-1: a tag whose language is not an ISO 639 code is used,
        // with no rules of its own.
        let lang = &self.project.lang;
        if given(lang.span)
            && let Some(message) = crate::locale::unknown_language(lang.v.as_str())
        {
            out.push(
                Diagnostic::warning(lang.span, message)
                    .with_hint("write a language code such as `en`, `pl` or `de`"),
            );
        }
        out
    }

    /// The variant with the given name.
    pub fn variant(&self, name: &str) -> Option<&Variant> {
        self.variants.iter().find(|v| v.name.v.as_str() == name)
    }

    /// The value of a switch in a variant, or in the only build of a project
    /// without variants: what the variant gives it, or else the first of its
    /// values. `None` for a switch the project does not declare.
    pub fn switch_value(&self, variant: Option<&Name>, switch: &str) -> Option<&Name> {
        let declared = self.switches.iter().find(|s| s.name.v.as_str() == switch)?;
        variant
            .and_then(|v| self.variant(v.as_str()))
            .and_then(|v| v.switches.iter().find(|(name, _)| name.as_str() == switch))
            .map(|(_, value)| &value.v)
            .or_else(|| declared.values.first().map(|v| &v.v))
    }

    /// The value of every switch in a variant, in the order the project
    /// declares them ([`Manifest::switch_value`]).
    pub fn switch_values(&self, variant: Option<&Name>) -> Vec<(Name, Name)> {
        self.switches
            .iter()
            .filter_map(|switch| {
                let value = self.switch_value(variant, switch.name.v.as_str())?;
                Some((switch.name.v.clone(), value.clone()))
            })
            .collect()
    }

    /// How the DOCX and PPTX outputs of a variant are written: as it says,
    /// or else as `[output]` does (D-2031-1).
    pub fn office(&self, variant: Option<&Name>) -> Spanned<OfficeMode> {
        variant
            .and_then(|v| self.variant(v.as_str())?.office)
            .unwrap_or(self.output.office)
    }

    /// The numbering group a variant belongs to, if any.
    pub fn numbering_group(&self, variant: &str) -> Option<&NumberingGroup> {
        self.numbering_groups
            .iter()
            .find(|g| g.variants.iter().any(|v| v.v.as_str() == variant))
    }

    /// The path, relative to the project, that a build of a variant for a
    /// target writes its output to (SPEC §6.4): `[output] path` with the
    /// entry file's stem, the variant and the target's extension. `None`
    /// when the target writes no file. `variant` is `None` for a project
    /// without variants. The build has no version, so in a project with
    /// versions it writes no file, and this is `None`: only the versions
    /// are written (SPEC §6.4), never the paper in source order. See
    /// [`Manifest::versioned_output_path`].
    pub fn output_path(&self, variant: Option<&Name>, target: Target) -> Option<EcoString> {
        if !self.project.versions.is_empty() {
            return None;
        }
        self.versioned_output_path(variant, None, target)
    }

    /// [`Manifest::output_path`] of a build of one shuffled version (SPEC
    /// §6.4); `version` is `None` for a project without
    /// versions.
    pub fn versioned_output_path(
        &self,
        variant: Option<&Name>,
        version: Option<&Name>,
        target: Target,
    ) -> Option<EcoString> {
        let ext = target.extension()?;
        let variant = variant.map(Name::as_str);
        let version = version.map(Name::as_str);
        Some(
            self.output
                .path
                .v
                .resolve(&self.project.entry.v, variant, version, ext),
        )
    }

    /// The versions every variant is built in: each declared version, or
    /// `None` alone for a project without versions (SPEC §6.4).
    pub fn version_keys(&self) -> Vec<Option<Name>> {
        if self.project.versions.is_empty() {
            vec![None]
        } else {
            self.project
                .versions
                .iter()
                .map(|v| Some(v.v.clone()))
                .collect()
        }
    }
}

fn read_project(cx: &mut Cx, table: &Table<'_>) -> Option<Project> {
    table.check_keys(
        cx,
        &[
            "entry", "edition", "compiler", "lang", "styles", "today", "versions",
        ],
    );
    let entry = table
        .require(cx, "entry")
        .and_then(|v| v.parse(cx, |s| ProjectPath::parse_file(s, "fol", "a content file")));
    let edition = table
        .require(cx, "edition")
        .and_then(|v| v.parse(cx, Edition::parse));
    let compiler = table
        .require(cx, "compiler")
        .and_then(|v| v.parse(cx, parse_compiler));
    let lang = match table.get("lang") {
        Some(v) => v.parse(cx, Lang::parse),
        None => Some(Spanned::detached(Lang::english())),
    };
    let styles = table
        .get("styles")
        .map(|v| stylesheets(cx, v))
        .unwrap_or_default();
    let today = table.get("today").and_then(|v| {
        let (year, month, day) = v.date(cx)?;
        Some(cx.spanned(Date { year, month, day }, v.span.clone()))
    });
    let versions = table
        .get("versions")
        .map(|v| read_versions(cx, v))
        .unwrap_or_default();
    Some(Project {
        versions,
        entry: entry?,
        edition: edition?,
        compiler: compiler?,
        lang: lang?,
        styles,
        today,
    })
}

/// `project.versions`: names, at least one, none given twice, and no two
/// that differ only in case, which would name the same output file on a
/// file system that ignores case.
fn read_versions(cx: &mut Cx, value: &Value<'_>) -> Vec<Spanned<Name>> {
    let mut versions: Vec<Spanned<Name>> = Vec::new();
    let items = value.array(cx).unwrap_or_default();
    if value.is_empty_array() {
        cx.error(value.span.clone(), "`versions` lists no version")
            .hint("list each version, such as `versions = [\"A\", \"B\"]`, or leave the key out");
    }
    for item in items {
        let Some(version) = item.parse(cx, parse_name) else {
            continue;
        };
        let text = version.v.as_str();
        if let Some(other) = versions
            .iter()
            .find(|v| v.v.as_str().eq_ignore_ascii_case(text))
        {
            if other.v == version.v {
                cx.error(item.span.clone(), "duplicate item in `versions`");
            } else {
                cx.error(
                    item.span.clone(),
                    eco_format!("versions `{}` and `{text}` differ only in case", other.v),
                )
                .hint("their output files would have the same name on some file systems");
            }
        } else {
            versions.push(version);
        }
    }
    versions
}

fn parse_compiler(text: &str) -> Result<semver::Version, Invalid> {
    semver::Version::parse(text).map_err(|_| {
        let invalid = Invalid::new(eco_format!("`{text}` is not a compiler version"));
        if text == "current" {
            invalid.with_hint(
                "the manifest pins a version; `--compiler current` builds with the running \
                 compiler for one build",
            )
        } else {
            invalid.with_hint("pin an exact version, such as `1.2.0`")
        }
    })
}

fn stylesheets(cx: &mut Cx, value: &Value<'_>) -> Vec<Spanned<ProjectPath>> {
    value.parse_list(cx, |s| ProjectPath::parse_file(s, "fsty", "a stylesheet"))
}

fn read_components(cx: &mut Cx, table: &Table<'_>) -> Components {
    let mut components = Components::default();
    for (key, value) in table.entries() {
        if key.name == "disable" {
            // D-1557-1: first-party components are used where declared, so
            // there is nothing to switch off.
            cx.error(
                key.span.clone(),
                "`disable` is not needed: a project uses only the components it declares",
            )
            .hint(eco_format!(
                "remove `disable`, and declare each first-party component the project uses, \
                 such as `exam = {{}}`; they are {}",
                list(FIRST_PARTY_COMPONENTS)
            ));
            continue;
        }

        let name = match parse_component_name(key.name) {
            Ok(name) => name,
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        // The world keeps the files of a first-party component carried as
        // a package under `@<name>` (D-1588-1), so no package's scope may
        // be one's name.
        if let Some(scope) = name
            .as_str()
            .strip_prefix('@')
            .and_then(|scoped| scoped.split_once('/'))
            .map(|(scope, _)| scope)
            .filter(|scope| FIRST_PARTY_COMPONENTS.contains(scope))
        {
            cx.error(
                key.span.clone(),
                eco_format!(
                    "the scope `@{scope}` is reserved: `{scope}` is a first-party component"
                ),
            )
            .hint("give the package another scope, such as `@school/..`");
            continue;
        }
        if is_first_party(&name) {
            let Some(entry) = value.table(cx, eco_format!("component `{name}`")) else {
                cx.hint(eco_format!(
                    "a first-party component is declared without a source: `{name} = {{}}`"
                ));
                continue;
            };
            if !entry.entries().is_empty() {
                cx.error(
                    entry.span(),
                    eco_format!(
                        "`{name}` is a first-party component, pinned with the compiler, so it \
                         has no `path` or `version`"
                    ),
                )
                .hint(eco_format!("declare it as `{name} = {{}}`"));
                continue;
            }
            components
                .first_party
                .push(cx.spanned(name, key.span.clone()));
            continue;
        }

        let Some(entry) = value.table(cx, eco_format!("component `{name}`")) else {
            continue;
        };
        entry.check_keys(cx, &["path", "version"]);
        let path = entry.get("path").map(|v| v.parse(cx, RelativePath::parse));
        let version = entry.get("version").map(|v| v.parse(cx, parse_version_req));
        let source = match (path, version) {
            (Some(path), None) => path.map(ComponentSource::Path),
            (None, Some(version)) => version.map(ComponentSource::Version),
            (Some(_), Some(_)) => {
                cx.error(
                    entry.span(),
                    eco_format!("component `{name}` has both `path` and `version`"),
                )
                .hint("a component comes either from a directory or from a published version");
                None
            }
            (None, None) => {
                cx.error(entry.span(), eco_format!("component `{name}` needs `path` or `version`"))
                    .hint(eco_format!(
                        "write `{name} = {{ path = \"../{name}\" }}` or `{name} = {{ version = \"1.0\" }}`"
                    ));
                None
            }
        };
        if let Some(source) = source {
            components.declared.push(ComponentDecl {
                name: cx.spanned(name, key.span.clone()),
                source,
            });
        }
    }
    components
}

fn parse_version_req(text: &str) -> Result<semver::VersionReq, Invalid> {
    semver::VersionReq::parse(text).map_err(|_| {
        Invalid::new(eco_format!("`{text}` is not a version requirement"))
            .with_hint("write a version such as `0.3` or `1.2.0`")
    })
}

/// The keys of `[variants.<name>]` that are not switches.
const VARIANT_KEYS: &[&str] = &["targets", "styles", "outputs", OfficeMode::KEY];

/// Whether a switch cannot have a name: a variant's own keys, which
/// `[variants.<name>]` reads, and the fields that `#in-variant` has beside
/// switches.
fn is_reserved_switch(name: &str) -> bool {
    VARIANT_KEYS.contains(&name)
        || [
            condition::VARIANT,
            condition::VARIANTS,
            condition::SWITCHES,
            "body",
        ]
        .contains(&name)
        || UNIVERSAL_FIELDS.contains(&name)
}

fn read_switches(cx: &mut Cx, table: &Table<'_>) -> Vec<Switch> {
    let mut switches = Vec::new();
    for (key, value) in table.entries() {
        let name = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        if is_reserved_switch(key.name) {
            let error = cx.error(
                key.span.clone(),
                eco_format!("a switch cannot be called `{}`", key.name),
            );
            error.hint(if VARIANT_KEYS.contains(&key.name) {
                eco_format!(
                    "`{}` in `[variants.<name>]` has a meaning already",
                    key.name
                )
            } else {
                eco_format!("`#in-variant({}: ..)` has a meaning already", key.name)
            });
        }
        let values = value.parse_list(cx, parse_name);
        if values.is_empty() && value.is_empty_array() {
            cx.error(
                value.span.clone(),
                eco_format!("switch `{}` has no values", key.name),
            )
            .hint("list its values, the usual one first: `[\"student\", \"teacher\"]`");
        }
        switches.push(Switch { name, values });
    }
    switches
}

fn read_variants(cx: &mut Cx, table: &Table<'_>, switches: &[Switch]) -> Vec<Variant> {
    let keys: Vec<&str> = VARIANT_KEYS
        .iter()
        .copied()
        .chain(switches.iter().map(|s| s.name.v.as_str()))
        .collect();
    let mut variants = Vec::new();
    for (key, value) in table.entries() {
        let name = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        let Some(entry) = value.table(cx, eco_format!("`[variants.{}]`", key.name)) else {
            continue;
        };
        entry.check_keys(cx, &keys);
        let targets = match entry.require(cx, "targets") {
            Some(v) => {
                let targets = v.parse_list(cx, parse_target);
                if targets.is_empty() && v.is_empty_array() {
                    cx.error(
                        v.span.clone(),
                        eco_format!("variant `{}` has no targets", key.name),
                    )
                    .hint("list at least one of `pdf`, `docx`, `pptx` and `live`");
                }
                targets
            }
            None => Vec::new(),
        };
        let styles = entry
            .get("styles")
            .map(|v| stylesheets(cx, v))
            .unwrap_or_default();
        let outputs = entry
            .get("outputs")
            .map(|v| v.parse_list(cx, parse_qualified_name))
            .unwrap_or_default();
        let office = entry
            .get(OfficeMode::KEY)
            .and_then(|v| v.parse(cx, OfficeMode::parse));
        let mut given = Vec::new();
        for switch in switches {
            let name = &switch.name.v;
            if is_reserved_switch(name.as_str()) {
                continue;
            }
            let value = entry.get(name.as_str());
            let Some(value) = value.and_then(|v| v.parse(cx, parse_name)) else {
                continue;
            };
            if !switch.values.iter().any(|v| v.v == value.v) {
                let values: Vec<&str> = switch.values.iter().map(|v| v.v.as_str()).collect();
                // A switch without values has an error of its own.
                if !values.is_empty() {
                    let text = value.v.as_str();
                    let range = match value.span.get() {
                        DiagSpanKind::Range { range, .. } => range,
                        _ => 0..0,
                    };
                    let error = cx.error(
                        range,
                        eco_format!("the switch `{name}` has no value `{text}`"),
                    );
                    error.hint(match suggest(text, &values) {
                        Some(close) => eco_format!("did you mean `{close}`?"),
                        None => eco_format!("expected {}", list(&values)),
                    });
                }
                continue;
            }
            given.push((name.clone(), value));
        }
        variants.push(Variant {
            name,
            targets,
            styles,
            outputs,
            office,
            switches: given,
        });
    }
    variants
}

fn read_numbering_groups(
    cx: &mut Cx,
    table: &Table<'_>,
    variants: &[Variant],
) -> Vec<NumberingGroup> {
    let declared: Vec<&str> = variants.iter().map(|v| v.name.v.as_str()).collect();
    let mut groups: Vec<NumberingGroup> = Vec::new();
    for (key, value) in table.entries() {
        let name = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        let Some(entry) = value.table(cx, eco_format!("`[numbering-groups.{}]`", key.name)) else {
            continue;
        };
        entry.check_keys(cx, &["variants", "shared-counters"]);

        let mut members = Vec::new();
        if let Some(v) = entry.require(cx, "variants") {
            let items = v.array(cx).unwrap_or_default();
            if v.is_empty_array() {
                cx.error(
                    v.span.clone(),
                    eco_format!("numbering group `{}` has no variants", key.name),
                );
            }
            for item in items {
                let Some(variant) = item.parse(cx, parse_name) else {
                    continue;
                };
                let text = variant.v.as_str();
                if !declared.contains(&text) {
                    let error = cx.error(
                        item.span.clone(),
                        eco_format!("no variant `{text}` is declared"),
                    );
                    match suggest(text, &declared) {
                        Some(close) => error.hint(eco_format!("did you mean `{close}`?")),
                        None => error.hint(eco_format!("declare it in `[variants.{text}]`")),
                    };
                } else if members.iter().any(|m: &Spanned<Name>| m.v == variant.v) {
                    cx.error(
                        item.span.clone(),
                        eco_format!("duplicate item in `variants`"),
                    );
                } else if let Some(other) = groups
                    .iter()
                    .find(|g| g.variants.iter().any(|m| m.v == variant.v))
                {
                    cx.error(
                        item.span.clone(),
                        eco_format!(
                            "variant `{text}` is already in numbering group `{}`",
                            other.name.v
                        ),
                    )
                    .hint("a variant belongs to at most one numbering group");
                } else {
                    members.push(variant);
                }
            }
        }

        let shared_counters = entry
            .get("shared-counters")
            .map(|v| v.parse_list(cx, parse_qualified_name))
            .unwrap_or_default();
        groups.push(NumberingGroup {
            name,
            variants: members,
            shared_counters,
        });
    }
    groups
}

fn read_formatting(cx: &mut Cx, table: &Table<'_>) -> Formatting {
    table.check_keys(
        cx,
        &[
            "mode",
            "strict-paths",
            "overrides-sheet",
            "allow-overrides-sheet",
            "allow-local-packages",
        ],
    );
    let mut formatting = Formatting::default();
    let mode = table.get("mode").map(|v| {
        v.parse(cx, |s| match s {
            "local" => Ok(FormattingMode::Local),
            "strict" => Ok(FormattingMode::Strict),
            _ => Err(Invalid::new(eco_format!("unknown formatting mode `{s}`"))
                .with_hint("the modes are `local` and `strict`")),
        })
    });
    // An invalid mode is reported once, without errors that depend on it.
    let mode_valid = !matches!(mode, Some(None));
    if let Some(Some(mode)) = mode {
        formatting.mode = mode;
    }
    if let Some(v) = table.get("strict-paths") {
        formatting.strict_paths = v.parse_list(cx, PathPattern::parse);
        if mode_valid && formatting.mode.v == FormattingMode::Local {
            cx.error(v.span.clone(), "`strict-paths` applies only in strict mode")
                .hint("set `mode = \"strict\"` to make these paths strict");
        }
    }
    formatting.overrides_sheet = table
        .get("overrides-sheet")
        .and_then(|v| v.parse(cx, |s| ProjectPath::parse_file(s, "fsty", "a stylesheet")));
    for (key, field) in [
        (
            "allow-overrides-sheet",
            &mut formatting.allow_overrides_sheet,
        ),
        ("allow-local-packages", &mut formatting.allow_local_packages),
    ] {
        if let Some(v) = table.get(key)
            && let Some(b) = v.bool(cx)
        {
            *field = cx.spanned(b, v.span.clone());
        }
    }
    formatting
}

fn read_leaks(cx: &mut Cx, table: &Table<'_>) -> Leaks {
    table.check_keys(cx, &["allow", "check"]);
    let check = table
        .get("check")
        .and_then(|v| v.bool(cx).map(|b| cx.spanned(b, v.span.clone())));
    let allow = table
        .get("allow")
        .map(|v| {
            v.parse_list(cx, |phrase| {
                if phrase.chars().any(char::is_alphanumeric) {
                    Ok(EcoString::from(phrase))
                } else {
                    Err(Invalid::new("an allowed phrase needs a letter or a digit")
                        .with_hint("the leak check compares only letters and digits"))
                }
            })
        })
        .unwrap_or_default();
    Leaks { check, allow }
}

fn read_output(
    cx: &mut Cx,
    table: &Table<'_>,
    variants: &[Variant],
    versions: &[Spanned<Name>],
    entry: Option<&ProjectPath>,
    declared: Option<&ProjectPath>,
    components: &Components,
) -> Output {
    table.check_keys(
        cx,
        &["embed-fonts", OfficeMode::KEY, "path", PdfStandard::KEY],
    );
    let embed_fonts = table
        .get("embed-fonts")
        .and_then(|v| v.bool(cx).map(|b| cx.spanned(b, v.span.clone())))
        .unwrap_or_else(|| Spanned::detached(false));
    let pdf_standard = table
        .get(PdfStandard::KEY)
        .and_then(|v| v.parse(cx, PdfStandard::parse))
        .unwrap_or_else(|| Spanned::detached(PdfStandard::default()));
    let office = table
        .get(OfficeMode::KEY)
        .and_then(|v| v.parse(cx, OfficeMode::parse))
        .unwrap_or_else(|| Spanned::detached(OfficeMode::default()));
    let fallback = || Output {
        embed_fonts,
        pdf_standard,
        office,
        ..Output::default()
    };
    let Some(path) = table
        .get("path")
        .and_then(|v| v.parse(cx, OutputPattern::parse))
    else {
        return fallback();
    };
    let Some(range) = table.get("path").map(|v| v.span.clone()) else {
        return fallback();
    };

    // Two outputs must not share a file.
    let mut shared = false;
    let writes_file = |v: &Variant| v.targets.iter().any(|t| t.v.extension().is_some());
    if !path.v.uses("variant") && variants.iter().filter(|v| writes_file(v)).count() > 1 {
        shared = true;
        cx.error(range.clone(), "every variant writes to the same file")
            .hint("add `{variant}` to the path");
    }
    let writes_any = if variants.is_empty() {
        Target::Pdf.extension().is_some()
    } else {
        variants.iter().any(writes_file)
    };
    if !path.v.uses("version") && versions.len() > 1 && writes_any {
        shared = true;
        cx.error(range.clone(), "every version writes to the same file")
            .hint("add `{version}` to the path");
    }
    let file_targets = |v: &Variant| {
        v.targets
            .iter()
            .filter(|t| t.v.extension().is_some())
            .count()
    };
    if !path.v.uses("ext")
        && let Some(variant) = variants.iter().find(|v| file_targets(v) > 1)
    {
        shared = true;
        cx.error(
            range.clone(),
            eco_format!(
                "the targets of variant `{}` write to the same file",
                variant.name.v
            ),
        )
        .hint("add `{ext}` to the path");
    }

    // No output replaces a file the project is made of. The first file
    // that a build would write there is reported.
    if let Some(entry) = entry {
        let files = output_files(&path.v, variants, versions, entry);
        if let Some(invalid) = files
            .iter()
            .find_map(|(file, _)| reserved_output(file, entry, components))
        {
            cx.invalid(range.clone(), invalid);
        }
        if !shared && let Some((file, _)) = same_file(&files) {
            cx.error(
                range.clone(),
                eco_format!("two outputs would be written to `{file}`"),
            )
            .hint("rename a variant or version, or separate them in the path with `/`");
        }
        // Another document of the project is built with the same path: a
        // file of another name beside the one chosen, or, where the two
        // stand in different directories, one of the same name.
        if let Some(declared) = declared
            && declared != entry
        {
            let meets = |other: Option<ProjectPath>| {
                other.is_some_and(|other| {
                    let others = output_files(&path.v, variants, versions, &other);
                    files
                        .iter()
                        .any(|(file, _)| others.iter().any(|(other, _)| other == file))
                })
            };
            let (dir, stem) = (entry.directory(), entry.stem());
            let beside =
                ProjectPath::new(format!("{dir}/other-{stem}.fol").trim_start_matches('/'));
            let elsewhere = (declared.directory() != dir)
                .then(|| ProjectPath::new(&format!("other/{dir}/{stem}.fol").replace("//", "/")))
                .flatten();
            let missing = if meets(beside) {
                Some("{stem}")
            } else if meets(elsewhere) {
                Some("{dir}")
            } else {
                None
            };
            if let Some(placeholder) = missing {
                cx.error(
                    range,
                    eco_format!(
                        "`{}` and other documents of the project would write to the same file",
                        entry.as_str()
                    ),
                )
                .hint(eco_format!("add `{placeholder}` to the path"));
            }
        }
    }
    Output {
        path,
        embed_fonts,
        pdf_standard,
        office,
    }
}

/// The file every build writes with an output pattern, with the version
/// it is built in, if any.
fn output_files<'a>(
    pattern: &OutputPattern,
    variants: &[Variant],
    versions: &'a [Spanned<Name>],
    entry: &ProjectPath,
) -> Vec<(EcoString, Option<&'a Spanned<Name>>)> {
    let builds: Vec<(Option<&str>, Target)> = if variants.is_empty() {
        vec![(None, Target::Pdf)]
    } else {
        variants
            .iter()
            .flat_map(|v| v.targets.iter().map(|t| (Some(v.name.v.as_str()), t.v)))
            .collect()
    };
    let versions: Vec<Option<&Spanned<Name>>> = if versions.is_empty() {
        vec![None]
    } else {
        versions.iter().map(Some).collect()
    };
    versions
        .iter()
        .flat_map(|version| {
            builds.iter().filter_map(move |(variant, target)| {
                let ext = target.extension()?;
                let name = version.map(|v| v.v.as_str());
                Some((pattern.resolve(entry, *variant, name, ext), *version))
            })
        })
        .collect()
}

/// The first output written to a file that an output before it is written
/// to as well. Names with `-` can meet in this way: variant `exam` of
/// version `x-y` and variant `exam-x` of version `y`. Paths are compared
/// normalised and without regard to ASCII case, as reserved files are.
fn same_file<T>(files: &[(EcoString, T)]) -> Option<&(EcoString, T)> {
    let mut seen = std::collections::HashSet::new();
    files.iter().find(|(file, _)| {
        let normal = ProjectPath::new(file).map_or_else(|| file.to_string(), |p| p.as_str().into());
        !seen.insert(normal.to_ascii_lowercase())
    })
}

/// Why an output may not be written to `file`, a project path, when it would
/// replace or be read as one of the project's own files (SPEC §4.1): the
/// entry file, the manifest, the lockfile, a content file or stylesheet, a
/// hidden file or one in a hidden directory, a file in the font directory,
/// or one in the directory of a component declared by a path inside the
/// project. Names are compared without regard to ASCII case, since file
/// systems that ignore case would replace the file all the same.
fn reserved_output(file: &str, entry: &ProjectPath, components: &Components) -> Option<Invalid> {
    const HINT: &str = "an output may not replace the manifest, the lockfile, a content file, a \
                        stylesheet, a hidden file, a file in the font directory or a file of a \
                        component";
    // The path as it is written to, with any `.` or `..` that a placeholder
    // brought in resolved.
    let path = ProjectPath::new(file)?;
    let file = path.as_str();
    let is = |name: &str| file.eq_ignore_ascii_case(name);
    let within = |dir: &str| {
        file.len() > dir.len()
            && file.as_bytes()[dir.len()] == b'/'
            && file[..dir.len()].eq_ignore_ascii_case(dir)
    };
    let component = components.declared.iter().find_map(|c| match &c.source {
        ComponentSource::Path(dir) if dir.v.as_str().split('/').next() != Some("..") => {
            within(dir.v.as_str()).then_some(dir.v.as_str())
        }
        _ => None,
    });
    let ext = path.extension().map(str::to_ascii_lowercase);
    let message = if is(entry.as_str()) {
        eco_format!("the output `{file}` is the entry file")
    } else if is(MANIFEST_FILE) {
        eco_format!("the output `{file}` would replace the manifest")
    } else if is(LOCKFILE_FILE) {
        eco_format!("the output `{file}` would replace the lockfile")
    } else if file.split('/').any(|segment| segment.starts_with('.')) {
        eco_format!("the output `{file}` is a hidden path")
    } else if within(folio_fonts::PROJECT_FONT_DIR) {
        eco_format!(
            "the output `{file}` is in the font directory `{}/`",
            folio_fonts::PROJECT_FONT_DIR
        )
    } else if let Some(dir) = component {
        eco_format!("the output `{file}` is in the component directory `{dir}/`")
    } else if ext.as_deref() == Some("fol") {
        eco_format!("the output `{file}` is a content file")
    } else if ext.as_deref() == Some("fsty") {
        eco_format!("the output `{file}` is a stylesheet")
    } else {
        return None;
    };
    Some(Invalid::new(message).with_hint(HINT))
}

/// The manifest's file name, in the project directory.
const MANIFEST_FILE: &str = "folio.toml";

/// The lockfile's file name, in the project directory.
const LOCKFILE_FILE: &str = "folio.lock";
