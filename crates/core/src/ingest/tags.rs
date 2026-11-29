//! Reading the registries and tag files, and resolving tags to their members.

use core::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::{
    registry_indices, with_namespace, About, ItemInterner, ParseReport, RawFile,
    RegistryContents,
};
use crate::model::{ItemIndex, Tag};

/// The path of `registry`'s file in the export, e.g. `registries/fluid.json` for
/// `minecraft:fluid` and `registries/gas.json` for `mekanism:gas`.
///
/// The export leaves the registry's namespace out of the path.
fn registry_file(registry: &str) -> String {
    let path = registry.split_once(':').map_or(registry, |(_, path)| path);
    format!("registries/{path}.json")
}

/// The folder of `registry`'s tag files in the export, e.g. `tags/minecraft/fluid/` for
/// `minecraft:fluid` and `tags/mekanism/gas/` for `mekanism:gas`.
fn tag_folder(registry: &str) -> String {
    let (namespace, path) = registry.split_once(':').unwrap_or(("minecraft", registry));
    format!("tags/{namespace}/{path}/")
}

/// Reads the file and every tag file of each of `registries` (full names, e.g.
/// `minecraft:fluid`), returning each one's ids and raw tag members, which aren't
/// tag-resolved yet, in the same order.
///
/// A registry without a file in the export is reported. One tag file belongs to the registry
/// whose tag folder is the longest that it's in.
pub(super) fn read_registries_and_tags(
    files: &[RawFile],
    registries: &[String],
    report: &mut ParseReport,
) -> Vec<RegistryContents> {
    let mut contents: Vec<RegistryContents> = registries
        .iter()
        .map(|_| RegistryContents::default())
        .collect();
    let registry_files: Vec<String> =
        registries.iter().map(|name| registry_file(name)).collect();
    let tag_folders: Vec<String> = registries.iter().map(|name| tag_folder(name)).collect();
    let mut found = vec![false; registries.len()];

    for file in files {
        let path = file.path.as_str();
        let mut is_registry_file = false;
        for (((registry_path, registry), seen), name) in registry_files
            .iter()
            .zip(&mut contents)
            .zip(&mut found)
            .zip(registries)
        {
            if path == registry_path {
                is_registry_file = true;
                *seen = true;
                match parse_registry(&file.bytes) {
                    Ok(entries) => {
                        for (id, _) in entries.iter().filter(|(_, class)| class.is_none()) {
                            report.fail(
                                About::item(name.as_str(), id),
                                "registered as something other than a Java class name",
                            );
                        }
                        registry.entries = entries;
                    }
                    Err(message) => report.fail(About::file(path), message),
                }
            }
        }
        if is_registry_file {
            continue;
        }

        let longest = tag_folders
            .iter()
            .enumerate()
            .filter(|(_, folder)| path.starts_with(folder.as_str()))
            .max_by_key(|(_, folder)| folder.len());
        let Some((position, folder)) = longest else {
            continue;
        };
        let Some(tag_id) = tag_id_from_path(path, folder) else {
            continue;
        };
        match parse_tag_members(&file.bytes) {
            Ok(members) => {
                if let Some(registry) = contents.get_mut(position) {
                    let _: Option<Vec<String>> = registry.raw_tags.insert(tag_id, members);
                }
            }
            Err(message) => report.fail(About::file(path), message),
        }
    }

    for ((name, registry_path), seen) in registries.iter().zip(&registry_files).zip(found) {
        if !seen {
            report.fail(
                About::file(registry_path),
                format!("no such file, but parsing.shears.toml uses the registry {name}"),
            );
        }
    }
    contents
}

/// Parses a registry file (`{"id": "<java class>", ...}`) into every id and its class, or
/// `None` for an id whose value isn't a string.
fn parse_registry(bytes: &[u8]) -> Result<BTreeMap<String, Option<String>>, String> {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(map)) => Ok(map
            .into_iter()
            .map(|(id, value)| match value {
                Value::String(class) => (id, Some(class)),
                Value::Null
                | Value::Bool(_)
                | Value::Number(_)
                | Value::Array(_)
                | Value::Object(_) => (id, None),
            })
            .collect()),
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

/// Maps the path of a tag file in `folder` (see [`tag_folder`]) to the tag id it defines.
///
/// For instance, maps `tags/minecraft/item/forge/dusts.json` in `tags/minecraft/item/` to
/// `forge:dusts`.
pub(super) fn tag_id_from_path(path: &str, folder: &str) -> Option<String> {
    let rest = path.strip_prefix(folder)?.strip_suffix(".json")?;
    let (namespace, name) = rest.split_once('/')?;
    Some(format!("{namespace}:{name}"))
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
    registry: &str,
    contents: &RegistryContents,
    resolved: &mut BTreeMap<String, BTreeSet<String>>,
    visiting: &mut BTreeSet<String>,
    report: &mut ParseReport,
) -> BTreeSet<String> {
    if let Some(cached) = resolved.get(id) {
        return cached.clone();
    }
    if !visiting.insert(id.to_owned()) {
        report.fail(About::tag(registry, id), "cyclic tag reference");
        return BTreeSet::new();
    }

    let mut members = BTreeSet::new();
    match contents.raw_tags.get(id) {
        Some(raw_members) => {
            for entry in raw_members {
                let (core, optional) = entry
                    .strip_suffix('?')
                    .map_or((entry.as_str(), false), |stripped| (stripped, true));

                if let Some(nested) = core.strip_prefix('#') {
                    if !optional || contents.raw_tags.contains_key(nested) {
                        members.extend(resolve_tag(
                            nested, registry, contents, resolved, visiting, report,
                        ));
                    }
                } else if !optional || contents.entries.contains_key(core) {
                    let _: bool = members.insert(core.to_owned());
                } else {
                    // Absent, but marked optional, so silently skip.
                }
            }
        }
        None => report.fail(About::tag(registry, id), "referenced tag has no tag file"),
    }

    let _: bool = visiting.remove(id);
    let _: Option<BTreeSet<String>> = resolved.insert(id.to_owned(), members.clone());
    members
}

/// Resolves every tag file found in the export to its members, within the tag's own registry,
/// interning each provisionally (see [`ItemInterner`]).
///
/// `contents` is every registry's, in the order of `registries` (their full names).
///
/// Interning tag members here immediately instead of keeping them as plain ids that a recipe
/// would have to intern itself on every reference, is good for performance.
///
/// A required (non-`?`) tag member that isn't registered in the tag's registry is reported in
/// `report` and dropped from the result.
///
/// Tags resolved regardless of whether any recipe currently references it. Unused tags really
/// aren't our business.
pub(super) fn resolve_all_tags(
    contents: &[RegistryContents],
    registries: &[String],
    interner: &RefCell<ItemInterner>,
    report: &mut ParseReport,
) -> (Vec<Tag>, Vec<BTreeSet<ItemIndex>>) {
    let mut tags = Vec::new();
    let mut tag_members = Vec::new();

    for ((registry, name), registry_contents) in
        registry_indices().zip(registries).zip(contents)
    {
        let mut resolved = BTreeMap::new();
        for tag_id in registry_contents.raw_tags.keys() {
            let mut visiting = BTreeSet::new();
            let string_members = resolve_tag(
                tag_id,
                name,
                registry_contents,
                &mut resolved,
                &mut visiting,
                report,
            );
            let members: BTreeSet<ItemIndex> = string_members
                .into_iter()
                .filter_map(|key| {
                    if registry_contents.entries.contains_key(&key) {
                        Some(interner.borrow_mut().intern(registry, &key))
                    } else {
                        report.fail(
                            About::tag(name, tag_id),
                            format!("tag member {key:?} isn't registered"),
                        );
                        None
                    }
                })
                .collect();
            tags.push(Tag::new(tag_id.clone(), registry));
            tag_members.push(members);
        }
    }

    (tags, tag_members)
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;
    use std::collections::BTreeMap;

    use super::{
        parse_tag_members, read_registries_and_tags, registry_file, resolve_all_tags,
        tag_folder, tag_id_from_path,
    };
    use crate::ingest::{
        diagnostics_of, raw_file, About, ItemInterner, ParseReport, RegistryContents,
    };
    use crate::model::{RegistryIndex, Tag};

    /// The registries the next tests resolve tags in.
    fn item_registry() -> Vec<String> {
        vec!["minecraft:item".to_owned()]
    }

    /// The only registry, `minecraft:item`, with `raw_tags` and nothing registered.
    fn unregistered(raw_tags: BTreeMap<String, Vec<String>>) -> Vec<RegistryContents> {
        vec![RegistryContents {
            entries: BTreeMap::new(),
            raw_tags,
        }]
    }

    #[test]
    fn a_registry_file_leaves_the_namespace_out_and_its_tag_folder_keeps_it() {
        assert_eq!(registry_file("minecraft:fluid"), "registries/fluid.json");
        assert_eq!(registry_file("mekanism:gas"), "registries/gas.json");
        assert_eq!(tag_folder("minecraft:fluid"), "tags/minecraft/fluid/");
        assert_eq!(tag_folder("mekanism:gas"), "tags/mekanism/gas/");
    }

    #[test]
    fn tag_id_from_path_reads_the_id_after_the_folder() {
        assert_eq!(
            tag_id_from_path(
                "tags/minecraft/item/forge/dusts.json",
                "tags/minecraft/item/"
            ),
            Some("forge:dusts".to_owned())
        );
        assert_eq!(
            tag_id_from_path(
                "tags/mekanism/gas/mekanism/water_vapor.json",
                "tags/mekanism/gas/"
            ),
            Some("mekanism:water_vapor".to_owned())
        );
        assert_eq!(
            tag_id_from_path("recipes/minecraft/stick.json", "tags/minecraft/item/"),
            None
        );
    }

    /// Monifactory's `forge:silicon` is both, with different members.
    #[test]
    fn an_item_tag_and_a_fluid_tag_of_the_same_name_stay_apart() {
        let files = [
            raw_file("registries/item.json", br#"{"ae2:silicon": "c"}"#),
            raw_file("registries/fluid.json", br#"{"gtceu:silicon": "c"}"#),
            raw_file(
                "tags/minecraft/item/forge/silicon.json",
                br#"["ae2:silicon"]"#,
            ),
            raw_file(
                "tags/minecraft/fluid/forge/silicon.json",
                br#"["gtceu:silicon"]"#,
            ),
        ];
        let registries = vec!["minecraft:fluid".to_owned(), "minecraft:item".to_owned()];
        let mut report = ParseReport::default();

        let contents = read_registries_and_tags(&files, &registries, &mut report);

        let raw_tags: Vec<&BTreeMap<String, Vec<String>>> =
            contents.iter().map(|registry| &registry.raw_tags).collect();
        assert_eq!(
            raw_tags,
            [
                &BTreeMap::from([(
                    "forge:silicon".to_owned(),
                    vec!["gtceu:silicon".to_owned()]
                )]),
                &BTreeMap::from([(
                    "forge:silicon".to_owned(),
                    vec!["ae2:silicon".to_owned()]
                )]),
            ]
        );
        assert!(
            report.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            report.diagnostics
        );
    }

    #[test]
    fn a_modded_registry_reads_its_file_and_tags() {
        let files = [
            raw_file("registries/gas.json", br#"{"mekanism:water_vapor": "c"}"#),
            raw_file(
                "tags/mekanism/gas/mekanism/water_vapor.json",
                br#"["mekanism:water_vapor"]"#,
            ),
            // Another registry's tag of the same name.
            raw_file("tags/minecraft/item/mekanism/water_vapor.json", b"[]"),
        ];
        let mut report = ParseReport::default();

        let contents =
            read_registries_and_tags(&files, &["mekanism:gas".to_owned()], &mut report);

        let gas = contents.first().expect("one registry");
        assert_eq!(
            gas.entries.keys().collect::<Vec<_>>(),
            ["mekanism:water_vapor"]
        );
        assert_eq!(
            gas.raw_tags,
            BTreeMap::from([(
                "mekanism:water_vapor".to_owned(),
                vec!["mekanism:water_vapor".to_owned()]
            )])
        );
        assert!(report.diagnostics.is_empty());
    }

    #[test]
    fn a_registry_without_a_file_is_reported() {
        let mut report = ParseReport::default();

        let _contents =
            read_registries_and_tags(&[], &["mekanism:gas".to_owned()], &mut report);

        assert_eq!(
            diagnostics_of(&report),
            [(
                &About::file("registries/gas.json"),
                "no such file, but parsing.shears.toml uses the registry mekanism:gas"
            )]
        );
    }

    #[test]
    fn a_tag_member_is_interned_in_the_tags_registry() {
        let registries = vec!["minecraft:fluid".to_owned(), "minecraft:item".to_owned()];
        let contents = vec![
            RegistryContents {
                entries: BTreeMap::from([("gtceu:silicon".to_owned(), None)]),
                raw_tags: BTreeMap::from([(
                    "forge:silicon".to_owned(),
                    vec!["gtceu:silicon".to_owned()],
                )]),
            },
            RegistryContents {
                entries: BTreeMap::from([("gtceu:silicon".to_owned(), None)]),
                raw_tags: BTreeMap::new(),
            },
        ];
        let interner = RefCell::new(ItemInterner::new(2));
        let mut report = ParseReport::default();

        let (tags, tag_members) =
            resolve_all_tags(&contents, &registries, &interner, &mut report);

        let tag = tags.first().expect("one tag");
        let fluid_registry = RegistryIndex::new(0);
        assert_eq!(
            (tag.id(), tag.registry()),
            ("forge:silicon", fluid_registry)
        );
        let fluid = interner
            .borrow_mut()
            .intern(fluid_registry, "gtceu:silicon");
        let item = interner
            .borrow_mut()
            .intern(RegistryIndex::new(1), "gtceu:silicon");
        let members = tag_members.first().expect("one tag");
        assert!(members.contains(&fluid));
        assert!(!members.contains(&item));
    }

    #[test]
    fn an_absent_optional_plain_member_is_skipped_without_a_diagnostic() {
        let contents = unregistered(BTreeMap::from([(
            "forge:milk".to_owned(),
            vec!["minecraft:milk?".to_owned()],
        )]));
        let interner = RefCell::new(ItemInterner::new(1));
        let mut report = ParseReport::default();

        let (tags, tag_members) =
            resolve_all_tags(&contents, &item_registry(), &interner, &mut report);

        let ids: Vec<&str> = tags.iter().map(Tag::id).collect();
        assert_eq!(ids, ["forge:milk"]);
        assert!(tag_members.first().expect("one tag").is_empty());
        assert!(
            report.diagnostics.is_empty(),
            "an absent optional member shouldn't be reported: {:?}",
            report.diagnostics
        );
    }

    #[test]
    fn an_absent_required_plain_member_is_still_reported() {
        let contents = unregistered(BTreeMap::from([(
            "forge:dusts".to_owned(),
            vec!["minecraft:made_up_dust".to_owned()],
        )]));
        let interner = RefCell::new(ItemInterner::new(1));
        let mut report = ParseReport::default();

        let (_tags, tag_members) =
            resolve_all_tags(&contents, &item_registry(), &interner, &mut report);

        assert_eq!(report.diagnostics.len(), 1);
        let diagnostic = report.diagnostics.first().expect("one diagnostic");
        assert_eq!(
            diagnostic.about,
            About::tag("minecraft:item", "forge:dusts")
        );
        assert!(
            tag_members.first().expect("one tag").is_empty(),
            "the unresolved required member is dropped from the tag's members"
        );
    }

    #[test]
    fn an_absent_optional_nested_tag_is_skipped_without_a_diagnostic() {
        let contents = unregistered(BTreeMap::from([(
            "forge:fuel".to_owned(),
            vec!["#forge:biodiesel?".to_owned()],
        )]));
        let interner = RefCell::new(ItemInterner::new(1));
        let mut report = ParseReport::default();

        let (_tags, tag_members) =
            resolve_all_tags(&contents, &item_registry(), &interner, &mut report);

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
