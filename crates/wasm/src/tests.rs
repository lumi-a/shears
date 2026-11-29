//! Tests of [`Session`] on a small export, outside WASM.

use serde_json::{json, Value};
use shears_core::ingest::{RawFile, DEFAULT_PARSING_TOML};

use crate::{Error, Session};

/// Requires sticks, which need planks, which need logs.
const STICK_RULES: &str = r#"
[[item]]
reason = "sticks are useful"
filter = { id = "minecraft:stick" }
action.required = true
"#;

/// The planks recipe, which [`Session::file_text`] should give back as it is.
const PLANKS_RECIPE: &str = r#"{"type": "minecraft:crafting_shapeless", "ingredients": [{"tag": "minecraft:logs"}], "result": {"item": "minecraft:oak_planks", "count": 4}}"#;

/// An export where any log makes 4 planks, which make 4 sticks, and dirt is just there.
fn export() -> Vec<RawFile> {
    [
        (
            "registries/item.json",
            r#"{"minecraft:dirt": "net.minecraft.world.item.BlockItem", "minecraft:oak_log": "net.minecraft.world.item.BlockItem", "minecraft:oak_planks": "net.minecraft.world.item.BlockItem", "minecraft:stick": "net.minecraft.world.item.Item"}"#,
        ),
        ("registries/fluid.json", "{}"),
        ("tags/minecraft/item/minecraft/logs.json", r#"["minecraft:oak_log"]"#),
        ("recipes/minecraft/oak_planks.json", PLANKS_RECIPE),
        (
            "recipes/minecraft/stick.json",
            r##"{"type": "minecraft:crafting_shaped", "key": {"#": {"item": "minecraft:oak_planks"}}, "pattern": ["#", "#"], "result": {"item": "minecraft:stick", "count": 4}}"##,
        ),
    ]
    .into_iter()
    .map(|(path, text)| RawFile {
        path: path.to_owned(),
        bytes: text.as_bytes().to_vec(),
    })
    .collect()
}

/// A session of [`export`], ingested with the vanilla preset (an empty parsing.shears.toml).
fn session() -> Session {
    Session::ingesting(String::new(), export(), "")
        .expect("an empty parsing.shears.toml parses")
}

/// `result`'s JSON, parsed.
fn parsed(result: Result<String, Error>) -> Value {
    serde_json::from_str(&result.expect("a successful call")).expect("valid JSON")
}

/// Applies `rules` to `session`, which has to work.
fn analyze(session: &mut Session, rules: &str) {
    let analysis = session.analyze_json(rules);

    assert!(analysis.is_ok(), "{analysis:?}");
}

/// A link to the item `id`, transitively required or not as `live` says.
fn item_link(id: &str, live: Option<bool>) -> Value {
    json!({"kind": "item", "registry": "minecraft:item", "id": id, "live": live})
}

/// A link to the recipe `id`, propagating or not as `live` says.
fn recipe_link(id: &str, live: Option<bool>) -> Value {
    json!({"kind": "recipe", "registry": null, "id": id, "live": live})
}

#[test]
fn open_rejects_bytes_that_arent_an_archive() {
    let error = Session::open(&[1, 2, 3], "").expect_err("not an archive");

    assert_eq!(
        error,
        Error::new(&"not a recognized archive: expected a .zip or .tar.zst file")
    );
}

#[test]
fn a_session_counts_and_shows_what_it_ingested() {
    let session = session();

    assert_eq!(session.file_count(), 5);
    assert_eq!(session.item_count(), 4);
    assert_eq!(session.recipe_count(), 2);
    assert_eq!(
        session.file_text("recipes/minecraft/oak_planks.json"),
        Ok(PLANKS_RECIPE.to_owned())
    );
    assert_eq!(
        session.file_text("recipes/minecraft/nothing.json"),
        Err(Error::new(
            &r#"no file "recipes/minecraft/nothing.json" in the export"#
        ))
    );
    assert_eq!(
        parsed(session.report_json()),
        json!({
            "diagnostics": [],
            "class_counts": {
                "net.minecraft.world.item.BlockItem": 3,
                "net.minecraft.world.item.Item": 1
            },
            "recipe_type_counts": {
                "minecraft:crafting_shaped": 1,
                "minecraft:crafting_shapeless": 1
            },
            "registered_but_unreferenced": [{"registry": "minecraft:item", "id": "minecraft:dirt"}]
        })
    );
}

#[test]
fn analyzing_again_diffs_against_the_previous_analysis() {
    let mut session = session();

    let first = parsed(session.analyze_json(STICK_RULES));
    let second = parsed(session.analyze_json(&format!(
        "{STICK_RULES}\n[[item]]\nreason = \"\"\nfilter = {{ id = \"minecraft:dirt\" }}\naction.required = true"
    )));

    assert_eq!(
        first,
        json!({
            "required_count": 1,
            "transitively_required_item_count": 3,
            "transitively_required_recipe_count": 2,
            "warnings": [],
            "diff": null
        })
    );
    assert_eq!(
        second,
        json!({
            "required_count": 2,
            "transitively_required_item_count": 4,
            "transitively_required_recipe_count": 2,
            "warnings": [],
            "diff": {
                "items_added": [{"id": "minecraft:dirt", "registry": "minecraft:item"}],
                "items_removed": [],
                "recipes_added": [],
                "recipes_removed": []
            }
        })
    );
}

#[test]
fn invalid_rules_are_an_error_and_keep_the_previous_analysis() {
    let mut session = session();
    analyze(&mut session, STICK_RULES);

    let error = session
        .analyze_json("[[item]]\nfilter = 5")
        .expect_err("invalid rules");
    let next = parsed(session.analyze_json(""));

    assert!(error.0.contains("reason"), "unexpected error: {error:?}");
    assert_eq!(
        next.pointer("/diff/items_removed")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(3),
        "the next analysis diffs against the one before the invalid rules"
    );
}

/// After a re-ingest, the graph and its indices are new, so the next analysis diffs against
/// the one before by id.
#[test]
fn a_reingest_keeps_the_previous_analysis_to_diff_against() {
    let mut session = session();
    analyze(&mut session, STICK_RULES);

    session
        .reingest(DEFAULT_PARSING_TOML)
        .expect("DEFAULT_PARSING_TOML parses");
    let after = parsed(session.analyze_json(""));

    assert_eq!(
        after.get("diff"),
        Some(&json!({
            "items_added": [],
            "items_removed": [
                {"id": "minecraft:oak_log", "registry": "minecraft:item"},
                {"id": "minecraft:oak_planks", "registry": "minecraft:item"},
                {"id": "minecraft:stick", "registry": "minecraft:item"}
            ],
            "recipes_added": [],
            "recipes_removed": ["minecraft:oak_planks", "minecraft:stick"]
        }))
    );
}

#[test]
fn a_reingest_with_invalid_shapes_is_an_error_and_keeps_the_graph() {
    let mut session = session();

    let error = session
        .reingest("[recipe_to_shape]\ntypes = { \"a:b\" = \"nowhere\" }")
        .expect_err("a missing shape");

    assert_eq!(
        error,
        Error::new(&r#"recipe_to_shape names shape "nowhere", which doesn't exist"#)
    );
    assert_eq!(session.recipe_count(), 2);
}

#[test]
fn an_item_shows_its_tags_and_recipes_and_why_its_required() {
    let mut session = session();
    let before = parsed(session.item_json("minecraft:item", "minecraft:oak_log", 10));
    analyze(&mut session, STICK_RULES);

    let after = parsed(session.item_json("minecraft:item", "minecraft:oak_log", 10));

    assert_eq!(
        before,
        json!({
            "id": "minecraft:oak_log",
            "registry": "minecraft:item",
            "class": "net.minecraft.world.item.BlockItem",
            "tags": ["minecraft:logs"],
            "required": null,
            "live": null,
            "why": [],
            "produced_by": {"total": 0, "shown": []},
            "used_in": {"total": 1, "shown": [recipe_link("minecraft:oak_planks", None)]}
        })
    );
    assert_eq!(after.get("live"), Some(&json!(true)));
    assert_eq!(
        after.get("why"),
        Some(&json!([
            {"via": {
                "recipe": recipe_link("minecraft:oak_planks", Some(true)),
                "output": item_link("minecraft:oak_planks", Some(true))
            }},
            {"via": {
                "recipe": recipe_link("minecraft:stick", Some(true)),
                "output": item_link("minecraft:stick", Some(true))
            }},
            {"required": "rule \"sticks are useful\""}
        ]))
    );
}

#[test]
fn an_unknown_item_or_recipe_is_an_error() {
    let session = session();

    assert_eq!(
        session.item_json("minecraft:fluid", "minecraft:oak_log", 10),
        Err(Error::new(
            &r#"no minecraft:fluid entry "minecraft:oak_log""#
        ))
    );
    assert_eq!(
        session.recipe_json("minecraft:dirt", 10),
        Err(Error::new(&r#"no recipe "minecraft:dirt""#))
    );
}

#[test]
fn a_recipe_shows_its_slots_and_edges() {
    let mut session = session();
    analyze(&mut session, STICK_RULES);

    let recipe = parsed(session.recipe_json("minecraft:oak_planks", 10));

    assert_eq!(
        recipe,
        json!({
            "id": "minecraft:oak_planks",
            "file": "recipes/minecraft/oak_planks.json",
            "recipe_type": "minecraft:crafting_shapeless",
            "eu_per_tick": null,
            "ticks": null,
            "live": true,
            "inputs": [{
                "tag": "minecraft:logs",
                "count": 1,
                "chance": 1.0,
                "members": {"total": 1, "shown": [item_link("minecraft:oak_log", Some(true))]}
            }],
            "outputs": [{
                "item": item_link("minecraft:oak_planks", Some(true)),
                "count": 4,
                "chance": 1.0,
                "edge": "propagate",
                "edge_cause": "no rule touched this"
            }]
        })
    );
}

#[test]
fn a_search_matches_text_selectors_or_both() {
    let session = session();

    let text = parsed(session.search_json("plank", true, true, 10));
    let selector = parsed(session.search_json("{ tag = \"minecraft:logs\" }", true, true, 10));
    let limited = parsed(session.search_json("", true, false, 1));
    let by_class = parsed(session.search_json(
        "{ class = \"net.minecraft.world.item.Item\" }",
        true,
        true,
        10,
    ));

    assert_eq!(
        text,
        json!({
            "item_count": 1,
            "recipe_count": 1,
            "links": {
                "total": 2,
                "shown": [
                    item_link("minecraft:oak_planks", None),
                    recipe_link("minecraft:oak_planks", None)
                ]
            }
        })
    );
    assert_eq!(
        selector,
        json!({
            "item_count": 1,
            "recipe_count": null,
            "links": {"total": 1, "shown": [item_link("minecraft:oak_log", None)]}
        })
    );
    assert_eq!(
        by_class,
        json!({
            "item_count": 1,
            "recipe_count": null,
            "links": {"total": 1, "shown": [item_link("minecraft:stick", None)]}
        })
    );
    assert_eq!(
        limited,
        json!({
            "item_count": 4,
            "recipe_count": 2,
            "links": {"total": 4, "shown": [item_link("minecraft:dirt", None)]}
        })
    );
}

#[test]
fn a_search_that_is_no_selector_for_either_kind_is_an_error() {
    let session = session();

    let error = session
        .search_json("{ colour = \"red\" }", true, true, 10)
        .expect_err("an unknown key");

    assert_eq!(error, Error::new(&"unknown selector key `colour`"));
}
