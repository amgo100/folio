//! The component registry: the components a compiler hosts, checked when
//! they are registered (SPEC §2.2, §3).

use std::fmt::{self, Debug, Display, Formatter};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};

use crate::aggregate::{AggregateDecl, ComputedFieldDecl, LintReads};
use crate::component::{
    Component, ComponentManifest, Declarations, INTERFACE_VERSION, SUPPORTED_INTERFACES,
};
use crate::container::LayoutContainer;
use crate::element::{BODY, Body, ElementKind, ElementSchema, LocaleString, UNIVERSAL_FIELDS};
use crate::export::ExportBlock;
use crate::furniture::{PageView, is_reserved_furniture};
use crate::instance::{Instance, InstanceTree};
use crate::lint::LintDiagnostic;
use crate::mapping::{Fallback, MAPPED_TARGETS};
use crate::names::{ComponentName, Name, Target};
use crate::property::PropertyDecl;
use crate::template::TemplateDecl;
use crate::value::{FieldType, PropertyType, Value};

/// The components a compiler hosts, in registration order.
///
/// Registration checks each component's manifest and declarations, so the
/// core can rely on what it finds here: names are unique within a component,
/// defaults fit their types, and every template renders an element of its
/// own component. Which registered components a project uses, and how
/// unqualified names resolve, is the core's decision (SPEC §3.6).
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Registry {
    components: Vec<Arc<Registered>>,
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks a component and adds it, or returns every problem found.
    ///
    /// The registry keeps the component, so that the core can call the
    /// extension points that run code, such as its lints.
    pub fn register(
        &mut self,
        component: impl Component + 'static,
    ) -> Result<(), Vec<RegistryError>> {
        let manifest = component.manifest();
        let declarations = component.declarations();
        let mut errors = self.check(&manifest, &declarations);
        // Each dynamic element has a behaviour, which gives its signature
        // and fallback (SPEC §10.5).
        for decl in &declarations.runtime {
            if component.runtime(decl.element.as_str()).is_none() {
                errors.push(RegistryError {
                    component: manifest.name.clone(),
                    message: eco_format!(
                        "`{}` is declared a dynamic element, but `Component::runtime` gives it \
                         no behaviour",
                        decl.element
                    ),
                });
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        // Each aggregate is a bodiless inline element of the component
        // (D-72-1), which content calls to show its value.
        let aggregates = declarations
            .aggregates
            .iter()
            .map(|a| ElementSchema::new(a.name.clone(), ElementKind::Inline))
            .collect();
        self.components.push(Arc::new(Registered {
            manifest,
            declarations,
            aggregates,
            component: Arc::new(component),
        }));
        Ok(())
    }

    /// The registered components, in registration order.
    pub fn components(&self) -> impl ExactSizeIterator<Item = &Registered> {
        self.components.iter().map(Arc::as_ref)
    }

    /// The component with a name.
    pub fn get(&self, name: &str) -> Option<&Registered> {
        self.components().find(|c| c.manifest.name.as_str() == name)
    }

    /// The component with a namespace.
    pub fn by_namespace(&self, namespace: &str) -> Option<&Registered> {
        self.components()
            .find(|c| c.manifest.namespace().as_str() == namespace)
    }

    fn check(&self, manifest: &ComponentManifest, decls: &Declarations) -> Vec<RegistryError> {
        let mut cx = Checker {
            component: manifest.name.clone(),
            errors: Vec::new(),
        };
        check_manifest(&mut cx, manifest);
        if self.get(manifest.name.as_str()).is_some() {
            cx.error(eco_format!(
                "a component named `{}` is already registered",
                manifest.name
            ));
        } else if let Some(other) = self.by_namespace(manifest.namespace().as_str()) {
            cx.error(eco_format!(
                "namespace `{}` is already used by component `{}`",
                manifest.namespace(),
                other.manifest.name
            ));
        }
        check_locale_strings(&mut cx, &decls.locale_strings);
        check_elements(&mut cx, &decls.elements, &decls.locale_strings);
        check_properties(&mut cx, &decls.properties);
        check_templates(&mut cx, &decls.templates, &decls.elements);
        check_aggregates(&mut cx, decls);
        check_computed_fields(&mut cx, decls);
        check_containers(&mut cx, decls);
        check_furniture(&mut cx, decls);
        let faces: Vec<&Name> = decls.faces.iter().map(|f| &f.name).collect();
        check_unique(&mut cx, &faces, |name| {
            eco_format!("face `{name}` is declared twice")
        });
        check_mappings(&mut cx, decls);
        check_runtime(&mut cx, decls);
        check_importers(&mut cx, decls);
        check_math_functions(&mut cx, decls);
        check_references(&mut cx, decls);
        check_units(&mut cx, decls);
        check_states(&mut cx, decls);
        check_slides(&mut cx, decls);
        check_affordances(&mut cx, decls);
        check_insert_entries(&mut cx, decls);
        self.check_project_templates(&mut cx, manifest, decls);
        check_studio(&mut cx, decls);
        cx.errors
    }
}

impl Registry {
    /// Checks the project templates: each named once among every
    /// registered component's and none by a name of the core's own, each
    /// with its manifest first, which pins the compiler and declares the
    /// component, and paths a project can hold, each once.
    fn check_project_templates(
        &self,
        cx: &mut Checker,
        manifest: &ComponentManifest,
        decls: &Declarations,
    ) {
        let names: Vec<&Name> = decls.project_templates.iter().map(|t| &t.name).collect();
        check_unique(cx, &names, |name| {
            eco_format!("project template `{name}` is declared twice")
        });
        for template in &decls.project_templates {
            let name = &template.name;
            if crate::RESERVED_TEMPLATES.contains(&name.as_str()) {
                cx.error(eco_format!(
                    "project template `{name}` has the name of one of the core's own"
                ));
            }
            if let Some(other) = self.components().find(|c| {
                c.declarations
                    .project_templates
                    .iter()
                    .any(|t| &t.name == name)
            }) {
                cx.error(eco_format!(
                    "project template `{name}` is already offered by component `{}`",
                    other.manifest.name
                ));
            }
            match template.files.first() {
                Some((path, text)) if path == crate::TEMPLATE_MANIFEST => {
                    let pin = eco_format!("compiler = \"{}\"", crate::COMPILER_PLACEHOLDER);
                    if !text.contains(pin.as_str()) {
                        cx.error(eco_format!(
                            "project template `{name}`: its manifest does not pin the compiler \
                             as `{pin}`"
                        ));
                    }
                    let declares = text.lines().any(|line| {
                        let code = line.split('#').next().unwrap_or("");
                        code.split_whitespace().collect::<String>()
                            == format!("{}={{}}", manifest.name)
                    });
                    if !declares {
                        cx.error(eco_format!(
                            "project template `{name}`: its manifest does not declare the \
                             component as `{} = {{}}`",
                            manifest.name
                        ));
                    }
                }
                _ => cx.error(eco_format!(
                    "project template `{name}` does not start with its manifest, `{}`",
                    crate::TEMPLATE_MANIFEST
                )),
            }
            for (i, (path, _)) in template.files.iter().enumerate() {
                if !crate::project_template::is_project_path(path) {
                    cx.error(eco_format!(
                        "project template `{name}` has the file `{path}`: a path is relative, \
                         with `/` between parts that are not empty, `.` or `..`"
                    ));
                }
                if template.files[..i].iter().any(|(p, _)| p == path) {
                    cx.error(eco_format!(
                        "project template `{name}` has the file `{path}` twice"
                    ));
                }
            }
        }
    }
}

/// A registered component: its manifest, its checked declarations, and the
/// component itself, for the extension points that run code.
///
/// Registered components are equal, and hash alike, when their manifests
/// and declarations are: a component's calls are pure (SPEC §3.5), and its
/// version changes whenever its code does, so the core may keep results
/// made by an equal component registered earlier.
#[derive(Clone)]
pub struct Registered {
    /// The component's manifest.
    pub manifest: ComponentManifest,
    /// What it adds through the extension points.
    pub declarations: Declarations,
    /// The element of each aggregate, made from its declaration.
    aggregates: Vec<ElementSchema>,
    component: Arc<dyn Component>,
}

impl Debug for Registered {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Registered")
            .field("manifest", &self.manifest)
            .field("declarations", &self.declarations)
            .finish_non_exhaustive()
    }
}

impl PartialEq for Registered {
    fn eq(&self, other: &Self) -> bool {
        self.manifest == other.manifest && self.declarations == other.declarations
    }
}

impl Eq for Registered {}

impl Hash for Registered {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.manifest.hash(state);
        self.declarations.hash(state);
    }
}

impl Registered {
    /// Runs the component's lints over the instances of its elements
    /// ([`Component::lint`]).
    pub fn lint(&self, view: &InstanceTree) -> EcoVec<LintDiagnostic> {
        self.component.lint(view)
    }

    /// The value of one of the component's aggregates over the instances
    /// of its elements ([`Component::aggregate`]); `None` if it gives
    /// none.
    pub fn aggregate(&self, name: &str, view: &InstanceTree) -> Option<Value> {
        self.component.aggregate(name, view)
    }

    /// The value of a computed field of one of the component's elements
    /// for one instance ([`Component::compute`]); `None` if it gives none.
    pub fn compute(&self, element: &str, field: &str, instance: &Instance) -> Option<Value> {
        self.component.compute(element, field, instance)
    }

    /// The component's own output for one instance of one of its elements
    /// on a target ([`Component::export`]); `None` if it gives none.
    pub fn export(
        &self,
        element: &str,
        target: Target,
        instance: &Instance,
    ) -> Option<EcoVec<ExportBlock>> {
        self.component.export(element, target, instance)
    }

    /// The declaration of a computed field of one of the component's
    /// elements.
    pub fn computed_field(&self, element: &str, field: &str) -> Option<&ComputedFieldDecl> {
        self.declarations
            .computed_fields
            .iter()
            .find(|d| d.element.as_str() == element && d.name.as_str() == field)
    }

    /// The component itself, which the live runtime holds to run the
    /// behaviours of its dynamic elements (SPEC §10.5): `folio present`
    /// keeps it for as long as the elements run.
    pub fn component(&self) -> &Arc<dyn Component> {
        &self.component
    }

    /// The runtime behaviour of one of the component's dynamic elements
    /// ([`Component::runtime`]), if it declares one for it.
    pub fn runtime(&self, element: &str) -> Option<&dyn crate::runtime::RuntimeBehaviour> {
        self.runtime_decl(element)?;
        self.component.runtime(element)
    }

    /// The declaration of one of the component's dynamic elements.
    pub fn runtime_decl(&self, element: &str) -> Option<&crate::runtime::RuntimeDecl> {
        self.declarations
            .runtime
            .iter()
            .find(|r| r.element.as_str() == element)
    }

    /// The named states of one of the component's elements (SPEC §3.2),
    /// none when it declares none.
    pub fn states(&self, element: &str) -> &[Name] {
        self.declarations
            .states
            .iter()
            .find(|s| s.element.as_str() == element)
            .map_or(&[], |s| s.states.as_slice())
    }

    /// Whether one of the component's elements starts a slide in a deck
    /// build (SPEC §3.2, §11.3, D-1314-1).
    pub fn starts_slide(&self, element: &str) -> bool {
        self.declarations
            .slides
            .iter()
            .any(|s| s.element.as_str() == element)
    }

    /// The editor affordances of one of the component's elements (SPEC
    /// §3.2, §12.4), if it declares any.
    pub fn affordances(&self, element: &str) -> Option<&crate::AffordanceDecl> {
        self.declarations
            .affordances
            .iter()
            .find(|a| a.element.as_str() == element)
    }

    /// The component's insert-menu entries (SPEC §3.2, §12.4).
    pub fn insert_entries(&self) -> &[crate::InsertEntry] {
        &self.declarations.insert_entries
    }

    /// What it adds to an editor's window (SPEC §3.2, §12.4).
    pub fn studio(&self) -> &crate::StudioContributions {
        &self.declarations.studio
    }

    /// Whether one of the component's elements is a scope of inputs
    /// (SPEC §10.6).
    pub fn is_input_scope(&self, element: &str) -> bool {
        self.declarations
            .input_scopes
            .iter()
            .any(|s| s.as_str() == element)
    }

    /// One of the component's layout containers, by the name it declares
    /// it with (SPEC §3.3).
    pub fn layout_container(&self, name: &str) -> Option<&dyn LayoutContainer> {
        self.component.layout_container(name)
    }

    /// The data in a file of one of the component's formats, from its
    /// bytes ([`Component::import`]); `None` for a format it does not
    /// read.
    pub fn import(&self, format: &str, bytes: &[u8]) -> Option<Result<Value, crate::ImportError>> {
        self.component.import(format, bytes)
    }

    /// The answer of one of the component's maths functions to a call
    /// ([`Component::math_in`]), which may read what the components in use
    /// declare; `None` for a function it does not declare.
    pub fn math(
        &self,
        name: &str,
        args: &crate::MathArgs,
        cx: &crate::ComponentsCx,
    ) -> Option<Result<crate::MathOutput, crate::MathError>> {
        self.component.math_in(name, args, cx)
    }

    /// The maths function the component declares as `name`, if any.
    pub fn math_function(&self, name: &str) -> Option<&crate::MathFunctionDecl> {
        self.declarations
            .math_functions
            .iter()
            .find(|f| f.name.as_str() == name)
    }

    /// The text of the instances of one of the component's reference-text
    /// declarations ([`Component::references`], D-1586-1); `None` for a
    /// name it does not know.
    pub fn references(
        &self,
        name: &str,
        input: &crate::ReferenceInput,
    ) -> Option<crate::ReferenceSet> {
        self.component.references(name, input)
    }

    /// The importer the component declares for format `name`, if any.
    pub fn importer_decl(&self, name: &str) -> Option<&crate::ImporterDecl> {
        self.declarations
            .importers
            .iter()
            .find(|i| i.name.as_str() == name)
    }

    /// The text of one of the component's page-furniture functions for a
    /// page ([`Component::furniture`]); `None` prints nothing.
    pub fn furniture(&self, name: &str, page: &PageView) -> Option<EcoString> {
        self.component.furniture(name, page)
    }

    /// The drawing of an instance of one of the component's generator
    /// elements ([`Component::generate`]); `None` if it draws none.
    pub fn generate(
        &self,
        element: &str,
        instance: &Instance,
        cx: &mut dyn crate::graphic::GraphicCx,
    ) -> Option<crate::graphic::Graphic> {
        self.component.generate(element, instance, cx)
    }

    /// The target mapping of one of its elements (SPEC §3.2, §3.5): the
    /// targets the component maps it to and its fallback on others, as its
    /// [`MappingDecl`](crate::MappingDecl) declares them, or else the manifest's targets and
    /// [`Fallback::Export`].
    pub fn mapping(&self, element: &str) -> (&[Target], Fallback) {
        match self
            .declarations
            .mappings
            .iter()
            .find(|m| m.element.as_str() == element)
        {
            Some(decl) => (&decl.targets, decl.fallback),
            None => (&self.manifest.targets, Fallback::Export),
        }
    }

    /// The aggregate with a name, within the component's namespace.
    pub fn aggregate_decl(&self, name: &str) -> Option<&AggregateDecl> {
        self.declarations
            .aggregates
            .iter()
            .find(|a| a.name.as_str() == name)
    }

    /// The component's name.
    pub fn name(&self) -> &ComponentName {
        &self.manifest.name
    }

    /// The elements content can call: those the component declares, then
    /// the element of each of its aggregates (D-72-1).
    pub fn elements(&self) -> impl Iterator<Item = &ElementSchema> {
        self.declarations.elements.iter().chain(&self.aggregates)
    }

    /// The element with a name, within the component's namespace: one it
    /// declares, or the element of one of its aggregates (D-72-1), a
    /// bodiless inline element that shows the aggregate's value.
    pub fn element(&self, name: &str) -> Option<&ElementSchema> {
        self.elements().find(|e| e.name.as_str() == name)
    }

    /// The property with a name, within the component's namespace.
    pub fn property(&self, name: &str) -> Option<&PropertyDecl> {
        self.declarations
            .properties
            .iter()
            .find(|p| p.name.as_str() == name)
    }

    /// The templates for an element: its default template and its named
    /// ones, in declaration order.
    pub fn templates_for<'a>(
        &'a self,
        element: &'a str,
    ) -> impl Iterator<Item = &'a TemplateDecl> + 'a {
        self.declarations
            .templates
            .iter()
            .filter(move |t| t.element.as_str() == element)
    }

    /// A word in a language, or `None` if the component has no string for
    /// that key in that language. Choosing a fallback language is the
    /// core's decision.
    pub fn locale_string(&self, lang: &str, key: &str) -> Option<&str> {
        self.declarations
            .locale_strings
            .iter()
            .find(|s| s.lang.eq_ignore_ascii_case(lang) && s.key.as_str() == key)
            .map(|s| s.text.as_str())
    }
}

/// A problem with a component's manifest or declarations, found when it is
/// registered.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct RegistryError {
    /// The component at fault.
    pub component: ComponentName,
    /// What is wrong.
    pub message: EcoString,
}

impl Display for RegistryError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "component `{}`: {}", self.component, self.message)
    }
}

impl std::error::Error for RegistryError {}

/// Collects the errors of one component.
struct Checker {
    component: ComponentName,
    errors: Vec<RegistryError>,
}

impl Checker {
    fn error(&mut self, message: EcoString) {
        self.errors.push(RegistryError {
            component: self.component.clone(),
            message,
        });
    }
}

/// Checks the layout containers: each named once, and opened by a property
/// of the component's own.
fn check_containers(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.containers.iter().map(|c| &c.name).collect();
    check_unique(cx, &names, |name| {
        eco_format!("layout container `{name}` is declared twice")
    });
    for container in &decls.containers {
        match decls
            .properties
            .iter()
            .find(|p| p.name == container.trigger)
        {
            None => cx.error(eco_format!(
                "layout container `{}` is opened by `{}`, which is not one of the \
                 component's properties",
                container.name,
                container.trigger
            )),
            // Every block inside the element would open the container again.
            Some(trigger) if trigger.inherited => cx.error(eco_format!(
                "layout container `{}` is opened by `{}`, which is inherited; a trigger \
                 must not be",
                container.name,
                container.trigger
            )),
            Some(_) => {}
        }
        // The Office writers read the properties a mapping names.
        for property in container.office_columns.iter().flat_map(|c| c.properties()) {
            if !decls.properties.iter().any(|p| p.name == *property) {
                cx.error(eco_format!(
                    "layout container `{}` maps `{property}` to Office columns, which is not \
                     one of the component's properties",
                    container.name
                ));
            }
        }
    }
}

fn check_furniture(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.furniture.iter().map(|f| &f.name).collect();
    check_unique(cx, &names, |name| {
        eco_format!("page-furniture function `{name}` is declared twice")
    });
    for decl in &decls.furniture {
        if is_reserved_furniture(decl.name.as_str()) {
            cx.error(eco_format!(
                "page-furniture function `{}` has the name of a core `content` function",
                decl.name
            ));
        }
    }
}

/// Checks the unit registry's declarations (SPEC §3.2, §8.1): each unit
/// and prefix has a symbol, each name is letters, and each constant has a
/// name of letters, digits and `_` and a symbol, declared once. The core
/// reads constants' values and units when it builds a build's registry.
fn check_units(cx: &mut Checker, decls: &Declarations) {
    let letters = |s: &str| !s.is_empty() && s.chars().all(char::is_alphabetic);
    for unit in &decls.units {
        if unit.symbol.trim().is_empty() || unit.symbol.chars().any(char::is_whitespace) {
            cx.error(eco_format!(
                "unit `{}` has no symbol, or one with spaces",
                unit.symbol
            ));
        }
        for name in &unit.names {
            if !letters(name) {
                cx.error(eco_format!(
                    "unit `{}` has the name `{name}`: a unit's name is letters",
                    unit.symbol
                ));
            }
        }
    }
    for (n, unit) in decls.units.iter().enumerate() {
        if decls.units[..n].iter().any(|u| u.symbol == unit.symbol) {
            cx.error(eco_format!("unit `{}` is declared twice", unit.symbol));
        }
    }
    for (n, prefix) in decls.prefixes.iter().enumerate() {
        if !letters(&prefix.symbol) {
            cx.error(eco_format!(
                "prefix `{}`: a prefix's symbol is letters",
                prefix.symbol
            ));
        }
        if prefix
            .names
            .iter()
            .any(|name| !letters(name) || name.chars().count() < 2)
        {
            cx.error(eco_format!(
                "prefix `{}`: a prefix's names are letters, at least two",
                prefix.symbol
            ));
        }
        if decls.prefixes[..n]
            .iter()
            .any(|p| p.symbol == prefix.symbol)
        {
            cx.error(eco_format!("prefix `{}` is declared twice", prefix.symbol));
        }
    }
    for (n, constant) in decls.constants.iter().enumerate() {
        let name = &constant.name;
        let named = name.starts_with(char::is_alphabetic)
            && name.chars().all(|c| c.is_alphanumeric() || c == '_');
        if !named {
            cx.error(eco_format!(
                "constant `{name}`: a constant's name is letters, digits and `_`, starting with a letter"
            ));
        }
        if constant.symbol.trim().is_empty() {
            cx.error(eco_format!("constant `{name}` has no symbol"));
        }
        if decls.constants[..n].iter().any(|c| &c.name == name) {
            cx.error(eco_format!("constant `{name}` is declared twice"));
        }
    }
}

/// Checks the reference text (D-1586-1): each declaration named once,
/// setting at least one element, each one of the component's and set by
/// one declaration only, and reading properties the component declares,
/// each once.
fn check_references(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.references.iter().map(|r| &r.name).collect();
    check_unique(cx, &names, |name| {
        eco_format!("reference text `{name}` is declared twice")
    });
    for (n, decl) in decls.references.iter().enumerate() {
        if decl.elements.is_empty() {
            cx.error(eco_format!(
                "reference text `{}` sets no element",
                decl.name
            ));
        }
        let set: Vec<&Name> = decl.elements.iter().collect();
        check_unique(cx, &set, |element| {
            eco_format!("reference text `{}` sets `{element}` twice", decl.name)
        });
        for element in &decl.elements {
            if !decls.elements.iter().any(|e| e.name == *element) {
                cx.error(eco_format!(
                    "reference text `{}` sets `{element}`, which is not one of the \
                     component's elements",
                    decl.name
                ));
            }
            let earlier = decls.references[..n]
                .iter()
                .find(|other| other.elements.contains(element));
            if let Some(other) = earlier {
                cx.error(eco_format!(
                    "reference texts `{}` and `{}` both set `{element}`",
                    other.name,
                    decl.name
                ));
            }
        }
        let read: Vec<&Name> = decl.properties.iter().collect();
        check_unique(cx, &read, |property| {
            eco_format!("reference text `{}` reads `{property}` twice", decl.name)
        });
        for property in &decl.properties {
            if !decls.properties.iter().any(|p| p.name == *property) {
                cx.error(eco_format!(
                    "reference text `{}` reads `{property}`, which the component does not \
                     declare",
                    decl.name
                ));
            }
        }
    }
}

/// Checks the asset importers: each format is declared once, has no name
/// of the core's own readers, and lists each extension once, without a
/// dot and in lower case.
fn check_importers(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.importers.iter().map(|i| &i.name).collect();
    check_unique(cx, &names, |name| {
        eco_format!("importer `{name}` is declared twice")
    });
    for (n, decl) in decls.importers.iter().enumerate() {
        for ext in &decl.extensions {
            if let Some(other) = decls.importers[..n]
                .iter()
                .find(|o| o.extensions.contains(ext))
            {
                cx.error(eco_format!(
                    "importers `{}` and `{}` both read the extension `{ext}`",
                    other.name,
                    decl.name
                ));
            }
        }
        if crate::RESERVED_FORMATS.contains(&decl.name.as_str()) {
            cx.error(eco_format!(
                "importer `{}` has the name of a format the core reads itself",
                decl.name
            ));
        }
        for (i, ext) in decl.extensions.iter().enumerate() {
            let plain = !ext.is_empty()
                && ext
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
            if !plain {
                cx.error(eco_format!(
                    "importer `{}` declares the extension `{ext}`: an extension is lower-case \
                     letters and digits, without the dot",
                    decl.name
                ));
            }
            if decl.extensions[..i].contains(ext) {
                cx.error(eco_format!(
                    "importer `{}` declares the extension `{ext}` twice",
                    decl.name
                ));
            }
        }
    }
}

/// Checks the maths functions: each declared once, its parameters each
/// named once, the positional ones first, and the positional ones a call
/// must give before those it may leave out.
fn check_math_functions(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.math_functions.iter().map(|f| &f.name).collect();
    check_unique(cx, &names, |name| {
        eco_format!("maths function `{name}` is declared twice")
    });
    for decl in &decls.math_functions {
        let params: Vec<&Name> = decl.params.iter().map(|p| &p.name).collect();
        check_unique(cx, &params, |param| {
            eco_format!(
                "maths function `{}` declares the parameter `{param}` twice",
                decl.name
            )
        });
        let mut named = false;
        let mut optional = false;
        for param in &decl.params {
            if !param.positional {
                named = true;
                continue;
            }
            if named {
                cx.error(eco_format!(
                    "maths function `{}` declares the positional parameter `{}` after a named one",
                    decl.name,
                    param.name
                ));
            }
            if param.required && optional {
                cx.error(eco_format!(
                    "maths function `{}` requires the parameter `{}` after one a call may leave out",
                    decl.name,
                    param.name
                ));
            }
            optional |= !param.required;
        }
    }
}

/// Checks the target mappings: each names an element of the component
/// (one it declares, or an aggregate's), is declared once, and lists each
/// target once, and only targets written from the styled tree.
fn check_mappings(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.mappings.iter().map(|m| &m.element).collect();
    check_unique(cx, &names, |name| {
        eco_format!("the target mapping of `{name}` is declared twice")
    });
    for mapping in &decls.mappings {
        let aggregate = decls.aggregates.iter().any(|a| a.name == mapping.element);
        if !aggregate && !decls.elements.iter().any(|e| e.name == mapping.element) {
            cx.error(eco_format!(
                "a target mapping is declared for `{}`, which is not an element of this \
                 component",
                mapping.element
            ));
        }
        for target in &mapping.targets {
            if !MAPPED_TARGETS.contains(target) {
                cx.error(eco_format!(
                    "the target mapping of `{}` lists `{target}`, which the core lays out: \
                     only DOCX and PPTX take a target mapping",
                    mapping.element
                ));
            }
        }
        let targets: Vec<_> = mapping.targets.iter().map(|t| t.as_str()).collect();
        check_unique(cx, &targets, |t| {
            eco_format!(
                "the target mapping of `{}` lists target `{t}` more than once",
                mapping.element
            )
        });
    }
}

fn check_runtime(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.runtime.iter().map(|r| &r.element).collect();
    check_unique(cx, &names, |name| {
        eco_format!("the runtime behaviour of `{name}` is declared twice")
    });
    for decl in &decls.runtime {
        match decls.elements.iter().find(|e| e.name == decl.element) {
            None => cx.error(eco_format!(
                "a runtime behaviour is declared for `{}`, which is not an element of this \
                 component",
                decl.element
            )),
            Some(schema)
                if decl.input && !schema.fields.iter().any(|f| f.name.as_str() == "name") =>
            {
                cx.error(eco_format!(
                    "`{}` is declared an input, which is named by its `name` field, but it has \
                     no `name` field",
                    decl.element
                ))
            }
            Some(_) => {}
        }
    }
    let scopes: Vec<&Name> = decls.input_scopes.iter().collect();
    check_unique(cx, &scopes, |name| {
        eco_format!("`{name}` is declared an input scope twice")
    });
    for scope in &decls.input_scopes {
        if !decls.elements.iter().any(|e| &e.name == scope) {
            cx.error(eco_format!(
                "`{scope}` is declared an input scope, but it is not an element of this component"
            ));
        }
        if decls.runtime.iter().any(|r| &r.element == scope) {
            cx.error(eco_format!(
                "`{scope}` is declared an input scope and a dynamic element; a scope holds \
                 inputs and is none itself"
            ));
        }
    }
}

/// Checks the states: each element's declared once, an element of the
/// component, with each state named once and none with the name of a
/// pseudo-class of the stylesheet language.
fn check_states(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.states.iter().map(|s| &s.element).collect();
    check_unique(cx, &names, |name| {
        eco_format!("the states of `{name}` are declared twice")
    });
    for decl in &decls.states {
        if !decls.elements.iter().any(|e| e.name == decl.element) {
            cx.error(eco_format!(
                "states are declared for `{}`, which is not an element of this component",
                decl.element
            ));
        }
        let states: Vec<&Name> = decl.states.iter().collect();
        check_unique(cx, &states, |state| {
            eco_format!("`{}` declares the state `{state}` twice", decl.element)
        });
        for state in &decl.states {
            if crate::state::RESERVED_STATES.contains(&state.as_str()) {
                cx.error(eco_format!(
                    "`{}` declares the state `{state}`, which is the name of a pseudo-class of \
                     the stylesheet language",
                    decl.element
                ));
            }
        }
    }
}

/// Checks the slide elements: each declared once, a block of the
/// component, and no dynamic element or input scope, which stand on a
/// `#slide` (SPEC §10.6).
fn check_slides(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.slides.iter().map(|s| &s.element).collect();
    check_unique(cx, &names, |name| {
        eco_format!("`{name}` is declared a slide element twice")
    });
    for decl in &decls.slides {
        match decls.elements.iter().find(|e| e.name == decl.element) {
            None => cx.error(eco_format!(
                "`{}` is declared a slide element, but it is not an element of this component",
                decl.element
            )),
            Some(schema) if schema.kind != ElementKind::Block => cx.error(eco_format!(
                "`{}` is declared a slide element, but it is not a block; only a block starts \
                 a slide",
                decl.element
            )),
            Some(_) => {}
        }
        if decls.runtime.iter().any(|r| r.element == decl.element)
            || decls.input_scopes.contains(&decl.element)
        {
            cx.error(eco_format!(
                "`{}` is declared a slide element and a dynamic element or input scope; a slide \
                 holds them and is none itself",
                decl.element
            ));
        }
    }
}

/// Checks the editor affordances: each element's declared once, an
/// element of the component; each field affordance names a field of the
/// element's own once, with a widget that fits its type, a valid range
/// and locale strings the component declares; each handle sets a number
/// field within valid steps; and a grid's distances are positive.
fn check_affordances(cx: &mut Checker, decls: &Declarations) {
    use crate::{FieldType, Widget};
    let names: Vec<&Name> = decls.affordances.iter().map(|a| &a.element).collect();
    check_unique(cx, &names, |name| {
        eco_format!("the affordances of `{name}` are declared twice")
    });
    let has_string = |key: &Name| decls.locale_strings.iter().any(|s| s.key == *key);
    let number = |ty: &FieldType| matches!(ty, FieldType::Int | FieldType::Number);
    for decl in &decls.affordances {
        let element = &decl.element;
        let Some(schema) = decls.elements.iter().find(|e| e.name == *element) else {
            cx.error(eco_format!(
                "affordances are declared for `{element}`, which is not an element of this \
                 component"
            ));
            continue;
        };
        let fields: Vec<&Name> = decl.fields.iter().map(|f| &f.field).collect();
        check_unique(cx, &fields, |field| {
            eco_format!("the affordances of `{element}` show the field `{field}` twice")
        });
        for field in &decl.fields {
            let name = &field.field;
            let Some(ty) = schema.field(name.as_str()).map(|f| &f.ty) else {
                cx.error(eco_format!(
                    "the affordances of `{element}` show `{name}`, which is not a field of it"
                ));
                continue;
            };
            let (fits, steps) = match &field.widget {
                Widget::Spinner(steps) | Widget::Slider(steps) => (number(ty), Some(steps)),
                Widget::Toggle => (*ty == FieldType::Bool, None),
                Widget::Choice => (matches!(ty, FieldType::Choice(_)), None),
                Widget::Text | Widget::Multiline => {
                    (matches!(ty, FieldType::Str | FieldType::Content), None)
                }
                Widget::Label => (*ty == FieldType::Ref, None),
                // Rows or a dictionary, by the file chosen: any value.
                Widget::DataFile => (*ty == FieldType::Any, None),
                _ => (true, None),
            };
            if !fits {
                cx.error(eco_format!(
                    "the affordances of `{element}` give `{name}` a widget that does not fit \
                     its type"
                ));
            }
            if steps.is_some_and(|s| !s.is_valid()) {
                cx.error(eco_format!(
                    "the affordances of `{element}` give `{name}` a range that is not valid: a \
                     finite step greater than zero and finite bounds in order"
                ));
            }
            for key in field.label.iter().chain(&field.help) {
                if !has_string(key) {
                    cx.error(eco_format!(
                        "the affordances of `{element}` name the locale string `{key}`, which \
                         the component does not declare"
                    ));
                }
            }
        }
        for handle in &decl.handles {
            let name = &handle.field;
            match schema.field(name.as_str()) {
                Some(f) if number(&f.ty) => {}
                Some(_) => cx.error(eco_format!(
                    "a handle of `{element}` sets `{name}`, which is not a number field"
                )),
                None => cx.error(eco_format!(
                    "a handle of `{element}` sets `{name}`, which is not a field of it"
                )),
            }
            let per_ok = handle
                .per
                .is_none_or(|p| p.to_pt().is_finite() && p.to_pt() > 0.0);
            if !handle.steps.is_valid() || !per_ok {
                cx.error(eco_format!(
                    "a handle of `{element}` on `{name}` has steps or a length that are not \
                     valid"
                ));
            }
        }
        if decl.grid.is_some_and(|g| !g.is_valid()) {
            cx.error(eco_format!(
                "the snapping grid of `{element}` has a distance that is not finite and \
                 greater than zero"
            ));
        }
    }
}

/// Checks the insert-menu entries: each named once, shown as a locale
/// string the component declares, and each call in it of an element of
/// the component, giving its fields once each, every required one among
/// them, with a value, and a body exactly where the element has one.
fn check_insert_entries(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.insert_entries.iter().map(|e| &e.name).collect();
    check_unique(cx, &names, |name| {
        eco_format!("the insert entry `{name}` is declared twice")
    });
    for entry in &decls.insert_entries {
        let at = &entry.name;
        if !decls.locale_strings.iter().any(|s| s.key == entry.label) {
            cx.error(eco_format!(
                "the insert entry `{at}` is shown as the locale string `{}`, which the \
                 component does not declare",
                entry.label
            ));
        }
        for call in entry.call.calls() {
            let element = &call.element;
            let Some(schema) = decls.elements.iter().find(|e| e.name == *element) else {
                cx.error(eco_format!(
                    "the insert entry `{at}` calls `{element}`, which is not an element of this \
                     component"
                ));
                continue;
            };
            let fields: Vec<&Name> = call.fields.iter().map(|(f, _)| f).collect();
            check_unique(cx, &fields, |field| {
                eco_format!("the insert entry `{at}` gives `{element}`'s `{field}` twice")
            });
            for (field, value) in &call.fields {
                if schema.field(field.as_str()).is_none()
                    && !UNIVERSAL_FIELDS.contains(&field.as_str())
                {
                    cx.error(eco_format!(
                        "the insert entry `{at}` gives `{element}` the field `{field}`, which it \
                         does not have"
                    ));
                }
                if value.trim().is_empty() {
                    cx.error(eco_format!(
                        "the insert entry `{at}` gives `{element}`'s `{field}` no value"
                    ));
                }
            }
            for required in schema.fields.iter().filter(|f| f.default.is_none()) {
                if !call.fields.iter().any(|(f, _)| *f == required.name) {
                    cx.error(eco_format!(
                        "the insert entry `{at}` does not give `{element}` its required field \
                         `{}`",
                        required.name
                    ));
                }
            }
            let has_body = !matches!(schema.body, Body::None);
            if call.body.is_some() != has_body {
                cx.error(eco_format!(
                    "the insert entry `{at}` gives `{element}` {}",
                    if has_body {
                        "no body, though it has one"
                    } else {
                        "a body, though it has none"
                    }
                ));
            }
        }
    }
}

/// Checks the Studio contributions: each status item, panel and command
/// named once and each variant given one role; every word a locale string
/// the component declares; a status item's aggregate one of the
/// component's; a panel's elements the component's, listed once, with a
/// field column naming a field, or computed field, of one of them; a
/// command inserting one of the component's insert entries, or setting a
/// field of one of its elements to a value.
fn check_studio(cx: &mut Checker, decls: &Declarations) {
    use crate::{ColumnValue, CommandAction};
    let studio = &decls.studio;
    let has_string = |key: &Name| decls.locale_strings.iter().any(|s| s.key == *key);
    let word = |cx: &mut Checker, what: EcoString, key: &Name| {
        if !has_string(key) {
            cx.error(eco_format!(
                "{what} is shown as the locale string `{key}`, which the component does not \
                 declare"
            ));
        }
    };
    let names: Vec<&Name> = studio.status_items.iter().map(|i| &i.name).collect();
    check_unique(cx, &names, |name| {
        eco_format!("the status item `{name}` is declared twice")
    });
    for item in &studio.status_items {
        let name = &item.name;
        word(cx, eco_format!("the status item `{name}`"), &item.label);
        if !decls.aggregates.iter().any(|a| a.name == item.aggregate) {
            cx.error(eco_format!(
                "the status item `{name}` shows the aggregate `{}`, which is not one of this \
                 component's",
                item.aggregate
            ));
        }
    }
    let names: Vec<&Name> = studio.summary_panels.iter().map(|p| &p.name).collect();
    check_unique(cx, &names, |name| {
        eco_format!("the summary panel `{name}` is declared twice")
    });
    for panel in &studio.summary_panels {
        let name = &panel.name;
        word(cx, eco_format!("the summary panel `{name}`"), &panel.title);
        if panel.elements.is_empty() {
            cx.error(eco_format!("the summary panel `{name}` lists no elements"));
        }
        let elements: Vec<&Name> = panel.elements.iter().collect();
        check_unique(cx, &elements, |element| {
            eco_format!("the summary panel `{name}` lists `{element}` twice")
        });
        for element in &panel.elements {
            if !decls.elements.iter().any(|e| e.name == *element) {
                cx.error(eco_format!(
                    "the summary panel `{name}` lists `{element}`, which is not an element of \
                     this component"
                ));
            }
        }
        for column in &panel.columns {
            word(
                cx,
                eco_format!("a column of the summary panel `{name}`"),
                &column.label,
            );
            if let ColumnValue::Field(fields) = &column.value {
                if fields.is_empty() {
                    cx.error(eco_format!(
                        "a column of the summary panel `{name}` shows a field but names none"
                    ));
                }
                for field in fields {
                    let found = panel.elements.iter().any(|element| {
                        decls
                            .elements
                            .iter()
                            .find(|e| e.name == *element)
                            .is_some_and(|e| e.field(field.as_str()).is_some())
                            || decls
                                .computed_fields
                                .iter()
                                .any(|c| c.element == *element && c.name == *field)
                    });
                    if !found {
                        cx.error(eco_format!(
                            "a column of the summary panel `{name}` shows `{field}`, which is not \
                             a field of any element it lists"
                        ));
                    }
                }
            }
        }
    }
    let names: Vec<&Name> = studio.commands.iter().map(|c| &c.name).collect();
    check_unique(cx, &names, |name| {
        eco_format!("the command `{name}` is declared twice")
    });
    for command in &studio.commands {
        let name = &command.name;
        word(cx, eco_format!("the command `{name}`"), &command.label);
        match &command.action {
            CommandAction::Insert(entry) => {
                if !decls.insert_entries.iter().any(|e| e.name == *entry) {
                    cx.error(eco_format!(
                        "the command `{name}` inserts `{entry}`, which is not one of this \
                         component's insert entries"
                    ));
                }
            }
            CommandAction::SetField {
                element,
                field,
                value,
            } => match decls.elements.iter().find(|e| e.name == *element) {
                None => cx.error(eco_format!(
                    "the command `{name}` sets a field of `{element}`, which is not an element \
                     of this component"
                )),
                Some(schema) if schema.field(field.as_str()).is_none() => cx.error(eco_format!(
                    "the command `{name}` sets `{field}`, which is not a field of \
                         `{element}`"
                )),
                Some(_) if value.trim().is_empty() => cx.error(eco_format!(
                    "the command `{name}` sets `{element}`'s `{field}` to no value"
                )),
                Some(_) => {}
            },
        }
    }
    let variants: Vec<&Name> = studio.variant_roles.iter().map(|r| &r.variant).collect();
    check_unique(cx, &variants, |variant| {
        eco_format!("the variant `{variant}` is given a role twice")
    });
    for role in &studio.variant_roles {
        word(
            cx,
            eco_format!("the role of the variant `{}`", role.variant),
            &role.label,
        );
    }
}

/// Reports every item that appears more than once in `items`, once each.
fn check_unique<T: PartialEq>(cx: &mut Checker, items: &[T], message: impl Fn(&T) -> EcoString) {
    for (i, item) in items.iter().enumerate() {
        let first = items.iter().position(|other| other == item) == Some(i);
        if first && items[i + 1..].contains(item) {
            cx.error(message(item));
        }
    }
}

fn check_manifest(cx: &mut Checker, manifest: &ComponentManifest) {
    if !SUPPORTED_INTERFACES.contains(&manifest.interface) {
        cx.error(eco_format!(
            "it targets interface version {}, but this compiler supports version {}",
            manifest.interface,
            INTERFACE_VERSION
        ));
    }
    let targets: Vec<_> = manifest.targets.iter().map(|t| t.as_str()).collect();
    check_unique(cx, &targets, |t| {
        eco_format!("target `{t}` is listed more than once")
    });
}

fn check_locale_strings(cx: &mut Checker, strings: &[LocaleString]) {
    for string in strings {
        if !is_language_tag(&string.lang) {
            cx.error(eco_format!(
                "locale string `{}` has an invalid language tag `{}`",
                string.key,
                string.lang
            ));
        }
    }
    let keys: Vec<_> = strings
        .iter()
        .map(|s| (s.lang.to_ascii_lowercase(), &s.key))
        .collect();
    check_unique(cx, &keys, |(lang, key)| {
        eco_format!("locale string `{key}` is declared more than once for `{lang}`")
    });
}

/// Whether `tag` looks like a BCP 47 language tag: a primary language of two
/// to eight letters, then subtags of one to eight letters or digits.
fn is_language_tag(tag: &str) -> bool {
    let mut subtags = tag.split('-');
    let primary = subtags.next().unwrap_or_default();
    (2..=8).contains(&primary.len())
        && primary.chars().all(|c| c.is_ascii_alphabetic())
        && subtags
            .all(|s| (1..=8).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric()))
}

fn check_elements(cx: &mut Checker, elements: &[ElementSchema], strings: &[LocaleString]) {
    let names: Vec<_> = elements.iter().map(|e| &e.name).collect();
    check_unique(cx, &names, |n| {
        eco_format!("element `{n}` is declared more than once")
    });
    for element in elements {
        check_element(cx, element, strings);
    }
}

/// Whether a field type holds content inside an array or dictionary, at any
/// depth, which the core does not locate or style (SPEC §3.2).
fn holds_collected_content(ty: &FieldType) -> bool {
    fn holds(ty: &FieldType) -> bool {
        match ty {
            FieldType::Content => true,
            FieldType::Array(item) | FieldType::Dict(item) => holds(item),
            _ => false,
        }
    }
    matches!(ty, FieldType::Array(item) | FieldType::Dict(item) if holds(item))
}

fn check_element(cx: &mut Checker, element: &ElementSchema, strings: &[LocaleString]) {
    let name = &element.name;
    let fields: Vec<_> = element.fields.iter().map(|f| &f.name).collect();
    check_unique(cx, &fields, |f| {
        eco_format!("element `{name}` declares field `{f}` more than once")
    });

    for field in &element.fields {
        let field_name = &field.name;
        if UNIVERSAL_FIELDS.contains(&field_name.as_str()) {
            cx.error(eco_format!(
                "element `{name}` declares field `{field_name}`, which every element already has"
            ));
        }
        if field_name.as_str() == BODY {
            cx.error(eco_format!(
                "element `{name}` declares field `body`, which names the body"
            ));
        }
        if let FieldType::Choice(options) = &field.ty {
            if options.is_empty() {
                cx.error(eco_format!(
                    "field `{field_name}` of element `{name}` is a choice without options"
                ));
            }
            if options.iter().any(|o| o.is_empty()) {
                cx.error(eco_format!(
                    "field `{field_name}` of element `{name}` has an empty option"
                ));
            }
            check_unique(cx, options, |o| {
                eco_format!(
                    "field `{field_name}` of element `{name}` lists option {o:?} more than once"
                )
            });
        }
        if holds_collected_content(&field.ty) {
            cx.error(eco_format!(
                "field `{field_name}` of element `{name}` has type `{}`: arrays and dictionaries \
                 of content are not supported; hold several pieces of content as child elements \
                 of the body",
                field.ty
            ));
        }
        if field.ty.is_presentational() && !field.layout_data {
            cx.error(eco_format!(
                "field `{field_name}` of element `{name}` has type `{}`, which is formatting \
                 unless the field is marked as layout data",
                field.ty
            ));
        } else if field.layout_data && !field.ty.is_presentational() {
            cx.error(eco_format!(
                "field `{field_name}` of element `{name}` is marked as layout data, \
                 but only lengths and colours can be"
            ));
        }
        if let Some(default) = &field.default
            && !field.ty.accepts(default)
        {
            cx.error(eco_format!(
                "the default of field `{field_name}` of element `{name}` has type `{}`, \
                 but the field has type `{}`",
                default.type_name(),
                field.ty
            ));
        }
    }

    if let Body::Slots(slots) = &element.body {
        if slots.is_empty() {
            cx.error(eco_format!(
                "element `{name}` has a body of slots, but no slots"
            ));
        }
        let slot_names: Vec<_> = slots.iter().map(|s| &s.name).collect();
        check_unique(cx, &slot_names, |s| {
            eco_format!("element `{name}` declares slot `{s}` more than once")
        });
        for slot in slots {
            let slot = slot.name.as_str();
            if slot == BODY || UNIVERSAL_FIELDS.contains(&slot) || element.field(slot).is_some() {
                cx.error(eco_format!(
                    "slot `{slot}` of element `{name}` has the name of a field; \
                     an instance stores the slot's content under that name"
                ));
            }
        }
    }

    check_unique(cx, &element.positional, |p| {
        eco_format!("element `{name}` lists positional field `{p}` more than once")
    });
    for positional in &element.positional {
        let ok = match positional.as_str() {
            BODY => element.body != Body::None,
            field => element.field(field).is_some(),
        };
        if !ok {
            cx.error(eco_format!(
                "element `{name}` lists `{positional}` as positional, but has no such field"
            ));
        }
    }

    if let Some(key) = &element.ref_key
        && !strings
            .iter()
            .any(|s| &s.key == key && s.lang.eq_ignore_ascii_case("en"))
    {
        cx.error(eco_format!(
            "element `{name}` has the reference key `{key}`, but no English locale string for it"
        ));
    }
}

fn check_properties(cx: &mut Checker, properties: &[PropertyDecl]) {
    let names: Vec<_> = properties.iter().map(|p| &p.name).collect();
    check_unique(cx, &names, |n| {
        eco_format!("property `{n}` is declared more than once")
    });
    for property in properties {
        if has_empty_keywords(&property.ty) {
            cx.error(eco_format!(
                "property `{}` has a keyword type without keywords",
                property.name
            ));
        }
        if let Some(word) = reserved_keyword(&property.ty) {
            cx.error(eco_format!(
                "property `{}` lists `{word}` as a keyword, but stylesheets write it as a value; \
                 use its own type instead",
                property.name
            ));
        }
        if !property.ty.accepts(&property.initial) {
            cx.error(eco_format!(
                "the initial value of property `{}` has type `{}`, but the property takes `{}`",
                property.name,
                property.initial.type_name(),
                property.ty
            ));
        }
    }
}

fn has_empty_keywords(ty: &PropertyType) -> bool {
    match ty {
        PropertyType::Keyword(words) | PropertyType::Call(words) => words.is_empty(),
        PropertyType::List(item) => has_empty_keywords(item),
        PropertyType::AnyOf(types) => types.is_empty() || types.iter().any(has_empty_keywords),
        _ => false,
    }
}

/// Words that stylesheets read as values, so a keyword of that name could
/// never be written.
const RESERVED_WORDS: &[&str] = &["none", "auto", "true", "false"];

fn reserved_keyword(ty: &PropertyType) -> Option<&Name> {
    match ty {
        PropertyType::Keyword(words) => words.iter().find(|w| RESERVED_WORDS.contains(&w.as_str())),
        PropertyType::List(item) => reserved_keyword(item),
        PropertyType::AnyOf(types) => types.iter().find_map(reserved_keyword),
        _ => None,
    }
}

fn check_templates(cx: &mut Checker, templates: &[TemplateDecl], elements: &[ElementSchema]) {
    let ids: Vec<_> = templates.iter().map(template_id).collect();
    check_unique(cx, &ids, |id| {
        eco_format!("template `{id}` is declared more than once")
    });
    for (template, id) in templates.iter().zip(&ids) {
        if !elements.iter().any(|e| e.name == template.element) {
            cx.error(eco_format!(
                "template `{id}` renders `{}`, which is not an element of this component",
                template.element
            ));
        }
        if template.parts.trim().is_empty() {
            cx.error(eco_format!("template `{id}` has no parts"));
        }
    }
}

/// How a template is named in messages: `example` for a default template,
/// `example as compact` for a named one.
fn template_id(template: &TemplateDecl) -> EcoString {
    match &template.name {
        Some(name) => eco_format!("{} as {name}", template.element),
        None => eco_format!("{}", template.element),
    }
}

/// Checks the computed fields: each is a field of one of the component's
/// elements that the element does not declare itself, declared once, of a
/// type a template can show (not content), reading fields its elements
/// have, each once.
fn check_computed_fields(cx: &mut Checker, decls: &Declarations) {
    let keys: Vec<(&Name, &Name)> = decls
        .computed_fields
        .iter()
        .map(|d| (&d.element, &d.name))
        .collect();
    check_unique(cx, &keys, |(element, name)| {
        eco_format!("computed field `{name}` of `{element}` is declared twice")
    });
    let fields = |field: &Name| {
        UNIVERSAL_FIELDS.contains(&field.as_str())
            || decls
                .elements
                .iter()
                .any(|e| e.fields.iter().any(|f| f.name == *field))
    };
    for decl in &decls.computed_fields {
        let Some(element) = decls.elements.iter().find(|e| e.name == decl.element) else {
            cx.error(eco_format!(
                "computed field `{}` is of `{}`, which is not one of the component's elements",
                decl.name,
                decl.element
            ));
            continue;
        };
        let declared = UNIVERSAL_FIELDS.contains(&decl.name.as_str())
            || decl.name.as_str() == BODY
            || element.fields.iter().any(|f| f.name == decl.name)
            || element.slot(decl.name.as_str()).is_some();
        if declared {
            cx.error(eco_format!(
                "computed field `{}` of `{}` has the name of a field the element declares",
                decl.name,
                decl.element
            ));
        }
        if decl.ty == FieldType::Content {
            cx.error(eco_format!(
                "computed field `{}` of `{}` has the type content, which a component cannot \
                 compute",
                decl.name,
                decl.element
            ));
        }
        let reads: Vec<&Name> = decl.reads.iter().collect();
        check_unique(cx, &reads, |field| {
            eco_format!(
                "computed field `{}` of `{}` reads `{field}` twice",
                decl.name,
                decl.element
            )
        });
        for field in &decl.reads {
            if !fields(field) {
                cx.error(eco_format!(
                    "computed field `{}` of `{}` reads `{field}`, which no element of the \
                     component has",
                    decl.name,
                    decl.element
                ));
            }
        }
    }
}

/// Checks the aggregates: each named once, and not like one of the
/// component's elements, whose names share the namespace; each reading
/// fields of the component's elements, each once. The fields lints read
/// are checked the same way.
fn check_aggregates(cx: &mut Checker, decls: &Declarations) {
    let names: Vec<&Name> = decls.aggregates.iter().map(|a| &a.name).collect();
    check_unique(cx, &names, |name| {
        eco_format!("aggregate `{name}` is declared twice")
    });
    // The universal fields (`id`, `class` ..) are fields of every element.
    let fields = |field: &Name| {
        UNIVERSAL_FIELDS.contains(&field.as_str())
            || decls
                .elements
                .iter()
                .any(|e| e.fields.iter().any(|f| f.name == *field))
    };
    for aggregate in &decls.aggregates {
        if decls.elements.iter().any(|e| e.name == aggregate.name) {
            cx.error(eco_format!(
                "aggregate `{}` has the name of one of the component's elements",
                aggregate.name
            ));
        }
        let reads: Vec<&Name> = aggregate.reads.iter().collect();
        check_unique(cx, &reads, |field| {
            eco_format!("aggregate `{}` reads `{field}` twice", aggregate.name)
        });
        for field in &aggregate.reads {
            if !fields(field) {
                cx.error(eco_format!(
                    "aggregate `{}` reads `{field}`, which no element of the component has",
                    aggregate.name
                ));
            }
        }
    }
    if let LintReads::Fields(reads) = &decls.lint_reads {
        let listed: Vec<&Name> = reads.iter().collect();
        check_unique(cx, &listed, |field| {
            eco_format!("the lints read `{field}` twice")
        });
        for field in reads {
            if !fields(field) {
                cx.error(eco_format!(
                    "the lints read `{field}`, which no element of the component has"
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ecow::EcoVec;

    use super::*;
    use crate::element::{ContentKind, ElementKind, FieldDecl, SlotDecl};
    use crate::geom::Abs;
    use crate::names::Target;
    use crate::value::Value;

    fn name(text: &str) -> Name {
        Name::new(text).unwrap()
    }

    struct Test(ComponentManifest, Declarations);

    impl Component for Test {
        fn manifest(&self) -> ComponentManifest {
            self.0.clone()
        }

        fn declarations(&self) -> Declarations {
            self.1.clone()
        }
    }

    fn manifest(name: &str) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new(name).unwrap(),
            semver::Version::new(0, 1, 0),
            [Target::Pdf],
        )
    }

    fn example() -> Declarations {
        let mut element = ElementSchema::new(name("example"), ElementKind::Block);
        element.fields = EcoVec::from([
            FieldDecl::with_default(name("title"), FieldType::Content, Value::None),
            FieldDecl::with_default(
                name("difficulty"),
                FieldType::Choice(EcoVec::from(["core".into(), "extension".into()])),
                Value::Str("core".into()),
            ),
        ]);
        element.body = Body::Slots(EcoVec::from([
            SlotDecl::new(name("statement"), ContentKind::Blocks),
            SlotDecl::new(name("solution"), ContentKind::Blocks),
        ]));
        element.ref_key = Some(name("example"));
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([element]);
        declarations.properties = EcoVec::from([PropertyDecl::new(
            name("example-gap"),
            PropertyType::Length,
            Value::Length(Abs::pt(6.0)),
        )]);
        declarations.templates = EcoVec::from([TemplateDecl::new(
            name("example"),
            "body: slot(statement) rule(0.4pt) slot(solution);",
        )]);
        declarations.locale_strings =
            EcoVec::from([LocaleString::new("en", name("example"), "Example")]);
        declarations
    }

    fn messages(result: Result<(), Vec<RegistryError>>) -> Vec<String> {
        result
            .err()
            .unwrap_or_default()
            .iter()
            .map(|e| e.message.to_string())
            .collect()
    }

    #[test]
    fn reference_text_sets_the_component_s_own_elements() {
        let mut decls = example();
        decls.references = EcoVec::from([
            crate::ReferenceDecl::new(name("cites"), [name("example"), name("missing")])
                .reading([name("example-gap"), name("example-gap")]),
            crate::ReferenceDecl::new(name("again"), [name("example")]).reading([name("nowhere")]),
            crate::ReferenceDecl::new(name("again"), []),
        ]);
        let mut registry = Registry::new();
        assert_eq!(
            messages(registry.register(Test(manifest("refs"), decls))),
            [
                "reference text `again` is declared twice",
                "reference text `cites` sets `missing`, which is not one of \
                 the component's elements",
                "reference text `cites` reads `example-gap` twice",
                "reference texts `cites` and `again` both set `example`",
                "reference text `again` reads `nowhere`, which the component \
                 does not declare",
                "reference text `again` sets no element",
            ]
        );
        let mut decls = example();
        decls.references =
            EcoVec::from([crate::ReferenceDecl::new(name("cites"), [name("example")])
                .reading([name("example-gap")])]);
        assert!(registry.register(Test(manifest("refs"), decls)).is_ok());
    }

    #[test]
    fn registers_and_looks_up() {
        let mut registry = Registry::new();
        registry
            .register(Test(manifest("@school/blocks"), example()))
            .unwrap();
        let component = registry.by_namespace("blocks").unwrap();
        assert_eq!(component.name().as_str(), "@school/blocks");
        assert_eq!(component.element("example").unwrap().fields.len(), 2);
        assert!(component.property("example-gap").is_some());
        assert_eq!(component.templates_for("example").count(), 1);
        assert_eq!(component.locale_string("EN", "example"), Some("Example"));
        assert_eq!(component.locale_string("pl", "example"), None);
    }

    #[test]
    fn rejects_clashing_components() {
        let mut registry = Registry::new();
        registry
            .register(Test(manifest("blocks"), example()))
            .unwrap();
        let again = registry.register(Test(manifest("blocks"), Declarations::default()));
        assert_eq!(
            messages(again),
            ["a component named `blocks` is already registered"]
        );
        let same_namespace =
            registry.register(Test(manifest("@school/blocks"), Declarations::default()));
        assert_eq!(
            messages(same_namespace),
            ["namespace `blocks` is already used by component `blocks`"]
        );
    }

    #[test]
    fn rejects_content_in_arrays_and_dictionaries() {
        let mut decls = example();
        let element = &mut decls.elements.make_mut()[0];
        element.fields.push(FieldDecl::with_default(
            name("options"),
            FieldType::Array(Box::new(FieldType::Content)),
            Value::None,
        ));
        element.fields.push(FieldDecl::with_default(
            name("cells"),
            FieldType::Dict(Box::new(FieldType::Array(Box::new(FieldType::Content)))),
            Value::None,
        ));
        element.fields.push(FieldDecl::with_default(
            name("tags"),
            FieldType::Array(Box::new(FieldType::Str)),
            Value::None,
        ));
        let result = Registry::new().register(Test(manifest("blocks"), decls));
        assert_eq!(
            messages(result),
            [
                "field `options` of element `example` has type `array(content)`: arrays and \
                 dictionaries of content are not supported; hold several pieces of content as \
                 child elements of the body",
                "field `cells` of element `example` has type `dict(array(content))`: arrays and \
                 dictionaries of content are not supported; hold several pieces of content as \
                 child elements of the body",
            ]
        );
    }

    #[test]
    fn rejects_bad_declarations() {
        let mut decls = example();
        let element = &mut decls.elements.make_mut()[0];
        element
            .fields
            .push(FieldDecl::required(name("class"), FieldType::Str));
        element
            .fields
            .push(FieldDecl::required(name("gap"), FieldType::Length));
        element.fields.push(FieldDecl {
            layout_data: true,
            ..FieldDecl::required(name("count"), FieldType::Int)
        });
        element.fields.push(FieldDecl::with_default(
            name("count"),
            FieldType::Int,
            Value::Bool(true),
        ));
        element.ref_key = Some(name("sample"));
        element
            .fields
            .push(FieldDecl::required(name("body"), FieldType::Content));
        element
            .fields
            .push(FieldDecl::required(name("statement"), FieldType::Content));
        element.positional = EcoVec::from([name("title"), name("caption"), name("title")]);
        element.fields.push(FieldDecl::with_default(
            name("level"),
            FieldType::Choice(EcoVec::from(["a".into(), "a".into(), "".into()])),
            Value::None,
        ));
        decls.properties.make_mut()[0].initial = Value::Int(1);
        decls.properties.push(PropertyDecl::new(
            name("example-fill"),
            PropertyType::Keyword(EcoVec::from([name("balance"), name("auto")])),
            Value::Keyword(name("balance")),
        ));
        decls
            .templates
            .push(TemplateDecl::named(name("figure"), name("wide"), " "));
        decls
            .locale_strings
            .push(LocaleString::new("EN", name("example"), "Sample"));
        let mut manifest = manifest("blocks");
        manifest.interface = 2;
        manifest.targets.push(Target::Pdf);

        let result = Registry::new().register(Test(manifest, decls));
        assert_eq!(
            messages(result),
            [
                "it targets interface version 2, but this compiler supports version 1",
                "target `pdf` is listed more than once",
                "locale string `example` is declared more than once for `en`",
                "element `example` declares field `count` more than once",
                "element `example` declares field `class`, which every element already has",
                "field `gap` of element `example` has type `length`, which is formatting \
                 unless the field is marked as layout data",
                "field `count` of element `example` is marked as layout data, \
                 but only lengths and colours can be",
                "the default of field `count` of element `example` has type `bool`, \
                 but the field has type `int`",
                "element `example` declares field `body`, which names the body",
                "field `level` of element `example` has an empty option",
                "field `level` of element `example` lists option \"a\" more than once",
                "slot `statement` of element `example` has the name of a field; \
                 an instance stores the slot's content under that name",
                "element `example` lists positional field `title` more than once",
                "element `example` lists `caption` as positional, but has no such field",
                "element `example` has the reference key `sample`, \
                 but no English locale string for it",
                "the initial value of property `example-gap` has type `int`, \
                 but the property takes `length`",
                "property `example-fill` lists `auto` as a keyword, but stylesheets write it \
                 as a value; use its own type instead",
                "template `figure as wide` renders `figure`, \
                 which is not an element of this component",
                "template `figure as wide` has no parts",
            ]
        );
    }

    #[test]
    fn checks_layout_containers() {
        use crate::container::ContainerDecl;
        let mut declarations = example();
        declarations.properties.push(
            PropertyDecl::new(name("spread"), PropertyType::Int, Value::Int(1))
                .with_inherited(true),
        );
        declarations.containers = EcoVec::from([
            ContainerDecl::new(name("columns"), name("example-gap")),
            ContainerDecl::new(name("columns"), name("example-gap")),
            ContainerDecl::new(name("rows"), name("nothing")),
            ContainerDecl::new(name("spread"), name("spread")),
            ContainerDecl::new(name("office"), name("example-gap")).with_office_columns(
                crate::container::OfficeColumns::new(name("example-gap"))
                    .with_rule(name("rule-colour")),
            ),
        ]);
        let mut registry = Registry::new();
        let errors = messages(registry.register(Test(manifest("blocks"), declarations)));
        assert_eq!(
            errors,
            [
                "layout container `columns` is declared twice",
                "layout container `rows` is opened by `nothing`, which is not one of the \
                 component's properties",
                "layout container `spread` is opened by `spread`, which is inherited; a \
                 trigger must not be",
                "layout container `office` maps `rule-colour` to Office columns, which is \
                 not one of the component's properties",
            ]
        );
    }

    #[test]
    fn checks_faces() {
        use crate::face::FaceDecl;
        let mut declarations = example();
        declarations.faces = ["ring", "ring"].map(|f| FaceDecl::new(name(f))).into();
        let mut registry = Registry::new();
        let errors = messages(registry.register(Test(manifest("blocks"), declarations)));
        assert_eq!(errors, ["face `ring` is declared twice"]);
    }

    #[test]
    fn checks_furniture_functions() {
        use crate::furniture::FurnitureDecl;
        let mut declarations = example();
        declarations.furniture = EcoVec::from([
            FurnitureDecl::new(name("turn-over")),
            FurnitureDecl::new(name("turn-over")),
            FurnitureDecl::new(name("page-number")),
            FurnitureDecl::new(name("page-count")),
        ]);
        let mut registry = Registry::new();
        let errors = messages(registry.register(Test(manifest("blocks"), declarations)));
        assert_eq!(
            errors,
            [
                "page-furniture function `turn-over` is declared twice",
                "page-furniture function `page-number` has the name of a core `content` function",
                "page-furniture function `page-count` has the name of a core `content` function",
            ]
        );
    }

    #[test]
    fn checks_target_mappings() {
        use crate::mapping::MappingDecl;
        let mut declarations = example();
        let element = declarations.elements[0].name.clone();
        declarations.mappings = EcoVec::from([
            MappingDecl::new(element.clone(), [Target::Docx, Target::Docx])
                .with_fallback(Fallback::Picture),
            MappingDecl::new(element.clone(), [Target::Pptx]),
            MappingDecl::new(name("nowhere"), [Target::Pdf]),
        ]);
        let mut registry = Registry::new();
        let errors = messages(registry.register(Test(manifest("blocks"), declarations.clone())));
        assert_eq!(
            errors,
            [
                format!("the target mapping of `{element}` is declared twice"),
                format!("the target mapping of `{element}` lists target `docx` more than once"),
                "a target mapping is declared for `nowhere`, which is not an element of this \
                 component"
                    .into(),
                "the target mapping of `nowhere` lists `pdf`, which the core lays out: only DOCX \
                 and PPTX take a target mapping"
                    .into(),
            ]
        );

        declarations.mappings = EcoVec::from([
            MappingDecl::new(element.clone(), [Target::Docx]).with_fallback(Fallback::Picture)
        ]);
        let mut registry = Registry::new();
        registry
            .register(Test(manifest("blocks"), declarations))
            .unwrap();
        let registered = registry.get("blocks").unwrap();
        assert_eq!(
            registered.mapping(element.as_str()),
            (&[Target::Docx][..], Fallback::Picture)
        );
        assert_eq!(
            registered.mapping("elsewhere"),
            (&registered.manifest.targets[..], Fallback::Export)
        );
    }
}
