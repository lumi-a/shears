//! Reading the registries and tag files, and resolving tags to their members.

use core::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::{About, ItemInterner, ParseReport, RawFile, RegistriesAndTags, with_namespace};
use crate::model::ItemIndex;

/// Reads `registries/item.json`, `registries/fluid.json`, and every item and fluid tag file
/// (`tags/minecraft/item/**`, `tags/minecraft/fluid/**`), returning raw members that aren't
/// tag-resolved yet.
///
/// Item and fluid tags share one namespace here, same as `Slot`/`Item` don't otherwise
/// distinguish "an item tag" from "a fluid tag". So when both define a tag, the item tag is
/// kept and the collision reported. A recipe asking for the fluid tag then gets the item
/// tag's members. Keeping them apart needs the shapes to say which slots hold fluids.
///
/// TODO: Should we distinguish the two, for sake of performance?
pub(super) fn read_registries_and_tags(
    files: &[RawFile],
    report: &mut ParseReport,
) -> RegistriesAndTags {
    let mut item_keys = BTreeSet::new();
    let mut fluid_keys = BTreeSet::new();
    let mut item_tags = BTreeMap::new();
    let mut fluid_tags = BTreeMap::new();

    for file in files {
        match file.path.as_str() {
            "registries/item.json" => match parse_registry_keys(&file.bytes) {
                Ok(keys) => item_keys = keys,
                Err(message) => report.fail(About::file(&file.path), message),
            },
            "registries/fluid.json" => match parse_registry_keys(&file.bytes) {
                Ok(keys) => fluid_keys = keys,
                Err(message) => report.fail(About::file(&file.path), message),
            },
            path => {
                if let Some((tag_id, is_fluid)) = tag_id_from_path(path) {
                    match parse_tag_members(&file.bytes) {
                        Ok(members) => {
                            let tags = if is_fluid {
                                &mut fluid_tags
                            } else {
                                &mut item_tags
                            };
                            let _: Option<Vec<String>> = tags.insert(tag_id, members);
                        }
                        Err(message) => report.fail(About::file(&file.path), message),
                    }
                }
            }
        }
    }

    let mut raw_tags = fluid_tags;
    let mut fluid_only: BTreeSet<String> = raw_tags.keys().cloned().collect();
    for (tag_id, members) in item_tags {
        let _: bool = fluid_only.remove(&tag_id);
        if raw_tags.insert(tag_id.clone(), members).is_some() {
            report.fail(
                About::tag(&tag_id),
                "defined as both an item and a fluid tag, only the item tag will be kept",
            );
        }
    }

    RegistriesAndTags {
        item_keys,
        fluid_keys,
        raw_tags,
        fluid_only_tags: fluid_only,
    }
}

/// Parses a registry file (`{"id": "<java class>", ...}`), keeping only the ids.
fn parse_registry_keys(bytes: &[u8]) -> Result<BTreeSet<String>, String> {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(map)) => Ok(map.into_iter().map(|(key, _)| key).collect()),
        Ok(_) => Err("expected a JSON object".to_owned()),
        Err(error) => Err(format!("invalid JSON: {error}")),
    }
}

/// Parses a tag file.
///
/// These are flat arrays of member ids, where a `#`-prefix is another tag. Every id gets
/// [`with_namespace`].
pub(super) fn parse_tag_members(bytes: &[u8]) -> Result<Vec<String>, String> {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Array(entries)) => entries
            .into_iter()
            .map(|entry| match entry {
                Value::String(member) => Ok(member.strip_prefix('#').map_or_else(
                    || with_namespace(&member).into_owned(),
                    |tag| format!("#{}", with_namespace(tag)),
                )),
                Value::Null
                | Value::Bool(_)
                | Value::Number(_)
                | Value::Array(_)
                | Value::Object(_) => Err("tag member is not a string".to_owned()),
            })
            .collect(),
        Ok(_) => Err("expected a JSON array".to_owned()),
        Err(error) => Err(format!("invalid JSON: {error}")),
    }
}

/// Maps a raw file path under `tags/minecraft/item/` or `tags/minecraft/fluid/` to the tag id
/// it defines, and whether it's a fluid tag.
///
/// For instance, maps `tags/minecraft/item/forge/dusts.json` to `("forge:dusts", false)`, and
/// `tags/minecraft/fluid/forge/oxygen.json` to `("forge:oxygen", true)`.
pub(super) fn tag_id_from_path(path: &str) -> Option<(String, bool)> {
    let (rest, is_fluid) = path
        .strip_prefix("tags/minecraft/item/")
        .map(|rest| (rest, false))
        .or_else(|| {
            path.strip_prefix("tags/minecraft/fluid/")
                .map(|rest| (rest, true))
        })?;
    let (namespace, name) = rest.strip_suffix(".json")?.split_once('/')?;
    Some((format!("{namespace}:{name}"), is_fluid))
}

/// Resolves a tag to its recursively-expanded members, as plain ids (not yet interned).
///
/// Memoizes into `resolved`. Also guards against a reference cycle and reports it in `report`.
///
/// A trailing `?` on an entry is Minecraft's own 'optional member' marker. Some mods write
/// `"modid:item?"` or `"#modid:tag?"` for a member that may not exist (e.g. when that mod
/// isn't loaded. This is silently skipped in-game, so we skip it silently too rather than
/// report it.
///
/// TODO: For all these strange suffixes like that, should we not at least also evaluate tags in the future against minecraft's identifier spec, to notice when there are strange ids going on? The spec in Java Edition is, taken from <https://minecraft.wiki/w/Identifier>:
///
/// - The namespace and the path may only contain `[.0-9a-z_-]`.
/// - The path (but not the namespace) may additionally contain a forward slash `/`.
/// - .. is not a valid namespace.
/// - `snake_case` is preferred.
fn resolve_tag(
    id: &str,
    raw: &BTreeMap<String, Vec<String>>,
    registered: &BTreeSet<&str>,
    resolved: &mut BTreeMap<String, BTreeSet<String>>,
    visiting: &mut BTreeSet<String>,
    report: &mut ParseReport,
) -> BTreeSet<String> {
    if let Some(cached) = resolved.get(id) {
        return cached.clone();
    }
    if !visiting.insert(id.to_owned()) {
        report.fail(About::tag(id), "cyclic tag reference");
        return BTreeSet::new();
    }

    let mut members = BTreeSet::new();
    match raw.get(id) {
        Some(raw_members) => {
            for entry in raw_members {
                let (core, optional) = entry
                    .strip_suffix('?')
                    .map_or((entry.as_str(), false), |stripped| (stripped, true));

                if let Some(nested) = core.strip_prefix('#') {
                    if !optional || raw.contains_key(nested) {
                        members.extend(resolve_tag(
                            nested, raw, registered, resolved, visiting, report,
                        ));
                    }
                } else if !optional || registered.contains(core) {
                    let _: bool = members.insert(core.to_owned());
                } else {
                    // Absent, but marked optional, so silently skip.
                }
            }
        }
        None => report.fail(About::tag(id), "referenced tag has no tag file"),
    }

    let _: bool = visiting.remove(id);
    let _: Option<BTreeSet<String>> = resolved.insert(id.to_owned(), members.clone());
    members
}

/// Resolves every tag file found in the export to its members, interning each provisionally
/// (see [`ItemInterner`]).
///
/// Interning tag members here immediately instead of keeping them as plain ids that a recipe
/// would have to intern itself on every reference, is good for performance.
///
/// A required (non-`?`) tag member that isn't a known registered item or fluid is reported in
/// `report` and dropped from the result.
///
/// Tags resolved regardless of whether any recipe currently references it. Unused tags really
/// aren't our business.
pub(super) fn resolve_all_tags(
    raw_tags: &BTreeMap<String, Vec<String>>,
    registered: &BTreeSet<&str>,
    interner: &RefCell<ItemInterner>,
    report: &mut ParseReport,
) -> (Vec<String>, Vec<BTreeSet<ItemIndex>>) {
    let mut resolved = BTreeMap::new();
    let mut tags = Vec::with_capacity(raw_tags.len());
    let mut tag_members = Vec::with_capacity(raw_tags.len());

    for tag_id in raw_tags.keys() {
        let mut visiting = BTreeSet::new();
        let string_members = resolve_tag(
            tag_id,
            raw_tags,
            registered,
            &mut resolved,
            &mut visiting,
            report,
        );
        let members: BTreeSet<ItemIndex> = string_members
            .into_iter()
            .filter_map(|key| {
                if registered.contains(key.as_str()) {
                    Some(interner.borrow_mut().intern(&key))
                } else {
                    report.fail(
                        About::tag(tag_id),
                        format!("tag member {key:?} is not a known item"),
                    );
                    None
                }
            })
            .collect();
        tags.push(tag_id.clone());
        tag_members.push(members);
    }

    (tags, tag_members)
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};

    use super::{
        parse_tag_members, read_registries_and_tags, resolve_all_tags, tag_id_from_path,
    };
    use crate::ingest::{About, ItemInterner, ParseReport, RawFile};

    #[test]
    fn tag_id_from_path_accepts_both_item_and_fluid_tags() {
        assert_eq!(
            tag_id_from_path("tags/minecraft/item/forge/dusts.json"),
            Some(("forge:dusts".to_owned(), false))
        );
        assert_eq!(
            tag_id_from_path("tags/minecraft/fluid/forge/oxygen.json"),
            Some(("forge:oxygen".to_owned(), true))
        );
        assert_eq!(tag_id_from_path("recipes/minecraft/stick.json"), None);
    }

    /// Monifactory's `forge:silicon` is both, with different members.
    #[test]
    fn an_item_tag_wins_over_a_fluid_tag_of_the_same_name_and_is_reported() {
        let file = |path: &str, bytes: &[u8]| RawFile {
            path: path.to_owned(),
            bytes: bytes.to_vec(),
        };
        // The fluid tag comes last, so the order of the files doesn't decide.
        let files = [
            file(
                "tags/minecraft/item/forge/silicon.json",
                br#"["ae2:silicon"]"#,
            ),
            file(
                "tags/minecraft/fluid/forge/silicon.json",
                br#"["gtceu:silicon"]"#,
            ),
            file(
                "tags/minecraft/fluid/forge/water.json",
                br#"["minecraft:water"]"#,
            ),
        ];
        let mut report = ParseReport::default();

        let read = read_registries_and_tags(&files, &mut report);

        assert_eq!(
            read.raw_tags,
            BTreeMap::from([
                ("forge:silicon".to_owned(), vec!["ae2:silicon".to_owned()]),
                ("forge:water".to_owned(), vec!["minecraft:water".to_owned()]),
            ])
        );
        assert_eq!(
            read.fluid_only_tags,
            BTreeSet::from(["forge:water".to_owned()])
        );
        let diagnostics: Vec<(&About, &str)> = report
            .diagnostics
            .iter()
            .map(|diagnostic| (&diagnostic.about, diagnostic.message.as_str()))
            .collect();
        assert_eq!(
            diagnostics,
            [(
                &About::tag("forge:silicon"),
                "defined as both an item and a fluid tag, only the item tag will be kept"
            )]
        );
    }

    #[test]
    fn an_absent_optional_plain_member_is_skipped_without_a_diagnostic() {
        let raw_tags =
            BTreeMap::from([("forge:milk".to_owned(), vec!["minecraft:milk?".to_owned()])]);
        let registered: BTreeSet<&str> = BTreeSet::new();
        let interner = RefCell::new(ItemInterner::default());
        let mut report = ParseReport::default();

        let (tags, tag_members) =
            resolve_all_tags(&raw_tags, &registered, &interner, &mut report);

        assert_eq!(tags, vec!["forge:milk".to_owned()]);
        assert!(tag_members.first().expect("one tag").is_empty());
        assert!(
            report.diagnostics.is_empty(),
            "an absent optional member shouldn't be reported: {:?}",
            report.diagnostics
        );
    }

    #[test]
    fn an_absent_required_plain_member_is_still_reported() {
        let raw_tags = BTreeMap::from([(
            "forge:dusts".to_owned(),
            vec!["minecraft:made_up_dust".to_owned()],
        )]);
        let registered: BTreeSet<&str> = BTreeSet::new();
        let interner = RefCell::new(ItemInterner::default());
        let mut report = ParseReport::default();

        let (_tags, tag_members) =
            resolve_all_tags(&raw_tags, &registered, &interner, &mut report);

        assert_eq!(report.diagnostics.len(), 1);
        let diagnostic = report.diagnostics.first().expect("one diagnostic");
        assert_eq!(
            diagnostic.about,
            About::Tag {
                id: "forge:dusts".to_owned()
            }
        );
        assert!(
            tag_members.first().expect("one tag").is_empty(),
            "the unresolved required member is dropped from the tag's members"
        );
    }

    #[test]
    fn an_absent_optional_nested_tag_is_skipped_without_a_diagnostic() {
        let raw_tags = BTreeMap::from([(
            "forge:fuel".to_owned(),
            vec!["#forge:biodiesel?".to_owned()],
        )]);
        let registered: BTreeSet<&str> = BTreeSet::new();
        let interner = RefCell::new(ItemInterner::default());
        let mut report = ParseReport::default();

        let (_tags, tag_members) =
            resolve_all_tags(&raw_tags, &registered, &interner, &mut report);

        assert!(tag_members.first().expect("one tag").is_empty());
        assert!(
            report.diagnostics.is_empty(),
            "an absent optional nested tag shouldn't be reported: {:?}",
            report.diagnostics
        );
    }

    #[test]
    fn tag_members_without_a_namespace_get_minecraft() {
        let members = parse_tag_members(br##"["dirt", "#logs", "chipped:dirt", "#c:dirts"]"##)
            .expect("a valid tag file");

        assert_eq!(
            members,
            [
                "minecraft:dirt",
                "#minecraft:logs",
                "chipped:dirt",
                "#c:dirts"
            ]
        );
    }
}
