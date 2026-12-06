use serde_json::Value;
use std::sync::OnceLock;

const SCHEMA_JSON: &str = include_str!("../../letcode.schema.json");

fn schema() -> Option<&'static Value> {
    static SCHEMA: OnceLock<Option<Value>> = OnceLock::new();
    SCHEMA
        .get_or_init(|| serde_json::from_str(SCHEMA_JSON).ok())
        .as_ref()
}

/// Returns `(description, key)`; the key replaces provider, model, and server names with `*`.
///
/// A leaf without its own description falls back to the nearest documented ancestor.
pub fn field_schema(path: &[&str]) -> Option<(String, String)> {
    let root = schema()?;
    let mut node = root;
    let mut fallback: Option<String> = None;
    let mut key_path: Vec<String> = Vec::new();
    for segment in path {
        if let Some(description) = node.get("description").and_then(Value::as_str) {
            fallback = Some(description.to_string());
        }
        let resolved = deref(root, node);
        let (child, dynamic) = if let Some(child) = resolved
            .get("properties")
            .and_then(|properties| properties.get(segment))
        {
            (child, false)
        } else {
            let child = resolved.get("additionalProperties")?;
            (child, true)
        };
        key_path.push(if dynamic {
            "*".to_string()
        } else {
            segment.to_string()
        });
        node = deref(root, child);
    }
    let description = node
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or(fallback)?;
    Some((description, key_path.join("/")))
}

pub fn field_is_array(path: &[&str]) -> bool {
    let Some(root) = schema() else {
        return false;
    };
    let mut node = root;
    for segment in path {
        let Some(child) = child_node(root, node, segment) else {
            return false;
        };
        node = deref(root, child);
    }
    node.get("type").and_then(Value::as_str) == Some("array") || node.get("items").is_some()
}

pub fn field_enum(path: &[&str]) -> Option<Vec<String>> {
    let root = schema()?;
    let mut node = root;
    for segment in path {
        node = child_node(root, node, segment)?;
    }
    let mut values = node
        .get("enum")
        .and_then(Value::as_array)
        .map(|members| {
            members
                .iter()
                .filter_map(enum_member_display)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    // `solo` is a historical alias of `yolo`; the editor offers the canonical value.
    if path.len() == 2 && path[0] == "permissions" && path[1] == "mode" {
        values.retain(|value| value != "solo");
    }
    if values.is_empty() {
        values = fallback_enum(path);
    }
    if values.is_empty() {
        None
    } else {
        Some(values)
    }
}

fn enum_member_display(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn fallback_enum(path: &[&str]) -> Vec<String> {
    let Some((last, prefix)) = path.split_last() else {
        return Vec::new();
    };
    if prefix.last() == Some(&"capabilities") && *last != "structured_output" {
        return ["auto", "true", "false"]
            .iter()
            .map(|value| value.to_string())
            .collect();
    }
    if prefix.last() == Some(&"generation") && *last == "max_output_tokens" {
        return ["auto", "omit"]
            .iter()
            .map(|value| value.to_string())
            .collect();
    }
    Vec::new()
}

pub fn entry_tables(path: &[&str]) -> Vec<String> {
    let Some(root) = schema() else {
        return Vec::new();
    };
    let mut node = root;
    for segment in path {
        let Some(child) = child_node(root, node, segment) else {
            return Vec::new();
        };
        node = deref(root, child);
    }
    node.get("properties")
        .and_then(Value::as_object)
        .map(|properties| {
            properties
                .iter()
                .filter(|(_, child)| {
                    deref(root, child)
                        .get("additionalProperties")
                        .is_some_and(Value::is_object)
                })
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The schema's own value for `path`: default, first enum member, or zero; required children included.
pub fn default_value(path: &[&str]) -> Option<toml_edit::Item> {
    let root = schema()?;
    let mut node = root;
    for segment in path {
        let child = child_node(root, node, segment)?;
        node = deref(root, child);
    }
    item_from_schema(root, node)
}

pub fn default_display(path: &[&str]) -> Option<String> {
    match default_value(path)? {
        toml_edit::Item::Value(value) => value_display(&value),
        _ => None,
    }
}

fn value_display(value: &toml_edit::Value) -> Option<String> {
    match value {
        toml_edit::Value::String(text) => Some(text.value().to_string()),
        toml_edit::Value::Integer(number) => Some(number.value().to_string()),
        toml_edit::Value::Float(number) => Some(number.value().to_string()),
        toml_edit::Value::Boolean(flag) => Some(flag.value().to_string()),
        toml_edit::Value::Array(values) => Some(
            values
                .iter()
                .filter_map(value_display)
                .collect::<Vec<_>>()
                .join(", "),
        ),
        _ => None,
    }
}

fn item_from_schema(root: &Value, node: &Value) -> Option<toml_edit::Item> {
    let node = deref(root, node);
    if let Some(default) = node.get("default").and_then(json_to_item) {
        return Some(default);
    }
    if let Some(member) = node
        .get("enum")
        .and_then(Value::as_array)
        .and_then(|values| values.first())
        .and_then(json_to_item)
    {
        return Some(member);
    }
    match node.get("type").and_then(Value::as_str) {
        Some("string") => Some(toml_edit::value(String::new())),
        Some("integer") | Some("number") => Some(toml_edit::value(0)),
        Some("boolean") => Some(toml_edit::value(false)),
        Some("array") => Some(toml_edit::value(toml_edit::Array::new())),
        Some("object") => {
            let mut table = toml_edit::Table::new();
            if let Some(required) = node.get("required").and_then(Value::as_array) {
                for name in required.iter().filter_map(Value::as_str) {
                    let Some(child) = child_node(root, node, name) else {
                        continue;
                    };
                    if let Some(item) = item_from_schema(root, child) {
                        table.insert(name, item);
                    }
                }
            }
            Some(toml_edit::Item::Table(table))
        }
        _ => None,
    }
}

fn json_to_item(value: &Value) -> Option<toml_edit::Item> {
    match value {
        Value::String(text) => Some(toml_edit::value(text.clone())),
        Value::Bool(flag) => Some(toml_edit::value(*flag)),
        Value::Number(number) => number
            .as_i64()
            .map(toml_edit::value)
            .or_else(|| number.as_f64().map(toml_edit::value)),
        _ => None,
    }
}

pub fn schema_properties(path: &[&str]) -> Vec<String> {
    let Some(root) = schema() else {
        return Vec::new();
    };
    let mut node = root;
    for segment in path {
        let Some(child) = child_node(root, node, segment) else {
            return Vec::new();
        };
        node = deref(root, child);
    }
    node.get("properties")
        .and_then(Value::as_object)
        .map(|properties| properties.keys().cloned().collect())
        .unwrap_or_default()
}

pub fn table_accepts_entries(path: &[&str]) -> bool {
    let Some(root) = schema() else {
        return false;
    };
    let mut node = root;
    for segment in path {
        let Some(child) = child_node(root, node, segment) else {
            return false;
        };
        node = deref(root, child);
    }
    node.get("additionalProperties")
        .is_some_and(Value::is_object)
}

#[cfg(test)]
pub fn schema_keys() -> Vec<String> {
    let Some(root) = schema() else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    collect_keys(root, root, &mut Vec::new(), &mut keys);
    keys.sort();
    keys
}

#[cfg(test)]
fn collect_keys(root: &Value, node: &Value, path: &mut Vec<String>, keys: &mut Vec<String>) {
    let node = deref(root, node);
    if !path.is_empty() && node.get("description").is_some() {
        keys.push(path.join("/"));
    }
    if let Some(properties) = node.get("properties").and_then(Value::as_object) {
        for (name, child) in properties {
            path.push(name.clone());
            collect_keys(root, child, path, keys);
            path.pop();
        }
    } else if let Some(child) = node.get("additionalProperties") {
        path.push("*".to_string());
        collect_keys(root, child, path, keys);
        path.pop();
    }
}

fn child_node<'a>(root: &'a Value, node: &'a Value, key: &str) -> Option<&'a Value> {
    let node = deref(root, node);
    if let Some(child) = node
        .get("properties")
        .and_then(|properties| properties.get(key))
    {
        return Some(deref(root, child));
    }
    // providers.<name>, models.<id>, and mcp.<name> are keyed maps.
    node.get("additionalProperties")
        .map(|child| deref(root, child))
}

fn deref<'a>(root: &'a Value, node: &'a Value) -> &'a Value {
    let Some(reference) = node.get("$ref").and_then(Value::as_str) else {
        return node;
    };
    let Some(pointer) = reference.strip_prefix("#/") else {
        return node;
    };
    let mut current = root;
    for segment in pointer.split('/') {
        let Some(next) = current.get(segment) else {
            return node;
        };
        current = next;
    }
    current
}
