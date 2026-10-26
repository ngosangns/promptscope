//! The draft 2020-12 subset the contract schemas use: type (including nullable
//! arrays), enum, required, properties, additionalProperties, items, and `$ref`.
//! External refs resolve against the directory holding the schemas.

use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn validate(instance: &Value, schema_text: &str, directory: &Path) -> Result<(), String> {
    let root: Value = serde_json::from_str(schema_text)
        .map_err(|error| format!("schema is not JSON: {error}"))?;
    walk(instance, &root, &root, directory, "$", 0)
}

/// Validate against a node of a larger document, keeping the document as the
/// root for `$ref` lookups.
pub fn validate_with_root(
    instance: &Value,
    schema: &Value,
    root: &Value,
    directory: &Path,
) -> Result<(), String> {
    walk(instance, schema, root, directory, "$", 0)
}

fn walk(
    instance: &Value,
    schema: &Value,
    root: &Value,
    directory: &Path,
    path: &str,
    depth: usize,
) -> Result<(), String> {
    if depth > 32 {
        return Err(format!("{path}: schema nested too deep"));
    }
    let Some(schema) = schema.as_object() else {
        return Err(format!("{path}: schema is not an object"));
    };
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let (resolved, resolved_root, resolved_dir) = resolve(reference, root, directory, path)?;
        return walk(
            instance,
            &resolved,
            &resolved_root,
            &resolved_dir,
            path,
            depth + 1,
        );
    }
    if let Some(types) = type_names(schema.get("type")) {
        if !types.iter().any(|name| matches(name, instance)) {
            return Err(format!(
                "{path}: expected {}, got {}",
                types.join(" or "),
                kind(instance)
            ));
        }
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        if !options.iter().any(|option| option == instance) {
            return Err(format!("{path}: value not in enum"));
        }
    }
    if let Some(constant) = schema.get("const") {
        if constant != instance {
            return Err(format!("{path}: value does not match const"));
        }
    }
    if let Some(object) = instance.as_object() {
        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if schema.get("additionalProperties").and_then(Value::as_bool) == Some(false) {
            for key in object.keys() {
                if !properties.contains_key(key) {
                    return Err(format!("{path}.{key}: unexpected property"));
                }
            }
        }
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for key in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(key) {
                    return Err(format!("{path}.{key}: missing required property"));
                }
            }
        }
        for (key, child) in &properties {
            if let Some(value) = object.get(key) {
                walk(
                    value,
                    child,
                    root,
                    directory,
                    &format!("{path}.{key}"),
                    depth + 1,
                )?;
            }
        }
    }
    if let (Some(items), Some(array)) = (schema.get("items"), instance.as_array()) {
        for (index, item) in array.iter().enumerate() {
            walk(
                item,
                items,
                root,
                directory,
                &format!("{path}[{index}]"),
                depth + 1,
            )?;
        }
    }
    Ok(())
}

fn resolve(
    reference: &str,
    root: &Value,
    directory: &Path,
    path: &str,
) -> Result<(Value, Value, PathBuf), String> {
    if let Some(pointer) = reference.strip_prefix("#/") {
        let mut node = root;
        for part in pointer.split('/') {
            node = node
                .get(part)
                .ok_or_else(|| format!("{path}: unresolved {reference}"))?;
        }
        return Ok((node.clone(), root.clone(), directory.to_path_buf()));
    }
    let file = directory.join(reference);
    let text = std::fs::read_to_string(&file)
        .map_err(|error| format!("{path}: could not read {reference}: {error}"))?;
    let external: Value =
        serde_json::from_str(&text).map_err(|error| format!("{path}: {reference}: {error}"))?;
    Ok((external.clone(), external, directory.to_path_buf()))
}

fn type_names(value: Option<&Value>) -> Option<Vec<String>> {
    match value? {
        Value::String(name) => Some(vec![name.clone()]),
        Value::Array(names) => names
            .iter()
            .map(|name| name.as_str().map(str::to_string))
            .collect(),
        _ => None,
    }
}

fn matches(name: &str, value: &Value) -> bool {
    match name {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => false,
    }
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
