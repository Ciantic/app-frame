//! Built-in validation rules for strings, collections, numbers, UUIDs, emails, and regex patterns.

use crate::validation::ValidationContext;
use indexmap::IndexMap;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt;

/// Length abstraction used by `min_length` and `max_length` (Unicode scalar count for strings).
pub trait HasLength {
    fn validation_len(&self) -> usize;
    fn length_unit(&self) -> &'static str;
}

impl HasLength for str {
    fn validation_len(&self) -> usize {
        self.chars().count()
    }

    fn length_unit(&self) -> &'static str {
        "characters"
    }
}

impl HasLength for String {
    fn validation_len(&self) -> usize {
        self.chars().count()
    }

    fn length_unit(&self) -> &'static str {
        "characters"
    }
}

impl HasLength for Cow<'_, str> {
    fn validation_len(&self) -> usize {
        self.chars().count()
    }

    fn length_unit(&self) -> &'static str {
        "characters"
    }
}

impl<T> HasLength for [T] {
    fn validation_len(&self) -> usize {
        self.len()
    }

    fn length_unit(&self) -> &'static str {
        "items"
    }
}

impl<T> HasLength for Vec<T> {
    fn validation_len(&self) -> usize {
        self.len()
    }

    fn length_unit(&self) -> &'static str {
        "items"
    }
}

impl<T, S> HasLength for HashSet<T, S> {
    fn validation_len(&self) -> usize {
        self.len()
    }

    fn length_unit(&self) -> &'static str {
        "items"
    }
}

impl<T> HasLength for BTreeSet<T> {
    fn validation_len(&self) -> usize {
        self.len()
    }

    fn length_unit(&self) -> &'static str {
        "items"
    }
}

impl<K, V, S> HasLength for HashMap<K, V, S> {
    fn validation_len(&self) -> usize {
        self.len()
    }

    fn length_unit(&self) -> &'static str {
        "items"
    }
}

impl<K, V> HasLength for BTreeMap<K, V> {
    fn validation_len(&self) -> usize {
        self.len()
    }

    fn length_unit(&self) -> &'static str {
        "items"
    }
}

impl<K, V, S> HasLength for IndexMap<K, V, S> {
    fn validation_len(&self) -> usize {
        self.len()
    }

    fn length_unit(&self) -> &'static str {
        "items"
    }
}

/// Finiteness check for floating-point numbers.
pub trait IsFinite {
    fn is_finite_value(&self) -> bool;
}

impl IsFinite for f32 {
    fn is_finite_value(&self) -> bool {
        self.is_finite()
    }
}

impl IsFinite for f64 {
    fn is_finite_value(&self) -> bool {
        self.is_finite()
    }
}

pub fn non_empty(value: &str, ctx: &mut ValidationContext<'_>) {
    ctx.check(!value.is_empty(), "required", "must not be empty");
}

pub fn trimmed_non_empty(value: &str, ctx: &mut ValidationContext<'_>) {
    ctx.check(!value.trim().is_empty(), "required", "must not be blank");
}

pub fn min_length<T: HasLength + ?Sized>(value: &T, min: usize, ctx: &mut ValidationContext<'_>) {
    if value.validation_len() < min {
        ctx.error(
            "min_length",
            format!("must be at least {min} {}", value.length_unit()),
        );
    }
}

pub fn max_length<T: HasLength + ?Sized>(value: &T, max: usize, ctx: &mut ValidationContext<'_>) {
    if value.validation_len() > max {
        ctx.error(
            "max_length",
            format!("must be at most {max} {}", value.length_unit()),
        );
    }
}

fn is_valid_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    if domain.contains('@') {
        return false;
    }
    let local_bytes = local.as_bytes();
    if local_bytes.is_empty() || local_bytes[0] == b'.' || local.contains("..") {
        return false;
    }
    let last_local = local_bytes[local_bytes.len() - 1];
    if !(last_local.is_ascii_alphanumeric() || matches!(last_local, b'_' | b'+' | b'-')) {
        return false;
    }
    if !local_bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'\'' | b'+' | b'-' | b'.'))
    {
        return false;
    }

    let mut labels = domain.split('.');
    let Some(mut prev) = labels.next() else {
        return false;
    };
    let mut count = 1usize;
    for next in labels {
        let bytes = prev.as_bytes();
        if bytes.is_empty() || !bytes[0].is_ascii_alphanumeric() {
            return false;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return false;
        }
        prev = next;
        count += 1;
    }
    count >= 2 && prev.len() >= 2 && prev.bytes().all(|b| b.is_ascii_alphabetic())
}

pub fn email(value: &str, ctx: &mut ValidationContext<'_>) {
    ctx.check(
        is_valid_email(value),
        "invalid_email",
        "must be a valid email address",
    );
}

pub fn uuid(value: &str, ctx: &mut ValidationContext<'_>) {
    ctx.check(
        uuid::Uuid::parse_str(value).is_ok(),
        "invalid_uuid",
        "must be a valid UUID",
    );
}

pub fn uuidv7(value: &str, ctx: &mut ValidationContext<'_>) {
    ctx.check(
        uuid::Uuid::parse_str(value).is_ok_and(|u| u.get_version_num() == 7),
        "invalid_uuidv7",
        "must be a valid UUIDv7",
    );
}

pub fn min_value<T: PartialOrd + fmt::Display + ?Sized>(
    value: &T,
    min: &T,
    ctx: &mut ValidationContext<'_>,
) {
    if !(value >= min) {
        ctx.error("min", format!("must be at least {min}"));
    }
}

pub fn max_value<T: PartialOrd + fmt::Display + ?Sized>(
    value: &T,
    max: &T,
    ctx: &mut ValidationContext<'_>,
) {
    if !(value <= max) {
        ctx.error("max", format!("must be at most {max}"));
    }
}

pub fn finite<T: IsFinite>(value: &T, ctx: &mut ValidationContext<'_>) {
    ctx.check(
        value.is_finite_value(),
        "invalid_number",
        "must be a finite number",
    );
}

pub fn pattern(
    value: &str,
    re: &regex::Regex,
    code: &str,
    message: &str,
    ctx: &mut ValidationContext<'_>,
) {
    ctx.check(re.is_match(value), code, message);
}
