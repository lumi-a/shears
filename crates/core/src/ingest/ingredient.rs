//! Parses the ingredient JSON shapes recipe types use across mods.

use serde_json::Value;

use super::{with_namespace, Leaf, LeafKind};
use crate::model::RegistryIndex;

/// Parses a single alternative bare item or tag, of the registry at `registry`.
///
/// Didn't see an array nested inside so far, so for now we treat it as unrecognised instead of
/// flattening it.
fn parse_leaf(value: &Value, registry: RegistryIndex) -> Option<Leaf> {
    let kind = match value {
        Value::Object(map) => match (map.get("item"), map.get("tag")) {
            (Some(Value::String(item)), _) => LeafKind::Item(item.clone()),
            (_, Some(Value::String(tag))) => LeafKind::Tag(with_namespace(tag).into_owned()),
            _ => return None,
        },
        Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Array(_) => return None,
    };
    Some(Leaf { registry, kind })
}

/// Parses an ingredient into a list of alternatives (an OR), all in the registry at
/// `registry`.
///
/// Bare items or tags become a singleton lists. Arrays become a list.
///
/// Returns `None` for shapes this doesn't recognize.
pub(super) fn parse_ingredient(value: &Value, registry: RegistryIndex) -> Option<Vec<Leaf>> {
    match value {
        Value::Array(entries) => entries
            .iter()
            .map(|entry| parse_leaf(entry, registry))
            .collect(),
        Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Object(_) => parse_leaf(value, registry).map(|leaf| vec![leaf]),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{parse_ingredient, Leaf, LeafKind};
    use crate::model::RegistryIndex;

    /// Some registry's index.
    const REGISTRY: RegistryIndex = RegistryIndex::new(3);

    fn item(id: &str) -> Leaf {
        Leaf {
            registry: REGISTRY,
            kind: LeafKind::Item(id.to_owned()),
        }
    }

    #[test]
    fn parses_a_bare_item_as_a_singleton() {
        assert_eq!(
            parse_ingredient(&json!({"item": "minecraft:stick"}), REGISTRY),
            Some(vec![item("minecraft:stick")]),
        );
    }

    #[test]
    fn parses_a_bare_tag_as_a_singleton() {
        assert_eq!(
            parse_ingredient(&json!({"tag": "minecraft:planks"}), REGISTRY),
            Some(vec![Leaf {
                registry: REGISTRY,
                kind: LeafKind::Tag("minecraft:planks".to_owned()),
            }]),
        );
    }

    #[test]
    fn parses_a_flat_array_of_alternatives() {
        // The real shape, e.g. dye_blue_bed.json's bed-color ingredient: a flat list
        // of items, one array nesting level, no leaf is itself an array.
        assert_eq!(
            parse_ingredient(
                &json!([
                    {"item": "minecraft:red_bed"},
                    {"item": "minecraft:green_bed"},
                ]),
                REGISTRY
            ),
            Some(vec![item("minecraft:red_bed"), item("minecraft:green_bed")]),
        );
    }

    #[test]
    fn rejects_an_array_nested_inside_an_array() {
        // Hasn't been seen in any real recipe. Want to make sure
        // it shows up as a diagnostic
        // if that ever happens.
        assert_eq!(
            parse_ingredient(
                &json!([
                    {"item": "minecraft:blue_dye"},
                    [{"item": "minecraft:red_bed"}, {"item": "minecraft:green_bed"}],
                ]),
                REGISTRY
            ),
            None,
        );
    }

    #[test]
    fn rejects_unrecognized_shapes() {
        assert_eq!(
            parse_ingredient(&json!({"type": "forge:compound"}), REGISTRY),
            None
        );
    }
}
