//! Structured validation errors, context path tracking, `Validate`/`ValidateFields`, and autoref probing.

use crate::schema::Schema;
use crate::schema::SchemaExpr;
use crate::schema::SchemaField;
use indexmap::IndexMap;
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

/// One structured validation failure, omitting `field` for root-level errors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationError {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub code: String,
    pub message: String,
}

impl ValidationError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: None,
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn for_field(
        field: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            field: Some(field.into()),
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.field {
            Some(field) => write!(f, "{field}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl Schema for ValidationError {
    fn schema() -> SchemaExpr {
        SchemaExpr::named(
            "ValidationError",
            SchemaExpr::obj(
                vec![
                    SchemaField::new(
                        "field",
                        SchemaExpr::exact_optional(SchemaExpr::String),
                        false,
                    ),
                    SchemaField::new("code", SchemaExpr::String, false),
                    SchemaField::new("message", SchemaExpr::String, false),
                ],
                None,
            ),
            None,
        )
    }
}

/// Accumulated list of validation failures returned by [`Validate::validate`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ValidationErrors(Vec<ValidationError>);

impl ValidationErrors {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn from_vec(errors: Vec<ValidationError>) -> Self {
        Self(errors)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn as_slice(&self) -> &[ValidationError] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<ValidationError> {
        self.0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, ValidationError> {
        self.0.iter()
    }

    pub fn push(&mut self, error: ValidationError) {
        self.0.push(error);
    }

    pub fn extend(&mut self, errors: impl IntoIterator<Item = ValidationError>) {
        self.0.extend(errors);
    }

    pub fn into_result(self) -> Result<(), Self> {
        if self.0.is_empty() { Ok(()) } else { Err(self) }
    }
}

impl fmt::Display for ValidationErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut iter = self.0.iter();
        if let Some(first) = iter.next() {
            write!(f, "{first}")?;
            for err in iter {
                write!(f, "; {err}")?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for ValidationErrors {}

impl Schema for ValidationErrors {
    fn schema() -> SchemaExpr {
        SchemaExpr::array(ValidationError::schema())
    }
}

enum PathFrame<'a> {
    Root,
    Field {
        parent: &'a PathFrame<'a>,
        name: &'a str,
    },
    Index {
        parent: &'a PathFrame<'a>,
        index: usize,
    },
}

enum PathSegment<'a> {
    Field(&'a str),
    Index(usize),
}

impl PathFrame<'_> {
    fn format_path(&self) -> Option<String> {
        let mut segments = Vec::new();
        let mut current = self;
        loop {
            match current {
                PathFrame::Root => break,
                PathFrame::Field { parent, name } => {
                    segments.push(PathSegment::Field(name));
                    current = parent;
                }
                PathFrame::Index { parent, index } => {
                    segments.push(PathSegment::Index(*index));
                    current = parent;
                }
            }
        }
        if segments.is_empty() {
            return None;
        }
        segments.reverse();
        let mut out = String::new();
        for segment in segments {
            match segment {
                PathSegment::Field(name) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(name);
                }
                PathSegment::Index(index) => {
                    use fmt::Write as _;
                    let _ = write!(out, "[{index}]");
                }
            }
        }
        Some(out)
    }
}

/// Borrowed validation accumulator tracking the current field/index path on the stack.
pub struct ValidationContext<'a> {
    path: PathFrame<'a>,
    errors: &'a mut Vec<ValidationError>,
}

impl<'a> ValidationContext<'a> {
    pub fn root(errors: &'a mut Vec<ValidationError>) -> Self {
        Self {
            path: PathFrame::Root,
            errors,
        }
    }

    pub fn error(&mut self, code: impl Into<String>, message: impl Into<String>) {
        self.errors.push(ValidationError {
            field: self.path.format_path(),
            code: code.into(),
            message: message.into(),
        });
    }

    pub fn check(&mut self, cond: bool, code: impl Into<String>, message: impl Into<String>) {
        if !cond {
            self.error(code, message);
        }
    }

    pub fn with_field(&mut self, name: &str, f: impl FnOnce(&mut ValidationContext<'_>)) {
        let mut child = ValidationContext {
            path: PathFrame::Field {
                parent: &self.path,
                name,
            },
            errors: self.errors,
        };
        f(&mut child);
    }

    pub fn with_index(&mut self, index: usize, f: impl FnOnce(&mut ValidationContext<'_>)) {
        let mut child = ValidationContext {
            path: PathFrame::Index {
                parent: &self.path,
                index,
            },
            errors: self.errors,
        };
        f(&mut child);
    }

    pub fn error_count(&self) -> usize {
        self.errors.len()
    }
}

/// Validates a value by appending structured errors into a [`ValidationContext`].
pub trait Validate {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>);

    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = Vec::new();
        let mut ctx = ValidationContext::root(&mut errors);
        self.validate_into(&mut ctx);
        ValidationErrors::from_vec(errors).into_result()
    }
}

/// Field-only validation hook for types that supply a manual `impl Validate` with cross-field checks.
pub trait ValidateFields {
    fn validate_fields_into(&self, ctx: &mut ValidationContext<'_>);
}

/// Autoref probe allowing macros to validate types implementing `Validate` while skipping others.
pub struct ValidateProbe<'a, T: ?Sized>(pub &'a T);

#[doc(hidden)]
pub trait HasValidate {
    fn probe_validate(&self, ctx: &mut ValidationContext<'_>);
    fn probe_validate_result(&self) -> Result<(), ValidationErrors>;
}

impl<T: Validate + ?Sized> HasValidate for &ValidateProbe<'_, T> {
    fn probe_validate(&self, ctx: &mut ValidationContext<'_>) {
        self.0.validate_into(ctx);
    }

    fn probe_validate_result(&self) -> Result<(), ValidationErrors> {
        self.0.validate()
    }
}

#[doc(hidden)]
pub trait FallbackValidate {
    fn probe_validate(&self, ctx: &mut ValidationContext<'_>);
    fn probe_validate_result(&self) -> Result<(), ValidationErrors>;
}

impl<T: ?Sized> FallbackValidate for ValidateProbe<'_, T> {
    fn probe_validate(&self, _ctx: &mut ValidationContext<'_>) {}

    fn probe_validate_result(&self) -> Result<(), ValidationErrors> {
        Ok(())
    }
}

impl<T: Validate + ?Sized> Validate for &T {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        (**self).validate_into(ctx);
    }
}

impl<T: Validate + ?Sized> Validate for Box<T> {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        (**self).validate_into(ctx);
    }
}

impl<T: Validate + ?Sized> Validate for Arc<T> {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        (**self).validate_into(ctx);
    }
}

impl<T: Validate + ?Sized> Validate for Rc<T> {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        (**self).validate_into(ctx);
    }
}

impl<T: Validate> Validate for Option<T> {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        if let Some(value) = self {
            value.validate_into(ctx);
        }
    }
}

impl<T: Validate> Validate for [T] {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        for (idx, item) in self.iter().enumerate() {
            ctx.with_index(idx, |ctx| item.validate_into(ctx));
        }
    }
}

impl<T: Validate> Validate for Vec<T> {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        self.as_slice().validate_into(ctx);
    }
}

impl<K: AsRef<str>, V: Validate, S> Validate for HashMap<K, V, S> {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        for (key, value) in self {
            ctx.with_field(key.as_ref(), |ctx| value.validate_into(ctx));
        }
    }
}

impl<K: AsRef<str>, V: Validate> Validate for BTreeMap<K, V> {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        for (key, value) in self {
            ctx.with_field(key.as_ref(), |ctx| value.validate_into(ctx));
        }
    }
}

impl<K: AsRef<str>, V: Validate, S> Validate for IndexMap<K, V, S> {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        for (key, value) in self {
            ctx.with_field(key.as_ref(), |ctx| value.validate_into(ctx));
        }
    }
}
