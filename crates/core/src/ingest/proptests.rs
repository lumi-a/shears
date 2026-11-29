//! Property tests feeding ingest broken versions of real files.
//!
//! Each file starts out as a small well-formed template of a kind the default shapes and
//! adapters read, then gets a few of its subtrees replaced by random JSON, or is replaced by
//! random bytes entirely.

use proptest::prelude::*;
use serde_json::Value;

use super::{ingest, raw_file, ParseReport, RawFile, DEFAULT_PARSING_TOML};
use crate::model::Graph;

/// Each file's template + path.
const TEMPLATES: &[(&str, &str)] = &[
    (
        "registries/item.json",
        r#"{"minecraft:stick": "c", "minecraft:oak_planks": "c", "gtceu:iron_dust": "c"}"#,
    ),
    (
        "registries/fluid.json",
        r#"{"minecraft:water": "c", "gtceu:oxygen": "c"}"#,
    ),
    (
        "tags/minecraft/item/forge/rods.json",
        r##"["minecraft:stick", "#forge:dusts", "made_up:rod?", "#made_up:rods?"]"##,
    ),
    (
        "tags/minecraft/item/forge/dusts.json",
        r#"["gtceu:iron_dust"]"#,
    ),
    (
        "tags/minecraft/fluid/forge/oxygen.json",
        r#"["gtceu:oxygen"]"#,
    ),
    (
        "recipes/minecraft/shaped.json",
        r###"{"type": "minecraft:crafting_shaped", "key": {"#": {"item": "minecraft:oak_planks"}, "X": {"tag": "forge:rods"}}, "pattern": ["#X", "##"], "result": {"item": "minecraft:stick", "count": 4}}"###,
    ),
    (
        "recipes/minecraft/shapeless.json",
        r#"{"type": "minecraft:crafting_shapeless", "ingredients": [{"item": "minecraft:oak_planks"}, [{"item": "minecraft:stick"}, {"tag": "forge:rods"}]], "result": {"item": "minecraft:stick", "count": 2}}"#,
    ),
    (
        "recipes/minecraft/smelting.json",
        r#"{"type": "minecraft:smelting", "ingredient": {"tag": "forge:dusts"}, "result": "minecraft:stick", "cookingtime": 200}"#,
    ),
    (
        "recipes/minecraft/stonecutting.json",
        r#"{"type": "minecraft:stonecutting", "ingredient": {"item": "minecraft:oak_planks"}, "result": "stick", "count": 2}"#,
    ),
    (
        "recipes/minecraft/smithing.json",
        r#"{"type": "minecraft:smithing_transform", "template": {"item": "minecraft:stick"}, "base": {"tag": "forge:rods"}, "addition": {"item": "gtceu:iron_dust"}, "result": {"item": "minecraft:oak_planks"}}"#,
    ),
    (
        "recipes/gtceu/mixer/mix.json",
        r#"{"type": "gtceu:mixer", "duration": 100, "tickInputs": {"eu": [{"content": 30}]},
            "inputs": {
                "item": [
                    {"content": {"type": "gtceu:sized", "count": 2, "ingredient": {"item": "gtceu:iron_dust", "nbt": "{a:1}"}}},
                    {"content": {"type": "gtceu:sized", "count": 1, "ingredient": {"tag": "forge:rods"}}, "chance": 5000, "maxChance": 10000},
                    {"content": {"type": "gtceu:circuit", "configuration": 3}, "chance": 0},
                    {"content": {"type": "gtceu:sized", "count": 1, "ingredient": {"type": "gtceu:circuit", "configuration": 4}}, "chance": 0}
                ],
                "fluid": [
                    {"content": {"amount": 1000, "value": [{"fluid": "minecraft:water"}]}},
                    {"content": {"amount": 500, "value": [{"tag": "forge:oxygen"}]}}
                ]
            },
            "outputs": {
                "item": [
                    {"content": {"type": "gtceu:sized", "count": 1, "ingredient": {"item": "minecraft:stick"}}},
                    {"content": {"item": "minecraft:oak_planks"}, "chance": 2500}
                ],
                "fluid": [{"content": {"amount": 144, "value": [{"fluid": "gtceu:oxygen"}]}}]
            }}"#,
    ),
    (
        "recipes/enderio/alloy.json",
        r#"{"type": "enderio:alloy_smelting", "inputs": [{"count": 2, "ingredient": {"item": "minecraft:stick"}}, {"ingredient": {"tag": "forge:dusts"}}], "result": {"item": "gtceu:iron_dust"}}"#,
    ),
    (
        "recipes/nuclearcraft/press.json",
        r#"{"type": "nuclearcraft:pressurizer", "input": [{"item": "minecraft:stick"}, {"tag": "forge:rods"}], "output": [{"item": "minecraft:oak_planks", "count": 2}]}"#,
    ),
];

/// Keys the templates and adapters use, for random objects to have.
const KEYS: &[&str] = &[
    "type",
    "item",
    "tag",
    "fluid",
    "count",
    "amount",
    "chance",
    "maxChance",
    "content",
    "ingredient",
    "ingredients",
    "value",
    "configuration",
    "nbt",
    "key",
    "pattern",
    "result",
    "inputs",
    "outputs",
    "input",
    "output",
    "template",
    "base",
    "addition",
    "cookingtime",
    "duration",
    "eu",
];

/// Strings for random JSON: ids, tags and symbols of all kinds.
const STRINGS: &[&str] = &[
    "",
    "#",
    "X",
    "##",
    "🙂",
    "stick",
    "minecraft:stick",
    "minecraft:stick?",
    "gtceu:oxygen",
    "made_up:thing{a:1}",
    "forge:rods",
    "#forge:rods",
    "#forge:dusts?",
    "minecraft:crafting_shaped",
    "gtceu:mixer",
    "{configuration:1}",
];

/// Random JSON, mostly small, with keys and strings from [`KEYS`] and [`STRINGS`].
fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        prop_oneof![
            Just(-1_i64),
            Just(0),
            Just(1),
            Just(10_000),
            Just(i64::from(u32::MAX) + 1),
            any::<i64>(),
        ]
        .prop_map(Value::from),
        // A non-finite float becomes `null`.
        any::<f64>().prop_map(Value::from),
        prop::sample::select(STRINGS).prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map(prop::sample::select(KEYS), inner, 0..4).prop_map(
                |entries| {
                    Value::Object(
                        entries
                            .into_iter()
                            .map(|(key, value)| (key.to_owned(), value))
                            .collect(),
                    )
                }
            ),
        ]
    })
}

/// Replaces the subtree of `node` that `path` leads to with `replacement`.
///
/// Each step of `path` picks a child, modulo how many there are. The walk stops early at a
/// node without children.
fn replace_at(node: &mut Value, path: &[usize], replacement: Value) {
    if let Some((&choice, rest)) = path.split_first() {
        let child = match node {
            Value::Array(entries) => choice
                .checked_rem(entries.len())
                .and_then(|position| entries.get_mut(position)),
            Value::Object(entries) => choice
                .checked_rem(entries.len())
                .and_then(|position| entries.values_mut().nth(position)),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
        };
        if let Some(found) = child {
            replace_at(found, rest, replacement);
            return;
        }
    }
    *node = replacement;
}

/// `template` with up to three subtrees replaced by random JSON, or now and then random bytes
/// instead.
fn arb_contents(template: &'static str) -> impl Strategy<Value = Vec<u8>> {
    let replacements = prop::collection::vec(
        (prop::collection::vec(any::<usize>(), 0..6), arb_json()),
        0..4,
    );
    prop_oneof![
        9 => replacements.prop_map(move |chosen| {
            let mut value: Value =
                serde_json::from_str(template).expect("every template is valid JSON");
            for (path, replacement) in chosen {
                replace_at(&mut value, &path, replacement);
            }
            serde_json::to_vec(&value).expect("a serde_json value serializes")
        }),
        1 => prop::collection::vec(any::<u8>(), 0..16),
    ]
}

/// Most of the [`TEMPLATES`], each broken a little.
fn arb_files() -> impl Strategy<Value = Vec<RawFile>> {
    TEMPLATES
        .iter()
        .map(|&(path, template)| {
            prop::option::weighted(0.85, arb_contents(template))
                .prop_map(move |contents| contents.map(|bytes| raw_file(path, &bytes)))
        })
        .collect::<Vec<_>>()
        .prop_map(|files| files.into_iter().flatten().collect())
}

/// Ingests `files` with the default shapes, which always parse.
fn ingest_default(files: &[RawFile]) -> (Graph, ParseReport) {
    ingest(files, DEFAULT_PARSING_TOML).expect("DEFAULT_PARSING_TOML is valid")
}

/// Fails unless every index in `graph` is in bounds, and its registries, items and recipes
/// are sorted without duplicates.
fn check_consistent(graph: &Graph) -> Result<(), TestCaseError> {
    let registries = graph.registries();
    prop_assert!(registries.is_sorted_by(|a, b| a < b));
    prop_assert!(registries.iter().any(|name| name == "minecraft:item"));

    let in_registries = |index: usize| index < registries.len();
    let tags = graph.tags();
    for tag in tags {
        prop_assert!(in_registries(tag.registry().index()));
    }

    let classes = graph.classes();
    prop_assert!(classes.is_sorted_by(|a, b| a < b));

    let items = graph.items();
    prop_assert!(
        items.is_sorted_by(|a, b| (a.id(), a.registry()) < (b.id(), b.registry())),
        "items aren't sorted by id and registry, without duplicates"
    );
    for item in items {
        prop_assert!(in_registries(item.registry().index()));
        prop_assert!(item
            .class()
            .is_none_or(|class| class.index() < classes.len()));
        for tag in item.tags() {
            let found = tags.get(tag.index());
            prop_assert!(found.is_some_and(|data| data.registry() == item.registry()));
        }
    }

    let recipes = graph.recipes();
    prop_assert!(recipes.is_sorted_by(|a, b| a.id() < b.id()));
    for recipe in recipes {
        prop_assert!(recipe.rtype().index() < graph.recipe_types().len());
        for slot in recipe.inputs() {
            prop_assert!((0.0..=1.0).contains(&slot.chance()));
            prop_assert!(slot.tag().is_none_or(|tag| tag.index() < tags.len()));
            for member in slot.members() {
                prop_assert!(member.index() < items.len());
            }
        }
        for output in recipe.outputs() {
            prop_assert!((0.0..=1.0).contains(&output.chance()));
            prop_assert!(output.item().index() < items.len());
        }
    }
    Ok(())
}

/// `report`'s serialized diagnostics, sorted.
fn sorted_diagnostics(report: &ParseReport) -> Vec<String> {
    let mut diagnostics: Vec<String> = report
        .diagnostics
        .iter()
        .map(|diagnostic| serde_json::to_string(diagnostic).expect("a diagnostic serializes"))
        .collect();
    diagnostics.sort_unstable();
    diagnostics
}

proptest! {
    /// Ingest never panics and whatever it makes of broken files is nevertheless a
    /// consistent graph.
    #[test]
    fn ingest_makes_a_consistent_graph_of_broken_files(files in arb_files()) {
        let (graph, _report) = ingest_default(&files);

        check_consistent(&graph)?;
    }

    /// The order of files in the export makes no difference, apart from the order of
    /// diagnostics.
    #[test]
    fn ingest_doesnt_depend_on_the_order_of_files(
        (files, order) in arb_files().prop_flat_map(|files| {
            let order = Just((0..files.len()).collect::<Vec<_>>()).prop_shuffle();
            (Just(files), order)
        })
    ) {
        let shuffled: Vec<RawFile> = order
            .iter()
            .filter_map(|&position| files.get(position))
            .cloned()
            .collect();

        let (graph, report) = ingest_default(&files);
        let (shuffled_graph, shuffled_report) = ingest_default(&shuffled);

        prop_assert_eq!(
            serde_json::to_string(&graph).expect("a graph serializes"),
            serde_json::to_string(&shuffled_graph).expect("a graph serializes")
        );
        prop_assert_eq!(sorted_diagnostics(&report), sorted_diagnostics(&shuffled_report));
        prop_assert_eq!(
            serde_json::to_string(&report.registered_but_unreferenced)
                .expect("entries serialize"),
            serde_json::to_string(&shuffled_report.registered_but_unreferenced)
                .expect("entries serialize")
        );
    }
}
