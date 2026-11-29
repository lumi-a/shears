//! Turns a `/kubejs export` into a `model::Graph`.
//!
//! Problems turn into `Diagnostic`s in the returned `ParseReport`.
//!
//! An item is an entry of one registry, and is told apart from others by its registry and its
//! id together. The registries are `minecraft:item`, which the built-in vanilla adapters read,
//! and every one parsing.shears.toml's members name, e.g. `minecraft:fluid` or `mekanism:gas`.
//!
//! No item's index is final until every recipe file has been seen. Everything passes through
//! `ItemInterner` during a single pass over the recipe files. Each registry's file (e.g.
//! `registries/fluid.json`) and tag files are still read first, but only to get the plain sets
//! of known ids as strings. Once every recipe has been seen, `ItemInterner::finish` merges
//! every referenced id with every registered one, sorts the result, and hands back a table to
//! remap every provisional index to its final one.
//!
//! This also means no id's reference can ever fail to resolve during parsing. A typo'd item id
//! gets interned exactly like a real one and is reported afterwards once the full registry
//! is available to check against.

pub mod find_root_directory;
mod ingredient;
mod interner;
mod path;
#[cfg(test)]
mod proptests;
mod recipes;
pub mod shapes;
mod tags;
mod vanilla;

use core::cell::RefCell;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use self::interner::{remap_index, remap_item_indices, resolve_referenced, ItemInterner};
use self::recipes::parse_recipes;
use self::shapes::ShapesError;
use self::tags::{read_registries_and_tags, resolve_all_tags};
use crate::model::{
    ClassIndex, Graph, Item, ItemIndex, Output, Recipe, RecipeTypeIndex, RegistryIndex, Slot,
    Tag, TagIndex,
};

/// The registry the built-in vanilla adapters read, so every graph has it.
const ITEM_REGISTRY: &str = "minecraft:item";

/// This crate's reference recipe-shape config, as plain TOML text.
///
/// Only really useful for tests, not included by default.
pub const DEFAULT_PARSING_TOML: &str = include_str!("ingest/parsing.shears.toml");

/// One file from the `/kubejs export`.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub struct RawFile {
    /// Path relative to the export root, separated by `/`, e.g.
    /// `recipes/minecraft/acacia_planks.json`.
    pub path: String,
    /// The file's raw bytes.
    pub bytes: Vec<u8>,
}

/// What a [`Diagnostic`] is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum About {
    /// A file of the export, e.g. a recipe that didn't parse.
    File {
        /// Its path. See in [`RawFile::path`].
        path: String,
    },
    /// A tag of one registry.
    Tag {
        /// The registry's full name, e.g. `minecraft:fluid`.
        registry: String,
        /// The tag's id.
        id: String,
    },
    /// An entry of one registry, e.g. an item or fluid.
    Item {
        /// The registry's full name, e.g. `minecraft:fluid`.
        registry: String,
        /// Its id.
        id: String,
    },
}

impl About {
    /// The file at `path`.
    fn file(path: impl Into<String>) -> Self {
        Self::File { path: path.into() }
    }

    /// `registry`'s tag `id`.
    fn tag(registry: impl Into<String>, id: impl Into<String>) -> Self {
        Self::Tag {
            registry: registry.into(),
            id: id.into(),
        }
    }

    /// `registry`'s entry `id`.
    fn item(registry: impl Into<String>, id: impl Into<String>) -> Self {
        Self::Item {
            registry: registry.into(),
            id: id.into(),
        }
    }
}

/// A problem noticed while ingesting.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Diagnostic {
    /// What this concerns.
    pub about: About,
    /// What went wrong.
    pub message: String,
}

/// Summary of what ingest did.
#[derive(Debug, Default, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ParseReport {
    /// One diagnostic per problem.
    pub diagnostics: Vec<Diagnostic>,
    /// Number of recipe files seen, by their declared `type`.
    pub recipe_type_counts: BTreeMap<String, u32>,
    /// Number of registered entries of every registry, by their Java class.
    pub class_counts: BTreeMap<String, u32>,
    /// Every registered entry that no recipe or tag ever references, sorted by registry and
    /// then id.
    pub registered_but_unreferenced: Vec<Entry>,
}

/// An entry of one registry, by the registry's full name and its own id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Entry {
    /// The registry's full name, e.g. `minecraft:fluid`.
    pub registry: String,
    /// Its id.
    pub id: String,
}

/// One registry's entries and tags, as read from the export.
#[derive(Debug, Default)]
struct RegistryContents {
    /// Every id in the registry's file, to its Java class. `None` if the file's value for it
    /// isn't a string, which has been reported.
    entries: BTreeMap<String, Option<String>>,
    /// Every one of its tags' raw members, not tag-resolved yet.
    raw_tags: BTreeMap<String, Vec<String>>,
}

impl ParseReport {
    /// Records one problem.
    fn fail(&mut self, about: About, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            about,
            message: message.into(),
        });
    }
}

/// A single concrete alternative in an ingredient's OR-list, of one registry.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Leaf {
    /// The registry of the entry, or of the tag.
    registry: RegistryIndex,
    /// The entry, or the tag of entries.
    kind: LeafKind,
}

/// What a [`Leaf`] stands for: either singleton, or tag-set.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LeafKind {
    /// A single entry, by id.
    Item(String),
    /// Every entry of a tag, by the tag's id.
    Tag(String),
}

/// A recipe, as read from its JSON, already resolved to provisional ids.
///
/// The type is still a bare string, since the full set of types isn't known until every recipe
/// file has been seen.
#[derive(Debug)]
struct RecipeDraft {
    /// The recipe id, taken from its file path.
    id: String,
    /// Input slots, already tag-expanded (if it's a tag).
    inputs: Vec<Slot>,
    /// Outputs, already interned and resolved.
    outputs: Vec<Output>,
    /// EU/t (energy units per tick) for recipes that have any.
    eu_t: Option<i64>,
    /// Duration in ticks, for recipes that have any.
    ticks: Option<u32>,
}

/// The lookups used while parsing the recipe files.
struct Resolver<'a> {
    /// Every registry's full name, as in [`Graph::registries`].
    registries: &'a [String],
    /// Every registry's full name to its index into `registries`.
    registry_index: &'a BTreeMap<String, RegistryIndex>,
    /// The index of [`ITEM_REGISTRY`], which the built-in vanilla adapters read.
    item_registry: RegistryIndex,
    /// For each registry, its tags' ids to their index into [`Graph::tags`].
    tag_index: &'a [BTreeMap<String, TagIndex>],
    /// Resolved, transitively-expanded members for every tag, by its index into
    /// [`Graph::tags`], already interned (provisionally, same as every other [`ItemIndex`]
    /// here, not final until [`ItemInterner::finish`]).
    tag_members: &'a [BTreeSet<ItemIndex>],
    /// Every id seen so far, interned as it's first referenced. See [`ItemInterner`].
    interner: &'a RefCell<ItemInterner>,
    /// Ids directly named by some recipe's input leaf or output, as opposed to tag's members.
    /// See `used_tags` for that instead.
    direct_refs: &'a RefCell<BTreeSet<ItemIndex>>,
    /// Index into [`Graph::tags`], for each tag used by some recipe's input leaf.
    used_tags: &'a RefCell<BTreeSet<TagIndex>>,
}

impl Resolver<'_> {
    /// The index of the registry with this full name.
    ///
    /// # Errors
    ///
    /// If there's no such registry. Can't happen for a registry a shape names, since the
    /// registries are made from those.
    fn registry(&self, name: &str) -> Result<RegistryIndex, String> {
        self.registry_index
            .get(name)
            .copied()
            .ok_or_else(|| format!("unknown registry {name:?}"))
    }

    /// The full name of the registry at `registry`.
    fn registry_name(&self, registry: RegistryIndex) -> &str {
        registry_name(self.registries, registry)
    }

    /// The index into [`Graph::tags`] of `registry`'s tag `id`, if it has one.
    fn tag_position(&self, registry: RegistryIndex, id: &str) -> Option<TagIndex> {
        self.tag_index.get(registry.index())?.get(id).copied()
    }
}

/// Every registry index from the first one up, to pair with a list of registries.
fn registry_indices() -> impl Iterator<Item = RegistryIndex> {
    (0..).map(RegistryIndex::from_position)
}

/// The full name of the registry at `registry` in `registries`. A placeholder if it's out of
/// bounds, which it isn't for an index made from that same list.
fn registry_name(registries: &[String], registry: RegistryIndex) -> &str {
    registries
        .get(registry.index())
        .map_or("<unknown registry>", String::as_str)
}

/// A file of an export, for tests.
#[cfg(test)]
fn raw_file(path: &str, bytes: &[u8]) -> RawFile {
    RawFile {
        path: path.to_owned(),
        bytes: bytes.to_vec(),
    }
}

/// Every diagnostic in `report` as what it's about and its message, for tests to compare.
#[cfg(test)]
fn diagnostics_of(report: &ParseReport) -> Vec<(&About, &str)> {
    report
        .diagnostics
        .iter()
        .map(|diagnostic| (&diagnostic.about, diagnostic.message.as_str()))
        .collect()
}

/// Interns every item/fluid id referenced while parsing a recipe (directly, or via a tag's
/// expanded members).
///
/// `id` with Minecraft's default namespace `minecraft:` in front, if it has no namespace.
///
/// Minecraft reads an id without a `:` as a `minecraft:` id, and some recipes rely on that,
/// e.g. `chipped_express`'s stonecutting recipes with `"result": "dirt"`. Only the part before
/// a synthetic id's `{` counts, since an NBT suffix like `{configuration:1}` has `:`s of its
/// own. Ids that already have a namespace are returned as they are, so this can be applied
/// twice.
fn with_namespace(id: &str) -> Cow<'_, str> {
    let base = id.split('{').next().unwrap_or(id);
    if base.contains(':') {
        Cow::Borrowed(id)
    } else {
        Cow::Owned(format!("minecraft:{id}"))
    }
}

/// Turns a raw export into a normalized graph and a parse report.
///
/// Vanilla recipe types only, for now; everything else becomes an "unhandled recipe type"
/// diagnostic rather than being silently dropped (unless `parsing_toml` describes a shape for
/// it instead).
///
/// # Errors
///
/// If `parsing_toml` itself fails to parse.
///
/// # Panics
///
/// Only if a single export has more than [`u32::MAX`] items, tags or recipe types, which isn't
/// a real export this tool will ever see.
#[expect(
    clippy::missing_inline_in_public_items,
    reason = "top-level large function, usually has little reason to be inlined."
)]
pub fn ingest(
    files: &[RawFile],
    parsing_toml: &str,
) -> Result<(Graph, ParseReport), ShapesError> {
    let shapes = shapes::Shapes::parse(parsing_toml)?;
    let mut report = ParseReport::default();

    let registries: Vec<String> = shapes
        .registries()
        .into_iter()
        .chain([ITEM_REGISTRY])
        .map(str::to_owned)
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect();
    let registry_index: BTreeMap<String, RegistryIndex> =
        registries.iter().cloned().zip(registry_indices()).collect();
    let item_registry = registry_index
        .get(ITEM_REGISTRY)
        .copied()
        .expect("ITEM_REGISTRY was added to the registries just above");
    let contents = read_registries_and_tags(files, &registries, &mut report);

    // The interner is created before tags are resolved.
    // A tag's members are interned once here, instead of keeping it as tags and letting
    // recipes handle it. Tags are shared across recipes often, so this is more efficient.
    let interner_cell = RefCell::new(ItemInterner::new(registries.len()));
    let (tags, provisional_tag_members) =
        resolve_all_tags(&contents, &registries, &interner_cell, &mut report);
    let tag_index = tag_index_by_registry(&tags, registries.len());

    let direct_refs_cell: RefCell<BTreeSet<ItemIndex>> = RefCell::new(BTreeSet::new());
    let used_tags_cell: RefCell<BTreeSet<TagIndex>> = RefCell::new(BTreeSet::new());
    let resolver = Resolver {
        registries: &registries,
        registry_index: &registry_index,
        item_registry,
        tag_index: &tag_index,
        tag_members: &provisional_tag_members,
        interner: &interner_cell,
        direct_refs: &direct_refs_cell,
        used_tags: &used_tags_cell,
    };
    let mut recipe_drafts = parse_recipes(files, &resolver, &shapes, &mut report);
    recipe_drafts.sort_unstable_by(|(_, a), (_, b)| a.id.cmp(&b.id));

    let interner = interner_cell.into_inner();
    let referenced = resolve_referenced(
        &interner,
        &direct_refs_cell.into_inner(),
        used_tags_cell.into_inner(),
        &provisional_tag_members,
    );

    let registered = contents
        .iter()
        .zip(registry_indices())
        .flat_map(|(registry, index)| {
            registry.entries.keys().map(move |key| (key.clone(), index))
        });
    let (sorted_keys, remap) = interner.finish(registered);
    remap_item_indices(&mut recipe_drafts, &remap);

    let tag_members: Vec<BTreeSet<ItemIndex>> = provisional_tag_members
        .iter()
        .map(|members| {
            members
                .iter()
                .copied()
                .map(|id| remap_index(id, &remap))
                .collect()
        })
        .collect();

    let (items, classes) = build_items(
        &sorted_keys,
        &contents,
        &registries,
        &referenced,
        &tag_members,
        &mut report,
    );
    let (recipes, rtypes) = build_recipes(recipe_drafts, &report.recipe_type_counts);

    Ok((
        Graph::new(3, registries, items, recipes, tags, rtypes, classes),
        report,
    ))
}

/// Interns every draft's recipe type and turns the drafts into [`Recipe`]s, returning those
/// and the sorted recipe type names they index into.
///
/// # Panics
///
/// If a draft's type isn't in `recipe_type_counts`, or there are more than [`u32::MAX`]
/// recipe types.
fn build_recipes(
    recipe_drafts: Vec<(String, RecipeDraft)>,
    recipe_type_counts: &BTreeMap<String, u32>,
) -> (Vec<Recipe>, Vec<String>) {
    let mut rtypes: Vec<String> = recipe_type_counts.keys().cloned().collect();
    rtypes.sort_unstable();
    let rtype_index: BTreeMap<String, RecipeTypeIndex> = rtypes
        .iter()
        .enumerate()
        .map(|(index, name)| (name.clone(), RecipeTypeIndex::from_position(index)))
        .collect();

    let recipes = recipe_drafts
        .into_iter()
        .map(|(rtype, draft)| {
            let rtype_id = rtype_index
                .get(rtype.as_str())
                .copied()
                .expect("rtype was interned above");
            Recipe::new(
                draft.id,
                rtype_id,
                draft.inputs,
                draft.outputs,
                draft.eu_t,
                draft.ticks,
            )
        })
        .collect();
    (recipes, rtypes)
}

/// For each of `registry_count` registries, its tags' ids to their index into `tags`.
///
/// # Panics
///
/// If there are more than [`u32::MAX`] tags.
fn tag_index_by_registry(
    tags: &[Tag],
    registry_count: usize,
) -> Vec<BTreeMap<String, TagIndex>> {
    let mut by_registry = vec![BTreeMap::new(); registry_count];
    for (position, tag) in tags.iter().enumerate() {
        if let Some(registry) = by_registry.get_mut(tag.registry().index()) {
            let _: Option<TagIndex> =
                registry.insert(tag.id().to_owned(), TagIndex::from_position(position));
        }
    }
    by_registry
}

/// Maps a raw file path under `recipes/` to the recipe id it defines.
///
/// For instance, maps `recipes/minecraft/acacia_planks.json` to `minecraft:acacia_planks`.
fn recipe_id_from_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix("recipes/")?.strip_suffix(".json")?;
    let (namespace, name) = rest.split_once('/')?;
    Some(format!("{namespace}:{name}"))
}

/// The path of the file that defines the recipe `id`.
///
/// `None` for an id without a namespace, which no recipe should have?
///
/// # Examples
///
/// ```
/// use shears_core::ingest::recipe_path;
///
/// assert_eq!(
///     recipe_path("minecraft:acacia_planks").as_deref(),
///     Some("recipes/minecraft/acacia_planks.json")
/// );
/// assert_eq!(
///     recipe_path("gtceu:extruder/extrude_iron_to_rod").as_deref(),
///     Some("recipes/gtceu/extruder/extrude_iron_to_rod.json")
/// );
/// assert_eq!(recipe_path("acacia_planks"), None);
/// ```
#[inline]
#[must_use]
pub fn recipe_path(id: &str) -> Option<String> {
    let (namespace, name) = id.split_once(':')?;
    Some(format!("recipes/{namespace}/{name}.json"))
}

/// Builds the final `Item` list, in `sorted_keys`' order, and the sorted Java class names
/// they index into. Each key is an id and its registry's index into `registries`, whose
/// contents `contents` are in the same order.
///
/// - A key not in its registry was only ever *referenced*, never registered. Either a
///   synthetic id, or an unknown-to-the-registers item, in which case it's reported.
/// - Also collects every registered entry that's not in `referenced` into
///   [`ParseReport::registered_but_unreferenced`]. These are entries that no recipe ever
///   mentions, either directly or via a tag that some recipe actually uses. If a tag is used
///   in some recipe, then all members of that tag count as referenced.
/// - Counts every registered entry's class into [`ParseReport::class_counts`].
fn build_items(
    sorted_keys: &[(String, RegistryIndex)],
    contents: &[RegistryContents],
    registries: &[String],
    referenced: &BTreeSet<(RegistryIndex, String)>,
    tag_members: &[BTreeSet<ItemIndex>],
    report: &mut ParseReport,
) -> (Vec<Item>, Vec<String>) {
    report.registered_but_unreferenced = contents
        .iter()
        .zip(registries)
        .zip(registry_indices())
        .flat_map(|((registry, name), index)| {
            registry
                .entries
                .keys()
                .filter(move |key| !referenced.contains(&(index, (*key).clone())))
                .map(|key| Entry {
                    registry: name.clone(),
                    id: key.clone(),
                })
        })
        .collect();

    // This used to be really costly, we used to scan over every tag (O(item*tags)) for every
    // item, which profiling showed was the largest time sink of ingest. Instead, we iterate
    // over all tags once and track their members in a set.
    let mut tags_by_item: Vec<BTreeSet<TagIndex>> = vec![BTreeSet::new(); sorted_keys.len()];
    for (position, members) in tag_members.iter().enumerate() {
        let tag = TagIndex::from_position(position);
        for &member in members {
            let tags = tags_by_item.get_mut(member.index()).expect(
                "every tag member index is within sorted_keys' bounds, having already been \
                 remapped to its final index",
            );
            let _: bool = tags.insert(tag);
        }
    }

    for class in contents
        .iter()
        .flat_map(|registry| registry.entries.values().flatten())
    {
        *report.class_counts.entry(class.clone()).or_default() += 1;
    }
    let classes: Vec<String> = report.class_counts.keys().cloned().collect();
    let class_index: BTreeMap<&str, ClassIndex> = classes
        .iter()
        .enumerate()
        .map(|(position, class)| (class.as_str(), ClassIndex::from_position(position)))
        .collect();

    let items = sorted_keys
        .iter()
        .zip(tags_by_item)
        .map(|((key, registry), item_tags)| {
            let own_registry = contents.get(registry.index());
            let registered = own_registry
                .is_some_and(|registry_contents| registry_contents.entries.contains_key(key));
            let class = own_registry
                .and_then(|registry_contents| registry_contents.entries.get(key)?.as_ref())
                .and_then(|class| class_index.get(class.as_str()))
                .copied();
            if !registered && !key.contains('{') {
                report.fail(
                    About::item(registry_name(registries, *registry), key),
                    "referenced by a recipe, but not registered",
                );
            }
            Item::new(key.clone(), *registry, class, item_tags)
        })
        .collect();
    (items, classes)
}

/// Resolves a flat list of alternatives to the set of [`Item`]s.
fn resolve_leaves(
    leaves: &[Leaf],
    resolver: &Resolver<'_>,
) -> Result<BTreeSet<ItemIndex>, String> {
    let mut out = BTreeSet::new();
    for leaf in leaves {
        match &leaf.kind {
            LeafKind::Item(id) => {
                let index = resolver.interner.borrow_mut().intern(leaf.registry, id);
                let _: bool = resolver.direct_refs.borrow_mut().insert(index);
                let _: bool = out.insert(index);
            }
            LeafKind::Tag(id) => {
                let unresolved = || {
                    let name = resolver.registry_name(leaf.registry);
                    format!("unresolved {name} tag {id:?}")
                };
                let tag_position = resolver
                    .tag_position(leaf.registry, id)
                    .ok_or_else(unresolved)?;
                let members = resolver
                    .tag_members
                    .get(tag_position.index())
                    .ok_or_else(unresolved)?;
                let _: bool = resolver.used_tags.borrow_mut().insert(tag_position);
                out.extend(members.iter().copied());
            }
        }
    }
    Ok(out)
}

/// The tag this ingredient was expanded from.
fn slot_tag(leaves: &[Leaf], resolver: &Resolver<'_>) -> Option<TagIndex> {
    match leaves {
        [Leaf {
            registry,
            kind: LeafKind::Tag(id),
        }] => resolver.tag_position(*registry, id),
        _ => None,
    }
}

/// Resolves one already-parsed ingredient into a fully-consumed input [`Slot`].
fn consumed_slot(
    leaves: &[Leaf],
    count: u32,
    resolver: &Resolver<'_>,
) -> Result<Slot, String> {
    let members = resolve_leaves(leaves, resolver)?;
    let tag = slot_tag(leaves, resolver);
    Ok(Slot::new(members, tag, count, 1.0))
}

/// How far outside `[0, 1]` a chance value may lie.
pub const CHANCE_TOLERANCE: f32 = 1e-5;

/// Validates a chance value read from the export, snapping it to 0 or 1 if it's within
/// [`CHANCE_TOLERANCE`] of either, on both sides.
///
/// The snapping inside the range keeps checks like "this is a catalyst" and "this is
/// definitely consumed" exact, even if some recipe's numbers are slightly off. GTCEu's
/// finest step is 1/10000, ten times the tolerance, so no real chance gets snapped.
///
/// # Errors
///
/// If `raw` is more than [`CHANCE_TOLERANCE`] outside `[0, 1]`. That is, if `raw <
/// -CHANCE_TOLERANCE` or `raw > 1+CHANCE_TOLERANCE`.
///
/// # Examples
///
/// ```
/// use shears_core::ingest::validate_chance;
///
/// // Values inside the range pass through unchanged.
/// assert_eq!(validate_chance(0.0), Ok(0.0));
/// assert_eq!(validate_chance(0.5), Ok(0.5));
/// assert_eq!(validate_chance(1.0), Ok(1.0));
///
/// // Noise within the tolerance snaps to the exact boundary, from either side.
/// assert_eq!(validate_chance(-0.000_001), Ok(0.0));
/// assert_eq!(validate_chance(1.000_001), Ok(1.0));
/// assert_eq!(validate_chance(0.000_001), Ok(0.0));
/// assert_eq!(validate_chance(0.999_999), Ok(1.0));
///
/// // Further out is an error.
/// assert!(validate_chance(-0.1).is_err());
/// assert!(validate_chance(1.1).is_err());
/// ```
#[inline]
pub fn validate_chance(raw: f32) -> Result<f32, String> {
    if raw < -CHANCE_TOLERANCE || raw > 1.0 + CHANCE_TOLERANCE {
        Err(format!("chance {raw} is out of range [0, 1]"))
    } else if raw <= CHANCE_TOLERANCE {
        Ok(0.0)
    } else if raw >= 1.0 - CHANCE_TOLERANCE {
        Ok(1.0)
    } else {
        Ok(raw)
    }
}

/// Resolves the bare output id `id` of the registry at `registry` to its provisional
/// [`ItemIndex`]. Never fails, see [`ItemInterner`].
fn resolve_output_id(registry: RegistryIndex, id: &str, resolver: &Resolver<'_>) -> ItemIndex {
    let index = resolver.interner.borrow_mut().intern(registry, id);
    let _: bool = resolver.direct_refs.borrow_mut().insert(index);
    index
}

/// Owned backing data for a [`Resolver`], with the registries `minecraft:fluid` and
/// `minecraft:item`, which [`DEFAULT_PARSING_TOML`] uses, and no tags but those added with
/// [`Self::with_tag`].
#[cfg(test)]
struct PlainResolverParts {
    /// Backing for [`Resolver::registries`].
    registries: Vec<String>,
    /// Backing for [`Resolver::registry_index`].
    registry_index: BTreeMap<String, RegistryIndex>,
    /// Backing for [`Resolver::interner`].
    interner: RefCell<ItemInterner>,
    /// Backing for [`Resolver::tag_index`].
    tag_index: Vec<BTreeMap<String, TagIndex>>,
    /// Backing for [`Resolver::tag_members`].
    tag_members: Vec<BTreeSet<ItemIndex>>,
    /// Backing for [`Resolver::direct_refs`].
    direct_refs: RefCell<BTreeSet<ItemIndex>>,
    /// Backing for [`Resolver::used_tags`].
    used_tags: RefCell<BTreeSet<TagIndex>>,
}

#[cfg(test)]
impl PlainResolverParts {
    /// The index of `minecraft:fluid`.
    const FLUID: RegistryIndex = RegistryIndex::new(0);
    /// The index of `minecraft:item`.
    const ITEM: RegistryIndex = RegistryIndex::new(1);

    /// Adds `registry`'s tag `id`, with these members.
    fn with_tag(
        mut self,
        registry: RegistryIndex,
        id: &str,
        members: BTreeSet<ItemIndex>,
    ) -> Self {
        let tag = TagIndex::from_position(self.tag_members.len());
        if let Some(tags) = self.tag_index.get_mut(registry.index()) {
            let _: Option<TagIndex> = tags.insert(id.to_owned(), tag);
        }
        self.tag_members.push(members);
        self
    }

    /// Borrows a [`Resolver`] from this.
    fn resolver(&self) -> Resolver<'_> {
        Resolver {
            registries: &self.registries,
            registry_index: &self.registry_index,
            item_registry: Self::ITEM,
            tag_index: &self.tag_index,
            tag_members: &self.tag_members,
            interner: &self.interner,
            direct_refs: &self.direct_refs,
            used_tags: &self.used_tags,
        }
    }
}

#[cfg(test)]
impl Default for PlainResolverParts {
    fn default() -> Self {
        let registries = vec!["minecraft:fluid".to_owned(), "minecraft:item".to_owned()];
        Self {
            registry_index: registries.iter().cloned().zip(registry_indices()).collect(),
            interner: RefCell::new(ItemInterner::new(registries.len())),
            tag_index: vec![BTreeMap::new(); registries.len()],
            tag_members: Vec::new(),
            registries,
            direct_refs: RefCell::new(BTreeSet::new()),
            used_tags: RefCell::new(BTreeSet::new()),
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "these item ids deliberately contain `{...}` NBT/circuit-configuration \
              id_suffix suffixes, these are not format arguments"
)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{
        build_items, diagnostics_of, ingest, raw_file, recipe_id_from_path, recipe_path,
        resolve_output_id, with_namespace, About, Entry, ParseReport, PlainResolverParts,
        RawFile, RegistryContents, DEFAULT_PARSING_TOML,
    };
    use crate::model::{ItemIndex, RegistryIndex};

    /// The registries the `build_items` tests use, `minecraft:fluid` and `minecraft:item`.
    fn registries() -> Vec<String> {
        vec!["minecraft:fluid".to_owned(), "minecraft:item".to_owned()]
    }

    /// `minecraft:fluid` and `minecraft:item` with these registered ids, and no tags.
    fn registered(fluids: &[&str], items: &[&str]) -> Vec<RegistryContents> {
        let entries = |ids: &[&str]| ids.iter().map(|&id| (id.to_owned(), None)).collect();
        vec![
            RegistryContents {
                entries: entries(fluids),
                raw_tags: BTreeMap::new(),
            },
            RegistryContents {
                entries: entries(items),
                raw_tags: BTreeMap::new(),
            },
        ]
    }

    /// Each of `ids` of the registry at `registry`, as `build_items` takes them.
    fn keys(ids: &[&str], registry: RegistryIndex) -> Vec<(String, RegistryIndex)> {
        ids.iter().map(|&id| (id.to_owned(), registry)).collect()
    }

    #[test]
    fn recipe_path_is_the_reverse_of_recipe_id_from_path() {
        let path = "recipes/gtceu/extruder/extrude_iron_to_rod.json";
        let id = recipe_id_from_path(path).expect("a recipe path");

        assert_eq!(id, "gtceu:extruder/extrude_iron_to_rod");
        assert_eq!(recipe_path(&id).as_deref(), Some(path));
    }

    #[test]
    fn the_same_id_in_two_registries_is_two_items_without_a_diagnostic() {
        let sorted_keys = vec![
            (
                "nuclearcraft:plutonium_239".to_owned(),
                PlainResolverParts::FLUID,
            ),
            (
                "nuclearcraft:plutonium_239".to_owned(),
                PlainResolverParts::ITEM,
            ),
        ];
        let contents = registered(
            &["nuclearcraft:plutonium_239"],
            &["nuclearcraft:plutonium_239"],
        );
        let referenced = sorted_keys
            .iter()
            .map(|(id, registry)| (*registry, id.clone()))
            .collect();
        let mut report = ParseReport::default();

        let (items, _classes) = build_items(
            &sorted_keys,
            &contents,
            &registries(),
            &referenced,
            &[],
            &mut report,
        );

        let registries: Vec<RegistryIndex> = items.iter().map(super::Item::registry).collect();
        assert_eq!(
            registries,
            [PlainResolverParts::FLUID, PlainResolverParts::ITEM]
        );
        assert!(
            report.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            report.diagnostics
        );
    }

    #[test]
    fn a_registered_but_unreferenced_id_is_collected_separately_from_diagnostics() {
        let sorted_keys = keys(&["minecraft:dirt"], PlainResolverParts::ITEM);
        let contents = registered(&[], &["minecraft:dirt"]);
        let mut report = ParseReport::default();

        let (items, _classes) = build_items(
            &sorted_keys,
            &contents,
            &registries(),
            &BTreeSet::new(),
            &[],
            &mut report,
        );

        assert_eq!(items.len(), 1);
        assert_eq!(
            report.registered_but_unreferenced,
            vec![Entry {
                registry: "minecraft:item".to_owned(),
                id: "minecraft:dirt".to_owned(),
            }]
        );
        assert!(
            report.diagnostics.is_empty(),
            "unreferenced isn't a Diagnostic-worthy problem, just a fact: {:?}",
            report.diagnostics
        );
    }

    #[test]
    fn a_referenced_but_unregistered_non_synthetic_id_is_reported_as_unknown() {
        // Registered as an item, but referenced as a fluid.
        let sorted_keys = keys(&["minecraft:made_up_item"], PlainResolverParts::FLUID);
        let contents = registered(&[], &["minecraft:made_up_item"]);
        let referenced = BTreeSet::from([(
            PlainResolverParts::FLUID,
            "minecraft:made_up_item".to_owned(),
        )]);
        let mut report = ParseReport::default();

        let (items, _classes) = build_items(
            &sorted_keys,
            &contents,
            &registries(),
            &referenced,
            &[],
            &mut report,
        );

        assert_eq!(items.len(), 1, "it still gets an entry, just a flagged one");
        assert_eq!(
            diagnostics_of(&report),
            [(
                &About::item("minecraft:fluid", "minecraft:made_up_item"),
                "referenced by a recipe, but not registered"
            )]
        );
    }

    #[test]
    fn a_referenced_synthetic_id_is_not_reported_as_unknown() {
        let sorted_keys = keys(
            &["gtceu:programmed_circuit{configuration:1}"],
            PlainResolverParts::ITEM,
        );
        let referenced = BTreeSet::from([(
            PlainResolverParts::ITEM,
            "gtceu:programmed_circuit{configuration:1}".to_owned(),
        )]);
        let mut report = ParseReport::default();

        let (items, _classes) = build_items(
            &sorted_keys,
            &registered(&[], &[]),
            &registries(),
            &referenced,
            &[],
            &mut report,
        );

        assert_eq!(items.len(), 1);
        assert!(
            report.diagnostics.is_empty(),
            "a `{{`-shaped id is assumed synthetic, not unknown: {:?}",
            report.diagnostics
        );
    }

    #[test]
    fn with_namespace_adds_minecraft_only_where_the_namespace_is_missing() {
        assert_eq!(with_namespace("dirt"), "minecraft:dirt");
        assert_eq!(with_namespace("minecraft:dirt"), "minecraft:dirt");
        assert_eq!(with_namespace("chipped:dirt"), "chipped:dirt");
        // The `:` in an NBT suffix isn't a namespace.
        assert_eq!(
            with_namespace("programmed_circuit{configuration:1}"),
            "minecraft:programmed_circuit{configuration:1}"
        );
        assert_eq!(
            with_namespace("gtceu:programmed_circuit{configuration:1}"),
            "gtceu:programmed_circuit{configuration:1}"
        );
    }

    #[test]
    fn resolve_output_id_interns_any_string_unconditionally() {
        let parts = PlainResolverParts::default();
        let resolver = parts.resolver();

        let item = PlainResolverParts::ITEM;
        let first =
            resolve_output_id(item, "gtceu:programmed_circuit{configuration:1}", &resolver);
        let second =
            resolve_output_id(item, "gtceu:programmed_circuit{configuration:1}", &resolver);
        assert_eq!(first, second, "interning the same key is stable");

        let unrelated = resolve_output_id(item, "minecraft:made_up_item", &resolver);
        assert_ne!(
            unrelated, first,
            "a different key gets a different (still provisional) index -- resolution never \
             fails here, whether or not the key is a known registered id"
        );
    }

    /// The property that makes this design correct: a recipe that only references real,
    /// registered items keeps the exact same final item ordering (alphabetical, across
    /// everything referenced or registered) regardless of what else a *different* recipe in
    /// the same export happens to reference, synthetic or not.
    #[test]
    fn real_items_sort_correctly_alongside_a_synthetic_id_discovered_elsewhere() {
        let files = [
            raw_file(
                "registries/item.json",
                br#"{"minecraft:dirt": "c", "minecraft:zombie_head": "c"}"#,
            ),
            raw_file("registries/fluid.json", b"{}"),
            raw_file(
                "recipes/gtceu/macerator/nbt_tool.json",
                br#"{
                    "type": "gtceu:macerator",
                    "duration": 100,
                    "tickInputs": {"eu_per_tick": [{"content": 8}]},
                    "inputs": {"item": [
                        {"content": {"type": "gtceu:sized", "count": 1, "ingredient": {
                            "type": "forge:nbt",
                            "item": "minecraft:egg",
                            "count": 1,
                            "nbt": "{CustomData:1}"
                        }}}
                    ]},
                    "outputs": {}
                }"#,
            ),
            raw_file(
                "recipes/minecraft/zombie_head_from_dirt.json",
                br#"{
                    "type": "minecraft:crafting_shapeless",
                    "ingredients": [{"item": "minecraft:dirt"}],
                    "result": {"item": "minecraft:zombie_head"}
                }"#,
            ),
        ];

        let (graph, report) =
            ingest(&files, DEFAULT_PARSING_TOML).expect("DEFAULT_PARSING_TOML is valid");

        assert!(
            report.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            report.diagnostics
        );

        // "minecraft:dirt" < "minecraft:egg{CustomData:1}" < "minecraft:zombie_head": the
        // synthetic id sorts *between* the two real ones, alphabetically.
        let item_ids: Vec<&str> = graph.items().iter().map(super::Item::id).collect();
        assert_eq!(
            item_ids,
            vec![
                "minecraft:dirt",
                "minecraft:egg{CustomData:1}",
                "minecraft:zombie_head",
            ],
        );

        let shapeless = graph
            .recipes()
            .iter()
            .find(|recipe| recipe.id() == "minecraft:zombie_head_from_dirt")
            .expect("the crafting_shapeless recipe ingested");
        let output = shapeless.outputs().first().expect("one output");
        assert_eq!(
            output.item(),
            ItemIndex::new(2),
            "minecraft:zombie_head sorts last overall, once the synthetic id is in the mix"
        );

        let macerator = graph
            .recipes()
            .iter()
            .find(|recipe| recipe.id() == "gtceu:macerator/nbt_tool")
            .expect("the macerator recipe ingested");
        let input = macerator.inputs().first().expect("one input");
        assert_eq!(
            input.members().iter().next().copied(),
            Some(ItemIndex::new(1)),
            "the NBT-folded synthetic id resolves to its final, correctly-sorted index"
        );
    }

    /// A tag gets resolved and its members interned regardless of whether any recipe uses it
    /// (see [`resolve_all_tags`]). That alone shouldn't count its members as referenced
    /// though.
    #[test]
    fn a_member_of_an_unused_tag_is_still_reported_as_registered_but_unreferenced() {
        let files = [
            raw_file(
                "registries/item.json",
                br#"{"minecraft:dirt": "c", "minecraft:stone": "c", "minecraft:planks": "c"}"#,
            ),
            raw_file("registries/fluid.json", b"{}"),
            raw_file(
                "tags/minecraft/item/forge/dirts.json",
                br#"["minecraft:dirt"]"#,
            ),
            raw_file(
                "tags/minecraft/item/forge/stones.json",
                br#"["minecraft:stone"]"#,
            ),
            raw_file(
                "recipes/minecraft/planks_from_dirt.json",
                br#"{
                    "type": "minecraft:crafting_shapeless",
                    "ingredients": [{"tag": "forge:dirts"}],
                    "result": {"item": "minecraft:planks"}
                }"#,
            ),
        ];

        let (_graph, report) =
            ingest(&files, DEFAULT_PARSING_TOML).expect("DEFAULT_PARSING_TOML is valid");

        assert_eq!(
            report.registered_but_unreferenced,
            vec![Entry {
                registry: "minecraft:item".to_owned(),
                id: "minecraft:stone".to_owned(),
            }],
            "forge:stones is never used by a recipe, so minecraft:dirt (via forge:dirts) and \
             minecraft:planks (a direct output) should be the only ids counted as referenced"
        );
    }

    /// A GTCEu recipe making `gtceu:silicon` the fluid from `gtceu:silicon` the item (a
    /// made-up pairing, but both ids are real): two items, each in its own registry.
    #[test]
    fn a_fluid_and_an_item_of_the_same_id_ingest_as_two_items() {
        let files = [
            raw_file("registries/item.json", br#"{"gtceu:silicon": "c"}"#),
            raw_file("registries/fluid.json", br#"{"gtceu:silicon": "c"}"#),
            raw_file("recipes/gtceu/extractor/silicon.json", br#"{
                    "type": "gtceu:extractor",
                    "duration": 100,
                    "inputs": {"item": [
                        {"content": {"type": "gtceu:sized", "count": 1, "ingredient": {"item": "gtceu:silicon"}}}
                    ]},
                    "outputs": {"fluid": [
                        {"content": {"amount": 144, "value": [{"fluid": "gtceu:silicon"}]}}
                    ]}
                }"#),
        ];

        let (graph, report) =
            ingest(&files, DEFAULT_PARSING_TOML).expect("DEFAULT_PARSING_TOML is valid");

        assert!(
            report.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            report.diagnostics
        );
        let items: Vec<(&str, &str)> = graph
            .items()
            .iter()
            .map(|item| (item.id(), graph.registry(item.registry())))
            .collect();
        assert_eq!(
            items,
            [
                ("gtceu:silicon", "minecraft:fluid"),
                ("gtceu:silicon", "minecraft:item")
            ]
        );
        let recipe = graph.recipes().first().expect("one recipe");
        let input = recipe.inputs().first().expect("one input");
        let output = recipe.outputs().first().expect("one output");
        assert_eq!(
            input.members().iter().copied().collect::<Vec<_>>(),
            [ItemIndex::new(1)]
        );
        assert_eq!(output.item(), ItemIndex::new(0));
    }

    /// `files` and an item and a fluid registry file with nothing in them, so those don't
    /// get reported as missing.
    fn with_empty_registries<const N: usize>(files: [RawFile; N]) -> Vec<RawFile> {
        [
            raw_file("registries/item.json", b"{}"),
            raw_file("registries/fluid.json", b"{}"),
        ]
        .into_iter()
        .chain(files)
        .collect()
    }

    #[test]
    fn a_broken_recipe_file_is_reported_and_skipped() {
        let files = with_empty_registries([
            raw_file("recipes/stray.json", b"{}"),
            raw_file("recipes/minecraft/broken.json", b"{"),
            raw_file("recipes/minecraft/untyped.json", b"{}"),
            raw_file(
                "recipes/minecraft/keyless.json",
                br#"{"type": "minecraft:crafting_shaped"}"#,
            ),
            raw_file(
                "recipes/gtceu/extractor/broken_output.json",
                br#"{"type": "gtceu:extractor", "outputs": {"item": [{"content": 5}]}}"#,
            ),
            raw_file(
                "recipes/made_up/thing.json",
                br#"{"type": "made_up:machine"}"#,
            ),
        ]);

        let (graph, report) =
            ingest(&files, DEFAULT_PARSING_TOML).expect("DEFAULT_PARSING_TOML is valid");

        assert!(graph.recipes().is_empty());
        assert_eq!(
            diagnostics_of(&report),
            [
                (
                    &About::file("recipes/stray.json"),
                    "can't derive a recipe id from this path"
                ),
                (
                    &About::file("recipes/minecraft/broken.json"),
                    "invalid JSON: EOF while parsing an object at line 1 column 1"
                ),
                (
                    &About::file("recipes/minecraft/untyped.json"),
                    "missing \"type\""
                ),
                (
                    &About::file("recipes/minecraft/keyless.json"),
                    "missing or malformed `key`"
                ),
                (
                    &About::file("recipes/gtceu/extractor/broken_output.json"),
                    "unrecognized member shape"
                ),
                (
                    &About::file("recipes/made_up/thing.json"),
                    "no adapter for recipe type \"made_up:machine\" yet"
                ),
            ]
        );
    }

    #[test]
    fn a_broken_registry_or_tag_file_is_reported() {
        let files = [
            raw_file("registries/item.json", b"[]"),
            raw_file("registries/fluid.json", b"{"),
            raw_file("tags/minecraft/item/forge/numbers.json", b"[1]"),
            raw_file("tags/minecraft/item/forge/object.json", b"{}"),
        ];

        let (graph, report) =
            ingest(&files, DEFAULT_PARSING_TOML).expect("DEFAULT_PARSING_TOML is valid");

        assert!(graph.items().is_empty());
        assert!(graph.tags().is_empty());
        assert_eq!(
            diagnostics_of(&report),
            [
                (
                    &About::file("registries/item.json"),
                    "expected a JSON object"
                ),
                (
                    &About::file("registries/fluid.json"),
                    "invalid JSON: EOF while parsing an object at line 1 column 1"
                ),
                (
                    &About::file("tags/minecraft/item/forge/numbers.json"),
                    "tag member is not a string"
                ),
                (
                    &About::file("tags/minecraft/item/forge/object.json"),
                    "expected a JSON array"
                ),
            ]
        );
    }

    #[test]
    fn an_entry_has_the_class_its_registry_file_names() {
        let files = [
            raw_file(
                "registries/item.json",
                br#"{"minecraft:dirt": "net.minecraft.world.item.BlockItem", "minecraft:stick": "net.minecraft.world.item.Item", "minecraft:stone": "net.minecraft.world.item.BlockItem", "minecraft:air": 5}"#,
            ),
            raw_file(
                "registries/fluid.json",
                br#"{"minecraft:water": "net.minecraft.world.level.material.WaterFluid$Source"}"#,
            ),
            raw_file(
                "recipes/minecraft/stick.json",
                br#"{"type": "minecraft:smelting", "ingredient": {"item": "minecraft:dirt"}, "result": "minecraft:unregistered"}"#,
            ),
        ];

        let (graph, report) =
            ingest(&files, DEFAULT_PARSING_TOML).expect("DEFAULT_PARSING_TOML is valid");

        let classes: Vec<(&str, Option<&str>)> = graph
            .items()
            .iter()
            .map(|item| (item.id(), item.class().map(|class| graph.class(class))))
            .collect();
        assert_eq!(
            graph.classes(),
            [
                "net.minecraft.world.item.BlockItem",
                "net.minecraft.world.item.Item",
                "net.minecraft.world.level.material.WaterFluid$Source"
            ]
        );
        assert_eq!(
            report.class_counts,
            BTreeMap::from([
                ("net.minecraft.world.item.BlockItem".to_owned(), 2),
                ("net.minecraft.world.item.Item".to_owned(), 1),
                (
                    "net.minecraft.world.level.material.WaterFluid$Source".to_owned(),
                    1
                ),
            ])
        );
        assert_eq!(
            classes,
            [
                ("minecraft:air", None),
                ("minecraft:dirt", Some("net.minecraft.world.item.BlockItem")),
                ("minecraft:stick", Some("net.minecraft.world.item.Item")),
                (
                    "minecraft:stone",
                    Some("net.minecraft.world.item.BlockItem")
                ),
                ("minecraft:unregistered", None),
                (
                    "minecraft:water",
                    Some("net.minecraft.world.level.material.WaterFluid$Source")
                ),
            ]
        );
        assert_eq!(
            diagnostics_of(&report),
            [
                (
                    &About::item("minecraft:item", "minecraft:air"),
                    "registered as something other than a Java class name"
                ),
                (
                    &About::item("minecraft:item", "minecraft:unregistered"),
                    "referenced by a recipe, but not registered"
                ),
            ]
        );
    }

    #[test]
    fn a_tag_cycle_or_a_missing_nested_tag_is_reported() {
        let files = with_empty_registries([
            raw_file("tags/minecraft/item/forge/a.json", br##"["#forge:b"]"##),
            raw_file("tags/minecraft/item/forge/b.json", br##"["#forge:a"]"##),
            raw_file(
                "tags/minecraft/item/forge/c.json",
                br##"["#forge:missing"]"##,
            ),
        ]);

        let (_, report) =
            ingest(&files, DEFAULT_PARSING_TOML).expect("DEFAULT_PARSING_TOML is valid");

        assert_eq!(
            diagnostics_of(&report),
            [
                (
                    &About::tag("minecraft:item", "forge:a"),
                    "cyclic tag reference"
                ),
                (
                    &About::tag("minecraft:item", "forge:missing"),
                    "referenced tag has no tag file"
                ),
            ]
        );
    }
}
