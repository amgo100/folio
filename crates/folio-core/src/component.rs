//! The component host (SPEC §3, §3.6): which registered components a project
//! uses, how element and property names resolve to them, and their render
//! templates, parsed and checked.
//!
//! The core sees components only through the [`Registry`] of
//! `folio-component`; it never names a component's crate. A project uses
//! the registered components it declares in `[components]`, first-party
//! or not (D-1557-1).

use std::fmt::{self, Display, Formatter};
use std::ops::Range;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    ComponentName, ElementSchema, Name, PropertyDecl, QualifiedName, Registered, Registry, Target,
    TemplateDecl,
};
use folio_syntax::ast::{self, AstNode, StyleItem};
use folio_syntax::{DiagSpan, DiagSpanKind, Source, Span};

use crate::diag::{Diagnostic, Fix};
use crate::package::UndeclaredNames;
use crate::project::{
    Bindings, ComponentSource, Components, Insertion, ProjectPath, is_first_party,
};

/// Errors for the components a project declares in `[components]` that the
/// compiler cannot host, at each one's key: a component declared by
/// version must be registered, as components are not resolved from a
/// registry yet (SPEC §3.6, decision on the M6 plan); one declared by path
/// is a package, which [`crate::package::packages`] reads. A build fails, as for a locked version
/// that is not available (SPEC §2.4), rather than at the first use of one
/// of its names.
pub fn unhosted(registry: &Registry, components: &Components) -> Vec<Diagnostic> {
    components
        .declared
        .iter()
        .filter(|decl| registry.get(decl.name.v.as_str()).is_none())
        // A package by path is read by [`crate::package::packages`], which
        // reports why one cannot be.
        .filter(|decl| !matches!(decl.source, ComponentSource::Path(_)))
        .map(|decl| {
            Diagnostic::error(
                decl.name.span,
                eco_format!("component `{}` cannot be loaded", decl.name.v),
            )
            .with_hint(
                "components are not resolved from a registry yet, only declared by a path: \
                 `{ path = \"../dir\" }`, a directory that holds a package's \
                 `folio-package.toml`",
            )
        })
        .collect()
}

/// The components a project uses, with their templates parsed.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ComponentHost {
    components: Vec<Hosted>,
    bindings: Bindings,
    /// The first-party components registered or carried as packages that
    /// the project does not declare, with the names an error names
    /// (D-1557-1).
    undeclared: Vec<UndeclaredNames>,
}

/// A component in use.
#[derive(Debug, Clone, Eq, PartialEq)]
struct Hosted {
    registered: Registered,
    templates: Vec<Template>,
    stylesheet: Option<DefaultSheet>,
    /// The stylesheets of a package; `None` for a native component.
    sheets: Option<PackageSheets>,
}

/// The stylesheets of a package in use: files of the world, which the
/// cascade reads there, so that what it reports about one names the file
/// and the place (D-2048-1).
#[derive(Debug, Clone, Eq, PartialEq)]
struct PackageSheets {
    /// Where the package's files are.
    root: ProjectPath,
    /// The files of its default stylesheet, in source order.
    default: EcoVec<ProjectPath>,
}

impl ComponentHost {
    /// Takes the registered components that a project's `[components]`
    /// enables, parses their templates, and resolves unqualified names with
    /// the bindings of the project's lockfile.
    ///
    /// Fails with every error in the components' templates. A component
    /// that registered cleanly but has a template that does not parse is a
    /// bug in that component.
    pub fn new(
        registry: &Registry,
        components: &Components,
        bindings: &Bindings,
    ) -> Result<Self, Vec<TemplateError>> {
        let mut errors = Vec::new();
        let mut hosted = Vec::new();
        let mut undeclared = Vec::new();
        for registered in registry.components() {
            if !components.is_enabled(registered.name().as_str()) {
                if is_first_party(registered.name()) {
                    undeclared.push(UndeclaredNames::of(registered));
                }
                continue;
            }
            let namespace = registered.manifest.namespace();
            let mut templates = Vec::new();
            for decl in &registered.declarations.templates {
                match Template::parse(registered.name(), &namespace, decl) {
                    Ok(template) => templates.push(template),
                    Err(errs) => errors.extend(errs),
                }
            }
            let stylesheet = registered
                .declarations
                .stylesheet
                .as_ref()
                .map(|text| DefaultSheet::parse(registered.name(), text));
            hosted.push(Hosted {
                registered: registered.clone(),
                templates,
                stylesheet,
                sheets: None,
            });
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(Self {
            components: hosted,
            bindings: bindings.clone(),
            undeclared,
        })
    }

    /// Records the first-party components the compiler carries as
    /// packages (SPEC §3.4, D-1588-1) that the project does not declare,
    /// so that a use of one of their names says to declare the component,
    /// as for a native first-party component (D-1557-1): their names only
    /// ([`crate::package::undeclared_bundled`], #1624).
    pub fn with_undeclared_packages(&mut self, packages: &[UndeclaredNames]) {
        self.undeclared.extend(packages.iter().cloned());
    }

    /// Hosts the packages a project declares by path (SPEC §3.4, §3.6,
    /// D-1148-1) after the registered components, in declaration order,
    /// with their default stylesheets, whose `render` blocks are their
    /// templates. Returns an error, at the package's declaration, for each
    /// package whose namespace a component in use already has; such a
    /// package is not hosted.
    pub fn with_packages(&mut self, packages: &[crate::package::Package]) -> Vec<Diagnostic> {
        let mut errors = Vec::new();
        for package in packages {
            let namespace = package.namespace();
            if let Some(other) = self
                .components()
                .find(|c| c.manifest.namespace() == namespace)
            {
                errors.push(
                    Diagnostic::error(
                        package.manifest.name.span,
                        eco_format!(
                            "package `{}` has the namespace `{namespace}`, which component `{}` \
                             has too",
                            package.manifest.name.v,
                            other.name()
                        ),
                    )
                    .with_hint("two components with the same namespace cannot be used together"),
                );
                continue;
            }
            self.components.push(Hosted {
                registered: package.registered.clone(),
                templates: Vec::new(),
                stylesheet: None,
                sheets: Some(PackageSheets {
                    root: package.root.clone(),
                    default: package.sheets.clone(),
                }),
            });
        }
        errors
    }

    /// Hosts the elements a project declares (SPEC §4.3) after the
    /// registered components, as the component
    /// [`PROJECT`](crate::eval::PROJECT). Returns an error, and hosts
    /// nothing, when a component in use already has that namespace.
    pub fn with_project(&mut self, project: Option<&Registered>) -> Option<Diagnostic> {
        let project = project?;
        let namespace = project.manifest.namespace();
        if let Some(other) = self
            .components()
            .find(|c| c.manifest.namespace() == namespace)
        {
            return Some(
                Diagnostic::error(
                    Span::detached(),
                    eco_format!(
                        "component `{}` has the namespace `{namespace}`, which holds the \
                         elements this project declares",
                        other.name()
                    ),
                )
                .with_hint("the project's own elements cannot be used with this component"),
            );
        }
        self.components.push(Hosted {
            registered: project.clone(),
            templates: Vec::new(),
            stylesheet: None,
            sheets: None,
        });
        None
    }

    /// The components in use, in registration order, then the component
    /// that holds the project's own elements, if it declares any.
    pub fn components(&self) -> impl Iterator<Item = &Registered> {
        self.components.iter().map(|c| &c.registered)
    }

    /// The default stylesheets of the packages in use, in declaration
    /// order (SPEC §3.4): each package's namespace and the files of its
    /// sheet, in source order.
    pub fn package_sheets(&self) -> impl Iterator<Item = (Name, &EcoVec<ProjectPath>)> {
        self.components.iter().filter_map(|c| {
            Some((
                c.registered.manifest.namespace(),
                &c.sheets.as_ref()?.default,
            ))
        })
    }

    /// The namespace of the component whose stylesheet is at `file`, in
    /// which the names and tokens written there resolve (SPEC §3.2,
    /// §5.1): a package's for each of its stylesheets, those a project
    /// lists too, and a native component's for its default sheet or
    /// templates, which the cascade gives the path
    /// `folio-component-<namespace>.fsty`.
    pub fn sheet_component(&self, file: &ProjectPath) -> Option<Name> {
        let native = file
            .as_str()
            .strip_suffix(".fsty")?
            .strip_prefix("folio-component-");
        self.components.iter().find_map(|c| {
            let namespace = c.registered.manifest.namespace();
            match &c.sheets {
                Some(sheets) => crate::package::is_under(file, &sheets.root),
                None => native == Some(namespace.as_str()),
            }
            .then_some(namespace)
        })
    }

    /// The default stylesheets of the native components in use, parsed, in
    /// registration order (SPEC §3.2). A package's are files
    /// ([`Self::package_sheets`]).
    pub fn stylesheets(&self) -> impl Iterator<Item = (&Registered, &DefaultSheet)> {
        self.components
            .iter()
            .filter_map(|c| Some((&c.registered, c.stylesheet.as_ref()?)))
    }

    /// The component that generates a drawing for an element, as the plot
    /// component does for `plot` (SPEC §3.2, §9.2, §13.3): the component of
    /// the element's namespace, when it declares a generator for it. The
    /// style stage, the text stage and evaluation all ask here, so that they
    /// agree on which elements are drawings.
    pub fn generator(&self, element: &QualifiedName) -> Option<&Registered> {
        let namespace = element.namespace.as_ref()?;
        self.components().find(|c| {
            &c.manifest.namespace() == namespace
                && c.declarations
                    .generators
                    .iter()
                    .any(|g| g.element == element.name)
        })
    }

    /// Whether a component generates a drawing for an element
    /// ([`Self::generator`]).
    pub fn generates(&self, element: &QualifiedName) -> bool {
        self.generator(element).is_some()
    }

    /// The first-party component, registered but not declared in
    /// `folio.toml`, that has an element or property of a name that no
    /// component in use has (SPEC §3.6, D-1557-1): what the error about
    /// the name says to declare. A qualified name is looked up in the
    /// component of its namespace; a bare namespace (`inputs` in
    /// `inputs.slider`, written in content as a variable) is `name`'s name
    /// with no namespace and the kind's item ignored.
    pub fn undeclared(&self, kind: Kind, name: &QualifiedName) -> Option<Undeclared<'_>> {
        let has = |c: &UndeclaredNames, item: &str| {
            let names = match kind {
                Kind::Element => &c.elements,
                Kind::Property => &c.properties,
                Kind::MathFunction => &c.math_functions,
            };
            names.iter().any(|n| n.as_str() == item)
        };
        let component = match &name.namespace {
            Some(namespace) => self
                .undeclared
                .iter()
                .find(|c| &c.namespace() == namespace && has(c, name.name.as_str())),
            None => self.undeclared.iter().find(|c| has(c, name.name.as_str())),
        }?;
        Some(Undeclared {
            component: &component.name,
            insert_at: None,
        })
    }

    /// The first-party component, registered but not declared, with a
    /// page-furniture function `function` that no component in use has:
    /// `turn-over()` in a footer's `content` (D-1557-1).
    pub fn undeclared_furniture(&self, function: &str) -> Option<Undeclared<'_>> {
        let has = |c: &Registered| {
            c.declarations
                .furniture
                .iter()
                .any(|f| f.name.as_str() == function)
        };
        if self.components().any(has) {
            return None;
        }
        let component = self
            .undeclared
            .iter()
            .find(|c| c.furniture.iter().any(|f| f.as_str() == function))?;
        Some(Undeclared {
            component: &component.name,
            insert_at: None,
        })
    }

    /// The first-party component, registered but not declared, whose
    /// namespace is `namespace`: `exam` in `exam.total-marks()` written in
    /// content (D-1557-1).
    pub fn undeclared_namespace(&self, namespace: &str) -> Option<Undeclared<'_>> {
        let component = self
            .undeclared
            .iter()
            .find(|c| c.namespace().as_str() == namespace)?;
        Some(Undeclared {
            component: &component.name,
            insert_at: None,
        })
    }

    /// Resolves an element name, qualified (`exam.question`) or not
    /// (`question`).
    pub fn element(
        &self,
        name: &QualifiedName,
    ) -> Result<Resolved<'_, ElementSchema>, ResolveError> {
        self.resolve(name, Kind::Element, Registered::element, |b, n| {
            b.element(n)
        })
    }

    /// Resolves a maths function's name, qualified (`units.qty`) or not
    /// (`qty`). An unqualified name resolves where one component in use
    /// declares it; the lockfile records no bindings of maths functions
    /// (D-1583-1).
    pub fn math_function(
        &self,
        name: &QualifiedName,
    ) -> Result<Resolved<'_, folio_component::MathFunctionDecl>, ResolveError> {
        self.resolve(
            name,
            Kind::MathFunction,
            Registered::math_function,
            |_, _| None,
        )
    }

    /// Resolves a stylesheet property name, qualified or not.
    pub fn property(
        &self,
        name: &QualifiedName,
    ) -> Result<Resolved<'_, PropertyDecl>, ResolveError> {
        self.resolve(name, Kind::Property, Registered::property, |b, n| {
            b.property(n)
        })
    }

    /// The template for an element: its default template, or the template
    /// with a name. The element is one a component provides, as resolved by
    /// [`Self::element`].
    pub fn template(
        &self,
        element: &Resolved<'_, ElementSchema>,
        name: Option<&str>,
    ) -> Option<&Template> {
        self.hosted(element.component.name())?
            .templates
            .iter()
            .find(|t| {
                t.decl.element == element.item.name
                    && t.decl.name.as_ref().map(Name::as_str) == name
            })
    }

    /// Every template of the components in use.
    pub fn templates(&self) -> impl Iterator<Item = &Template> {
        self.components.iter().flat_map(|c| &c.templates)
    }

    fn hosted(&self, name: &ComponentName) -> Option<&Hosted> {
        self.components.iter().find(|c| c.registered.name() == name)
    }

    fn resolve<'a, T>(
        &'a self,
        name: &QualifiedName,
        kind: Kind,
        lookup: impl Fn(&'a Registered, &str) -> Option<&'a T>,
        binding: impl Fn(&'a Bindings, &str) -> Option<&'a ComponentName>,
    ) -> Result<Resolved<'a, T>, ResolveError> {
        let error = |reason| ResolveError {
            kind,
            name: name.clone(),
            reason,
        };
        let plain = name.name.as_str();

        if let Some(namespace) = &name.namespace {
            let component = self
                .components()
                .find(|c| &c.manifest.namespace() == namespace)
                .ok_or_else(|| error(Reason::UnknownNamespace))?;
            let item = lookup(component, plain).ok_or_else(|| error(Reason::NotInNamespace))?;
            return Ok(Resolved {
                component,
                item,
                via: Via::Qualified,
                clashes: Vec::new(),
            });
        }

        let candidates: Vec<(&Registered, &T)> = self
            .components()
            .filter_map(|c| lookup(c, plain).map(|item| (c, item)))
            .collect();

        if let Some(bound) = binding(&self.bindings, plain) {
            let (component, item) = candidates
                .iter()
                .find(|(c, _)| c.name() == bound)
                .copied()
                .ok_or_else(|| error(Reason::StaleBinding(bound.clone())))?;
            let clashes = candidates
                .iter()
                .filter(|(c, _)| c.name() != bound)
                .map(|(c, _)| c.name().clone())
                .collect();
            return Ok(Resolved {
                component,
                item,
                via: Via::Lockfile,
                clashes,
            });
        }

        match candidates[..] {
            [] => Err(error(Reason::Unknown)),
            [(component, item)] => Ok(Resolved {
                component,
                item,
                via: Via::Unique,
                clashes: Vec::new(),
            }),
            _ => Err(error(Reason::Ambiguous(
                candidates.iter().map(|(c, _)| c.name().clone()).collect(),
            ))),
        }
    }
}

/// A first-party component that a project uses without declaring it
/// ([`ComponentHost::undeclared`]), with where `folio.toml` takes its
/// declaration once [`Undeclared::at`] gives it.
#[derive(Debug, Clone, Copy)]
pub struct Undeclared<'a> {
    /// The component.
    pub component: &'a ComponentName,
    insert_at: Option<&'a Insertion>,
}

impl Undeclared<'_> {
    /// The code of the errors about a name of an undeclared component.
    pub const CODE: &'static str = "component-undeclared";

    /// The same, with the place where `folio.toml` takes a declaration
    /// ([`crate::db::component_insertion`]), which its fix needs. The host
    /// does not keep it, so that an edit of `folio.toml` that only moves
    /// it leaves the host equal.
    pub fn at<'b>(self, insert_at: Option<&'b Insertion>) -> Undeclared<'b>
    where
        Self: 'b,
    {
        Undeclared {
            component: self.component,
            insert_at,
        }
    }

    /// The message of the error about a name, written as `written`, of
    /// the component: "`question` is an element of the `exam` component,
    /// which folio.toml does not declare". `kind` is `None` for the
    /// component's namespace, `exam` in `exam.total-marks()`.
    pub fn message(&self, kind: Option<Kind>, written: &str) -> EcoString {
        let what = match kind {
            Some(Kind::Element) => "an element of",
            Some(Kind::Property) => "a property of",
            Some(Kind::MathFunction) => "a maths function of",
            None => "the namespace of",
        };
        self.message_of(&eco_format!("`{written}` is {what}"))
    }

    /// The message that `said` (such as "`turn-over()` is a page-furniture
    /// function of") the component, which folio.toml does not declare.
    pub fn message_of(&self, said: &str) -> EcoString {
        eco_format!(
            "{said} the `{}` component, which folio.toml does not declare",
            self.component
        )
    }

    /// The hint that says which line to add.
    pub fn hint(&self) -> EcoString {
        eco_format!(
            "add `{} = {{}}` under `[components]` in folio.toml",
            self.component
        )
    }

    /// The fix that adds the line, where the manifest takes one.
    pub fn fix(&self) -> Option<Fix> {
        let component = self.component.as_str();
        let insertion = self.insert_at?;
        let components = Components {
            insert_at: Some(insertion.clone()),
            ..Components::default()
        };
        components.declaration_fix(component)
    }

    /// The error about a name of the component at `span`, with its code,
    /// hint and fix.
    pub fn diagnostic(
        &self,
        span: impl Into<DiagSpan>,
        kind: Option<Kind>,
        written: &str,
    ) -> Diagnostic {
        let diagnostic = Diagnostic::error(span, self.message(kind, written).to_string())
            .with_code(Self::CODE)
            .with_hint(self.hint());
        match self.fix() {
            Some(fix) => diagnostic.with_fix(fix),
            None => diagnostic,
        }
    }
}

/// An element or property that a name resolved to.
#[derive(Debug)]
pub struct Resolved<'a, T> {
    /// The component that provides it.
    pub component: &'a Registered,
    /// Its declaration.
    pub item: &'a T,
    /// How the name resolved.
    pub via: Via,
    /// Other components in use that provide an element or property of the
    /// same unqualified name. When the name resolved through the lockfile,
    /// these are new clashes since the binding was recorded, which the core
    /// reports as a warning; the binding stays (SPEC §3.6).
    pub clashes: Vec<ComponentName>,
}

/// How a name resolved (SPEC §3.6).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Via {
    /// It was qualified with the component's namespace.
    Qualified,
    /// It was unqualified, and the lockfile binds it to the component.
    Lockfile,
    /// It was unqualified and not yet bound, and exactly one component in
    /// use provides it. Folio records the binding when it writes the
    /// lockfile.
    Unique,
}

/// What kind of name failed to resolve.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Kind {
    /// An element name.
    Element,
    /// A stylesheet property name.
    Property,
    /// A maths function's name.
    MathFunction,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Element => "element",
            Self::Property => "property",
            Self::MathFunction => "maths function",
        }
    }
}

/// A name that did not resolve to a component's element or property.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ResolveError {
    /// What kind of name it is.
    pub kind: Kind,
    /// The name as written.
    pub name: QualifiedName,
    /// Why it did not resolve.
    pub reason: Reason,
}

/// Why a name did not resolve.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Reason {
    /// No component in use has the name's namespace.
    UnknownNamespace,
    /// The namespace's component has no element or property of that name.
    NotInNamespace,
    /// No component in use provides the unqualified name.
    Unknown,
    /// Several components in use provide the unqualified name, and the
    /// lockfile binds it to none of them.
    Ambiguous(Vec<ComponentName>),
    /// The lockfile binds the name to a component that is not in use or no
    /// longer provides it.
    StaleBinding(ComponentName),
}

impl Display for ResolveError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let kind = self.kind.as_str();
        let name = &self.name;
        match &self.reason {
            Reason::UnknownNamespace => {
                let namespace = name.namespace.as_ref().map_or("", Name::as_str);
                write!(
                    f,
                    "unknown {kind} `{name}`: no component in use has the namespace `{namespace}`"
                )
            }
            Reason::NotInNamespace => {
                let namespace = name.namespace.as_ref().map_or("", Name::as_str);
                write!(
                    f,
                    "unknown {kind} `{name}`: namespace `{namespace}` has no {kind} `{}`",
                    name.name
                )
            }
            Reason::Unknown => write!(f, "unknown {kind} `{name}`"),
            Reason::Ambiguous(components) => {
                write!(f, "{kind} `{name}` is ambiguous: ")?;
                for (i, component) in components.iter().enumerate() {
                    let sep = match i {
                        0 => "",
                        _ if i + 1 == components.len() => " and ",
                        _ => ", ",
                    };
                    write!(f, "{sep}`{component}`")?;
                }
                write!(f, " provide it; qualify it with a namespace")
            }
            Reason::StaleBinding(component) => write!(
                f,
                "{kind} `{name}` is bound to component `{component}` in folio.lock, \
                 but that component is not in use or no longer provides it"
            ),
        }
    }
}

impl std::error::Error for ResolveError {}

/// A native component's default stylesheet (SPEC §3.2), parsed when the component
/// is hosted, with what is wrong with it. A sheet compiled ahead of time
/// (`style::precompiled`, #438) is not parsed: its rules are known, and it
/// was checked when they were compiled.
#[derive(Debug, Clone)]
pub struct DefaultSheet {
    /// Its text.
    pub text: EcoString,
    /// The parsed stylesheet, unless it is compiled ahead of time. Its
    /// spans are detached: it is in no project.
    pub source: Option<Source>,
    /// Its rules compiled ahead of time, when its text is that of a sheet
    /// compiled so.
    pub(crate) precompiled: Option<&'static crate::style::Precompiled>,
    /// Its errors, each naming the component and, where it has one, the
    /// byte range in the sheet. A sheet with errors is left out of every
    /// cascade; a component that registered cleanly but has one is a bug
    /// in that component.
    pub errors: Vec<EcoString>,
}

/// Default sheets are equal when their text is: the rest is parsed from it.
impl PartialEq for DefaultSheet {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl Eq for DefaultSheet {}

impl DefaultSheet {
    fn parse(component: &ComponentName, text: &EcoString) -> Self {
        if let Some(precompiled) = crate::style::precompiled(component.as_str(), text) {
            return Self {
                text: text.clone(),
                source: None,
                precompiled: Some(precompiled),
                errors: Vec::new(),
            };
        }
        let source = Source::detached_stylesheet(text.as_str());
        let error =
            |message: &str, range: Option<Range<usize>>| sheet_message(component, message, range);
        let (diagnostics, _) = source.root().errors_and_warnings();
        let mut errors: Vec<EcoString> = diagnostics
            .into_iter()
            .map(|diag| {
                let range = match diag.span.get() {
                    DiagSpanKind::Number { num, sub_range, .. } => source.range(num, sub_range),
                    DiagSpanKind::Range { range, .. } => Some(range),
                    DiagSpanKind::Detached => None,
                };
                error(&diag.message, range)
            })
            .collect();
        if let Some(sheet) = source.root().cast::<ast::Stylesheet<'_>>() {
            let mut found = Vec::new();
            check_items(sheet.items(), &mut found);
            for (span, message) in found {
                let range = source.find(span).map(|n| n.range());
                errors.push(error(&message, range));
            }
        }
        Self {
            text: text.clone(),
            source: Some(source),
            precompiled: None,
            errors,
        }
    }
}

/// A message about a component's default stylesheet: the component, the
/// byte range in the sheet where there is one, and what is wrong.
fn sheet_message(
    component: &ComponentName,
    message: &str,
    range: Option<Range<usize>>,
) -> EcoString {
    match range {
        Some(r) => eco_format!(
            "component `{component}`: default stylesheet, bytes {}..{}: {message}",
            r.start,
            r.end
        ),
        None => eco_format!("component `{component}`: default stylesheet: {message}"),
    }
}

/// Text of a component that a build compiles: its default stylesheet or
/// one of its render templates. Neither is in a file of the project, so
/// what a build reports about one names the component and the place
/// ([`Self::locate`], #386, #777).
#[derive(Debug, Clone)]
pub(crate) enum ComponentText {
    /// The component's default stylesheet, parsed.
    Sheet(ComponentName, Source),
    /// One of the component's render templates.
    Template(Template),
}

impl ComponentText {
    /// The default stylesheet of the component with namespace `namespace`
    /// among those `host` holds.
    pub(crate) fn sheet(host: &ComponentHost, namespace: &Name) -> Option<Self> {
        let (component, sheet) = host
            .stylesheets()
            .find(|(c, _)| c.manifest.namespace() == *namespace)?;
        Some(Self::Sheet(component.name().clone(), sheet.source.clone()?))
    }

    /// Whether it is a default stylesheet.
    pub(crate) fn is_sheet(&self) -> bool {
        matches!(self, Self::Sheet(..))
    }

    /// A diagnostic about this text: named after the component and, where
    /// its span is in the text, the byte range, in the sheet or in the
    /// template's declared parts. A diagnostic with a place elsewhere, or
    /// with none (a detached span), is not about the text and is returned
    /// as it is; only an error gets the hint where the problem is.
    pub(crate) fn locate(&self, mut diagnostic: Diagnostic) -> Diagnostic {
        let source = match self {
            Self::Sheet(_, source) => source,
            Self::Template(template) => &template.source,
        };
        // Every detached source has the same id: a span number is this
        // text's only if this text has a node with it.
        let here = |span: &DiagSpan| match span.get() {
            DiagSpanKind::Number { id, num, sub_range } if id == source.id() => {
                source.range(num, sub_range)
            }
            DiagSpanKind::Range { id, range } if id == source.id() => Some(range),
            // A detached span says nothing of where the problem is: a
            // warning made once per build while the text compiles is not
            // about the text, so it keeps its place and words (#804).
            _ => None,
        };
        let Some(range) = here(&diagnostic.span) else {
            return diagnostic;
        };
        // Related places in the text cannot be shown either.
        diagnostic
            .related
            .retain(|related| here(&related.span).is_none());
        let (component, hint) = match self {
            Self::Sheet(component, _) => {
                diagnostic.message = sheet_message(component, &diagnostic.message, Some(range));
                (component, "default stylesheet")
            }
            Self::Template(template) => {
                // The template's text is `render <element> { <parts> }`:
                // positions count within the parts it declares.
                let parts = &template.decl.parts;
                let start = template.parts_start;
                let range = (|| {
                    let r = range.start.checked_sub(start)?..range.end.checked_sub(start)?;
                    (r.end <= parts.len()).then_some(r)
                })();
                let mut message = eco_format!(
                    "component `{}`: template for `{}`",
                    template.component,
                    template.decl.element
                );
                if let Some(name) = &template.decl.name {
                    message.push_str(&eco_format!(" as `{name}`"));
                }
                if let Some(r) = range {
                    message.push_str(&eco_format!(", bytes {}..{} of its parts", r.start, r.end));
                }
                diagnostic.message = eco_format!("{message}: {}", diagnostic.message);
                (&template.component, "templates")
            }
        };
        diagnostic.span = Span::detached().into();
        if diagnostic.severity == crate::diag::Severity::Error {
            diagnostic.hints.push(eco_format!(
                "this is in the {hint} of the component `{component}`, not in a file of this project"
            ));
        }
        diagnostic
    }
}

/// What the host rejects in a default stylesheet's items, inside overlay
/// blocks too: imports, and targets that do not exist. Variants a project
/// does not declare are allowed: their blocks do not match.
pub(crate) fn check_items<'a>(
    items: impl Iterator<Item = StyleItem<'a>>,
    out: &mut Vec<(Span, EcoString)>,
) {
    for item in items {
        match item {
            StyleItem::Import(import) => out.push((
                import.to_untyped().span(),
                "a component's default stylesheet cannot import another".into(),
            )),
            StyleItem::Overlay(overlay) => {
                for scope in overlay.scopes() {
                    if scope.kind() == "target" {
                        for name in scope.names() {
                            if Target::from_name(name.get()).is_none() {
                                out.push((
                                    name.span(),
                                    eco_format!("unknown target `{}`", name.get()),
                                ));
                            }
                        }
                    }
                }
                check_items(overlay.items(), out);
            }
            _ => {}
        }
    }
}

/// A component's render template, parsed as a stylesheet with one `render`
/// block (SPEC §5.3).
#[derive(Debug, Clone)]
pub struct Template {
    /// The component that provides the template.
    pub component: ComponentName,
    /// The declaration it was parsed from.
    pub decl: TemplateDecl,
    /// The parsed template: `render <namespace>.<element> [as <name>] {
    /// <parts> }`.
    pub source: Source,
    /// Where the declared parts start in the parsed text.
    pub(crate) parts_start: usize,
}

/// Templates are equal when their declarations are: the parsed source is
/// made from the declaration and the component's namespace alone.
impl PartialEq for Template {
    fn eq(&self, other: &Self) -> bool {
        self.component == other.component && self.decl == other.decl
    }
}

impl Eq for Template {}

impl Template {
    /// The parsed `render` block.
    pub fn render_block(&self) -> ast::RenderBlock<'_> {
        self.source
            .root()
            .children()
            .find_map(ast::RenderBlock::from_untyped)
            .expect("a template holds one render block")
    }

    fn parse(
        component: &ComponentName,
        namespace: &Name,
        decl: &TemplateDecl,
    ) -> Result<Self, Vec<TemplateError>> {
        let as_name = decl
            .name
            .as_ref()
            .map(|name| eco_format!(" as {name}"))
            .unwrap_or_default();
        let header = format!("render {namespace}.{}{as_name} {{\n", decl.element);
        let text = format!("{header}{}\n}}\n", decl.parts);
        let source = Source::detached_stylesheet(text);
        let error = |message: EcoString, range: Option<Range<usize>>| TemplateError {
            component: component.clone(),
            element: decl.element.clone(),
            name: decl.name.clone(),
            message,
            range,
        };

        let (diagnostics, _) = source.root().errors_and_warnings();
        let errors: Vec<_> = diagnostics
            .into_iter()
            .map(|diag| {
                let range = match diag.span.get() {
                    DiagSpanKind::Number { num, sub_range, .. } => source.range(num, sub_range),
                    DiagSpanKind::Range { range, .. } => Some(range),
                    DiagSpanKind::Detached => None,
                };
                // Report positions within `parts`; errors in the generated
                // braces have none.
                let range = range.and_then(|r| {
                    let start = r.start.checked_sub(header.len())?;
                    let end = r.end.checked_sub(header.len())?;
                    (end <= decl.parts.len()).then_some(start..end)
                });
                error(diag.message, range)
            })
            .collect();
        if !errors.is_empty() {
            return Err(errors);
        }

        // Parts that close the block early would add items after it.
        let items: Vec<_> = source
            .root()
            .cast::<ast::Stylesheet<'_>>()
            .map(|sheet| sheet.items().collect())
            .unwrap_or_default();
        if !matches!(items[..], [StyleItem::Render(_)]) {
            return Err(vec![error(
                "a template's parts must be declarations, such as `body: slot(statement);`".into(),
                None,
            )]);
        }

        Ok(Self {
            component: component.clone(),
            decl: decl.clone(),
            source,
            parts_start: header.len(),
        })
    }
}

/// An error in a component's render template.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TemplateError {
    /// The component that provides the template.
    pub component: ComponentName,
    /// The element the template renders.
    pub element: Name,
    /// The template's name, or `None` for a default template.
    pub name: Option<Name>,
    /// What is wrong.
    pub message: EcoString,
    /// The byte range in the template's parts, if the error has one.
    pub range: Option<Range<usize>>,
}

impl Display for TemplateError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "component `{}`: template for `{}`",
            self.component, self.element
        )?;
        if let Some(name) = &self.name {
            write!(f, " as `{name}`")?;
        }
        write!(f, ": {}", self.message)
    }
}

impl std::error::Error for TemplateError {}

/// The name of the argument by which a stylesheet value records the
/// component of a qualified page-furniture call (SPEC §3.2):
/// `exam.turn-over()` is the call `turn-over` with the one argument
/// `namespace(exam)`, which no stylesheet writes itself.
pub const FURNITURE_NAMESPACE: &str = "namespace";

/// The argument that records the component of a qualified furniture call.
pub fn furniture_namespace_arg(namespace: Name) -> folio_component::Value {
    folio_component::Value::Call(
        Name::new(FURNITURE_NAMESPACE).expect("an identifier"),
        EcoVec::from([folio_component::Value::Keyword(namespace)]),
    )
}

/// The namespace a furniture call's arguments name, when it is qualified
/// (`exam.turn-over()`), or `None` for an unqualified call.
pub fn furniture_namespace(args: &[folio_component::Value]) -> Option<&Name> {
    match args {
        [folio_component::Value::Call(marker, inner)] if marker.as_str() == FURNITURE_NAMESPACE => {
            match inner.as_slice() {
                [folio_component::Value::Keyword(namespace)] => Some(namespace),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::{Diagnostic, Severity};

    fn sheet() -> (ComponentText, Source) {
        let source = Source::detached_stylesheet("question { font-weight: bold; }\n");
        let name = ComponentName::new("exam").expect("a component name");
        (ComponentText::Sheet(name, source.clone()), source)
    }

    /// A diagnostic with a detached span is not about the component's text:
    /// it keeps its words, its place and its hints (#804).
    #[test]
    fn a_detached_span_is_not_the_components() {
        let (text, _) = sheet();
        for diagnostic in [
            Diagnostic::warning(Span::detached(), "a warning once per build"),
            Diagnostic::error(Span::detached(), "an error once per build"),
        ] {
            let located = text.locate(diagnostic.clone());
            assert_eq!(located.message, diagnostic.message);
            assert!(located.hints.is_empty(), "{:?}", located.hints);
        }
    }

    /// A span in the text names the component and the bytes, and an error
    /// says where the problem is.
    #[test]
    fn a_span_in_the_text_is_the_components() {
        let (text, source) = sheet();
        let span = source
            .root()
            .children()
            .next()
            .expect("the sheet has a rule")
            .span();
        let located = text.locate(Diagnostic::error(span, "wrong"));
        assert!(
            located
                .message
                .starts_with("component `exam`: default stylesheet, bytes "),
            "{}",
            located.message
        );
        assert_eq!(located.severity, Severity::Error);
        assert_eq!(located.hints.len(), 1);
    }
}
