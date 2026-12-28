//! The element schemas that transactions are checked against.

use folio_component::{ElementSchema, MathFunctionDecl};

/// Looks up the schema of the element a call names, as the file's scope
/// resolves it: `question`, or qualified, `exam.question`.
///
/// The core answers from the components in use, the project's own
/// `#element` declarations and the built-in elements, with the lockfile's
/// bindings for unqualified names. This crate only reads the answers.
pub trait Schemas {
    /// The schema of the element `callee` names, if it names one.
    fn element(&self, callee: &str) -> Option<&ElementSchema>;

    /// The component's maths function that a call in a formula names
    /// (`units.qty`, or `ce` where one component in use declares it),
    /// whose parameters tell the maths editor how to edit its arguments
    /// (SPEC §8.4): a number is typed as one word. None by default.
    fn math_function(&self, callee: &str) -> Option<MathFunctionDecl> {
        let _ = callee;
        None
    }

    /// Whether every file knows a name without an import, in a formula if
    /// `math`: Folio's own, or a component's. Of the elements alone by
    /// default.
    fn is_builtin(&self, name: &str, math: bool) -> bool {
        let _ = math;
        self.element(name).is_some()
    }
}

/// A list of schemas, found by name; a qualified callee is found by its
/// last part. Enough for tests and for hosts with a flat set of elements.
impl Schemas for [ElementSchema] {
    fn element(&self, callee: &str) -> Option<&ElementSchema> {
        let name = callee.rsplit('.').next().unwrap_or(callee);
        self.iter().find(|e| e.name.as_str() == name)
    }
}

impl Schemas for Vec<ElementSchema> {
    fn element(&self, callee: &str) -> Option<&ElementSchema> {
        self.as_slice().element(callee)
    }
}
