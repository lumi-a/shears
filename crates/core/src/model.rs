//! Items, recipes and the graph that holds them.
//!
//! These are plain data: construction, adjacency and analysis live elsewhere.
//!
//! Terminology:
//! - An **id**, as in `Item::id` or `Recipe::id`, is the namespaced string Minecraft itself
//!   calls an id (or "Identifier"), e.g. `"minecraft:iron_ingot"`.
//! - An **index**, as in `ItemIndex` or `RecipeIndex`, is this crate's own `u32` position into
//!   `Graph::items` or `Graph::recipes`. It has no Minecraft meaning and is only ever valid
//!   for the one `Graph` it came from.
//! - A **registry** is one of Minecraft's (or a mod's) registries an item lives in, e.g.
//!   `minecraft:item`, `minecraft:fluid` or `mekanism:gas`. An item is its registry and its id
//!   together, so `mekanism:hydrogen` the fluid and `mekanism:hydrogen` the gas are two
//!   distinct items.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// Defines an index into one of [`Graph`]'s lists. A `u32` position, only meaningful for
/// the specific [`Graph`] that produced it.
///
/// `new:` takes attributes for the constructor, for an index the crate only ever builds with
/// `from_position` outside of tests.
macro_rules! index_type {
    ($(#[$doc:meta])* $name:ident, $list:literal $(, new: #[$new_meta:meta])?) => {
        $(#[$doc])*
        ///
        /// Only meaningful for the specific [`Graph`] that produced it.
        #[derive(
            Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize,
        )]
        pub struct $name(u32);

        impl $name {
            #[doc = concat!("Constructs the index for position `index` in [`Graph::", $list, "`].")]
            ///
            /// The caller is responsible for the index being tied to the correct [`Graph`].
            $(#[$new_meta])?
            pub(crate) const fn new(index: u32) -> Self {
                Self(index)
            }

            #[doc = concat!("The index for position `position` in [`Graph::", $list, "`].")]
            ///
            /// # Panics
            ///
            /// If `position` is more than [`u32::MAX`], which no real export comes near.
            pub(crate) fn from_position(position: usize) -> Self {
                Self(u32::try_from(position).expect(concat!(
                    "fewer than u32::MAX ",
                    $list,
                    ". Please open an issue if this is a problem for you."
                )))
            }

            /// This index's position as `usize`.
            ///
            #[doc = concat!("Useful for indexing into a side table shaped like [`Graph::", $list, "`].")]
            ///
            /// # Panics
            ///
            /// Never panics on the 32- and 64-bit targets this crate supports.
            /// `u32` always fits in `usize` there.
            #[inline]
            #[must_use]
            pub fn index(self) -> usize {
                usize::try_from(self.0).expect("u32 always fits in usize on supported targets")
            }
        }
    };
}

index_type!(
    /// Index into `Graph::items`.
    ItemIndex,
    "items"
);
index_type!(
    /// Index into `Graph::recipes`.
    RecipeIndex,
    "recipes"
);
index_type!(
    /// Index into `Graph::registries`.
    RegistryIndex,
    "registries",
    new: #[cfg_attr(
        not(test),
        expect(dead_code, reason = "ingest numbers registries with from_position, only tests by hand")
    )]
);
index_type!(
    /// Index into `Graph::tags`.
    TagIndex,
    "tags",
    new: #[cfg_attr(
        not(test),
        expect(dead_code, reason = "ingest numbers tags with from_position, only tests by hand")
    )]
);
index_type!(
    /// Index into `Graph::recipe_types`.
    RecipeTypeIndex,
    "recipe_types",
    new: #[cfg_attr(
        not(test),
        expect(dead_code, reason = "ingest numbers recipe types with from_position, only tests by hand")
    )]
);
index_type!(
    /// Index into `Graph::classes`.
    ClassIndex,
    "classes",
    new: #[cfg_attr(
        not(test),
        expect(dead_code, reason = "ingest numbers classes with from_position, only tests by hand")
    )]
);

/// An entry of some registry, e.g. an item or a fluid.
#[derive(Debug, Serialize, Deserialize)]
pub struct Item {
    /// The full id, e.g. `minecraft:iron_ingot`.
    id: String,
    /// The registry this is in.
    registry: RegistryIndex,
    /// The Java class its registry file names for it, if it's registered.
    class: Option<ClassIndex>,
    /// Indices into [`Graph::tags`] for every tag of this [`Item`], all of its own registry.
    tags: BTreeSet<TagIndex>,
}

impl Item {
    /// Constructs an entry of the registry at `registry` in [`Graph::registries`], of the
    /// class at `class` in [`Graph::classes`].
    pub(crate) const fn new(
        id: String,
        registry: RegistryIndex,
        class: Option<ClassIndex>,
        tags: BTreeSet<TagIndex>,
    ) -> Self {
        Self {
            id,
            registry,
            class,
            tags,
        }
    }

    /// The Java class its registry file names for it, e.g.
    /// `net.minecraft.world.item.BlockItem`: its own class, not any superclass. `None` if
    /// it's only referenced but never registered. See [`Graph::class`] for its name.
    #[inline]
    #[must_use]
    pub const fn class(&self) -> Option<ClassIndex> {
        self.class
    }

    /// The full id, e.g. `minecraft:iron_ingot`.
    #[inline]
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The registry this is in. See [`Graph::registry`] for its name.
    #[inline]
    #[must_use]
    pub const fn registry(&self) -> RegistryIndex {
        self.registry
    }

    /// Indices into [`Graph::tags`] for every tag of this [`Item`], all of its own registry.
    #[inline]
    #[must_use]
    pub const fn tags(&self) -> &BTreeSet<TagIndex> {
        &self.tags
    }
}

/// A tag of one registry, e.g. the item tag `forge:ingots/iron`.
///
/// Two registries can each have a tag of the same id, which are then two tags.
#[derive(Debug, Serialize, Deserialize)]
pub struct Tag {
    /// The full id, e.g. `forge:ingots/iron`.
    id: String,
    /// The registry whose entries this tags.
    registry: RegistryIndex,
}

impl Tag {
    /// Constructs a tag of the registry at `registry` in [`Graph::registries`].
    pub(crate) const fn new(id: String, registry: RegistryIndex) -> Self {
        Self { id, registry }
    }

    /// The full id, e.g. `forge:ingots/iron`.
    #[inline]
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The registry whose entries this tags. See [`Graph::registry`] for its name.
    #[inline]
    #[must_use]
    pub const fn registry(&self) -> RegistryIndex {
        self.registry
    }
}

/// One input slot of a [`Recipe`]. This is an OR over the slot's members.
#[derive(Debug, Serialize, Deserialize)]
pub struct Slot {
    /// Tag-expanded alternatives for this slot.
    members: BTreeSet<ItemIndex>,
    /// Index into [`Graph::tags`] for the tag this slot was expanded from, if any.
    tag: Option<TagIndex>,
    /// Number of items or millibuckets.
    count: u32,
    /// Chance that this slot is consumed, in `[0, 1]`. Catalyst are chance 0.
    ///
    /// GTCEu encodes this as `chance / maxChance`, with
    /// maxChance == 10000 if unspecified.
    chance: f32,
}

impl Slot {
    /// Constructs an input slot.
    pub(crate) const fn new(
        members: BTreeSet<ItemIndex>,
        tag: Option<TagIndex>,
        count: u32,
        chance: f32,
    ) -> Self {
        Self {
            members,
            tag,
            count,
            chance,
        }
    }

    /// Tag-expanded alternatives for this slot.
    #[inline]
    #[must_use]
    pub const fn members(&self) -> &BTreeSet<ItemIndex> {
        &self.members
    }

    /// Index into [`Graph::tags`] for the tag this slot was expanded from, if any.
    #[inline]
    #[must_use]
    pub const fn tag(&self) -> Option<TagIndex> {
        self.tag
    }

    /// Number of items or millibuckets.
    #[inline]
    #[must_use]
    pub const fn count(&self) -> u32 {
        self.count
    }

    /// Chance that this slot is consumed, in `[0, 1]`.
    #[inline]
    #[must_use]
    pub const fn chance(&self) -> f32 {
        self.chance
    }
}

/// One output of a [`Recipe`].
#[derive(Debug, Serialize, Deserialize)]
pub struct Output {
    /// The item or fluid produced.
    item: ItemIndex,
    /// How many items or how many millibuckets are produced.
    count: u32,
    /// Chance of this output occurring, in `[0, 1]`.
    ///
    /// GTCEu encodes this as `chance / maxChance`, with
    /// maxChance == 10000 if unspecified.
    chance: f32,
}

impl Output {
    /// Constructs a recipe output.
    pub(crate) const fn new(item: ItemIndex, count: u32, chance: f32) -> Self {
        Self {
            item,
            count,
            chance,
        }
    }

    /// The item or fluid produced.
    #[inline]
    #[must_use]
    pub const fn item(&self) -> ItemIndex {
        self.item
    }

    /// How many items or millibuckets are produced.
    #[inline]
    #[must_use]
    pub const fn count(&self) -> u32 {
        self.count
    }

    /// Chance of this output occurring, in `[0, 1]`.
    #[inline]
    #[must_use]
    pub const fn chance(&self) -> f32 {
        self.chance
    }
}

/// A recipe: a node on the "process" side of the bipartite graph.
#[derive(Debug, Serialize, Deserialize)]
pub struct Recipe {
    /// The recipe id, e.g. `minecraft:iron_ingot_from_smelting`.
    id: String,
    /// Index into [`Graph::recipe_types`] for this recipe's type,
    /// e.g. `minecraft:smelting`.
    rtype: RecipeTypeIndex,
    /// Inputs. AND over slots, an OR within each slots options (usually tag-expanded).
    inputs: Vec<Slot>,
    /// Outputs of this recipe.
    outputs: Vec<Output>,
    /// EU/t, for recipes that have it.
    eu_t: Option<i64>,
    /// Duration in ticks, for recipes that have it.
    ticks: Option<u32>,
}

impl Recipe {
    /// Constructs a recipe.
    pub(crate) const fn new(
        id: String,
        rtype: RecipeTypeIndex,
        inputs: Vec<Slot>,
        outputs: Vec<Output>,
        eu_t: Option<i64>,
        ticks: Option<u32>,
    ) -> Self {
        Self {
            id,
            rtype,
            inputs,
            outputs,
            eu_t,
            ticks,
        }
    }

    /// The recipe id, e.g. `minecraft:iron_ingot_from_smelting`.
    #[inline]
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// This recipe's type. See [`Graph::recipe_type`] for its name.
    #[inline]
    #[must_use]
    pub const fn rtype(&self) -> RecipeTypeIndex {
        self.rtype
    }

    /// Inputs. AND over slots, an OR within each slot's members.
    #[inline]
    #[must_use]
    pub fn inputs(&self) -> &[Slot] {
        &self.inputs
    }

    /// Outputs of this recipe.
    #[inline]
    #[must_use]
    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }

    /// EU/t, for recipes that have it.
    #[inline]
    #[must_use]
    pub const fn eu_t(&self) -> Option<i64> {
        self.eu_t
    }

    /// Duration in ticks, for recipes that have it.
    #[inline]
    #[must_use]
    pub const fn ticks(&self) -> Option<u32> {
        self.ticks
    }
}

/// The bipartite graph of items and recipes.
///
/// Items and recipes are sorted by key to keep serialized output deterministic.
///
/// Returned by ingest and used by analysis.
#[derive(Debug, Serialize, Deserialize)]
pub struct Graph {
    /// Schema version of this file, for forward compatibility.
    schema: u32,
    /// Every registry's full name. Sorted. These are indexed by [`Item::registry`] and
    /// [`Tag::registry`].
    registries: Vec<String>,
    /// All registries' entries together, first sorted by [`Item::id`], then by their
    /// registry's name.
    items: Vec<Item>,
    /// Recipes, sorted by [`Recipe::id`].
    recipes: Vec<Recipe>,
    /// Interned tags. These are indexed by [`Item::tags`] and [`Slot::tag`].
    tags: Vec<Tag>,
    /// Interned recipe type names. These are indexed by [`Recipe::rtype`].
    recipe_types: Vec<String>,
    /// Interned Java class names, sorted. These are indexed by [`Item::class`].
    classes: Vec<String>,
}

impl Graph {
    /// Assembles a graph from already-sorted, already-interned parts.
    ///
    /// The caller is responsible for `registries` being sorted, `items` being sorted by id
    /// and then registry, `recipes` being sorted by id, and for every index referenced from
    /// within them being valid for the `registries`, `tags` and `recipe_types`.
    pub(crate) const fn new(
        schema: u32,
        registries: Vec<String>,
        items: Vec<Item>,
        recipes: Vec<Recipe>,
        tags: Vec<Tag>,
        recipe_types: Vec<String>,
        classes: Vec<String>,
    ) -> Self {
        Self {
            schema,
            registries,
            items,
            recipes,
            tags,
            recipe_types,
            classes,
        }
    }

    /// Schema version of this file, for sake of forward compatibility.
    #[inline]
    #[must_use]
    pub const fn schema(&self) -> u32 {
        self.schema
    }

    /// Every registry's full name, sorted. These are indexed by [`Item::registry`] and
    /// [`Tag::registry`].
    #[inline]
    #[must_use]
    pub fn registries(&self) -> &[String] {
        &self.registries
    }

    /// The full name of the registry at `registry`, e.g. `minecraft:fluid`.
    ///
    /// # Panics
    ///
    /// If `registry` is out of bounds for this graph.
    #[inline]
    #[must_use]
    pub fn registry(&self, registry: RegistryIndex) -> &str {
        self.registries
            .get(registry.index())
            .expect("registry index in bounds for this graph")
    }

    /// Every registry's entries, sorted by [`Item::id`], then by their registry's name.
    #[inline]
    #[must_use]
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Recipes, sorted by [`Recipe::id`].
    #[inline]
    #[must_use]
    pub fn recipes(&self) -> &[Recipe] {
        &self.recipes
    }

    /// Every item's index in ascending order (so also sorted by [`Item::id`]).
    ///
    /// # Panics
    ///
    /// If this graph has more than `u32::MAX` items.
    #[inline]
    pub fn item_indices(&self) -> impl Iterator<Item = ItemIndex> {
        (0..self.items.len()).map(ItemIndex::from_position)
    }

    /// Every recipe's index in ascending order (so also sorted by [`Recipe::id`]).
    ///
    /// # Panics
    ///
    /// If this graph has more than `u32::MAX` recipes.
    #[inline]
    pub fn recipe_indices(&self) -> impl Iterator<Item = RecipeIndex> {
        (0..self.recipes.len()).map(RecipeIndex::from_position)
    }

    /// The item at `item`.
    ///
    /// # Panics
    ///
    /// If `item` is out of bounds for this graph.
    #[inline]
    #[must_use]
    pub fn item(&self, item: ItemIndex) -> &Item {
        self.items
            .get(item.index())
            .expect("item index in bounds for this graph")
    }

    /// The recipe at `recipe`.
    ///
    /// # Panics
    ///
    /// If `recipe` is out of bounds for this graph.
    #[inline]
    #[must_use]
    pub fn recipe(&self, recipe: RecipeIndex) -> &Recipe {
        self.recipes
            .get(recipe.index())
            .expect("recipe index in bounds for this graph")
    }

    /// Interned tags. These are indexed by [`Item::tags`] and [`Slot::tag`].
    #[inline]
    #[must_use]
    pub fn tags(&self) -> &[Tag] {
        &self.tags
    }

    /// The tag at `tag`.
    ///
    /// # Panics
    ///
    /// If `tag` is out of bounds for this graph.
    #[inline]
    #[must_use]
    pub fn tag(&self, tag: TagIndex) -> &Tag {
        self.tags
            .get(tag.index())
            .expect("tag index in bounds for this graph")
    }

    /// Interned recipe type names. These are indexed by [`Recipe::rtype`].
    #[inline]
    #[must_use]
    pub fn recipe_types(&self) -> &[String] {
        &self.recipe_types
    }

    /// The name of the recipe type at `recipe_type`, e.g. `minecraft:smelting`.
    ///
    /// # Panics
    ///
    /// If `recipe_type` is out of bounds for this graph.
    #[inline]
    #[must_use]
    pub fn recipe_type(&self, recipe_type: RecipeTypeIndex) -> &str {
        self.recipe_types
            .get(recipe_type.index())
            .expect("recipe type index in bounds for this graph")
    }

    /// Interned Java class names, sorted. These are indexed by [`Item::class`].
    #[inline]
    #[must_use]
    pub fn classes(&self) -> &[String] {
        &self.classes
    }

    /// The name of the Java class at `class`, e.g. `net.minecraft.world.item.BlockItem`.
    ///
    /// # Panics
    ///
    /// If `class` is out of bounds for this graph.
    #[inline]
    #[must_use]
    pub fn class(&self, class: ClassIndex) -> &str {
        self.classes
            .get(class.index())
            .expect("class index in bounds for this graph")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{
        ClassIndex, Graph, Item, ItemIndex, Output, Recipe, RecipeTypeIndex, RegistryIndex,
        Slot, Tag, TagIndex,
    };
    use crate::graph_dsl;

    #[test]
    fn graph_json_round_trip_is_stable() {
        let graph = Graph {
            schema: 3,
            registries: vec!["minecraft:item".to_owned()],
            items: vec![
                Item {
                    id: "minecraft:iron_ingot".to_owned(),
                    registry: RegistryIndex(0),
                    class: Some(ClassIndex::new(0)),
                    tags: BTreeSet::from([TagIndex(0)]),
                },
                Item {
                    id: "minecraft:iron_ore".to_owned(),
                    registry: RegistryIndex(0),
                    class: None,
                    tags: BTreeSet::new(),
                },
            ],
            recipes: vec![Recipe {
                id: "minecraft:iron_ingot_from_smelting".to_owned(),
                rtype: RecipeTypeIndex(0),
                inputs: vec![Slot {
                    members: BTreeSet::from([ItemIndex(1)]),
                    tag: None,
                    count: 1,
                    chance: 1.0,
                }],
                outputs: vec![Output {
                    item: ItemIndex(0),
                    count: 1,
                    chance: 1.0,
                }],
                eu_t: None,
                ticks: Some(200),
            }],
            tags: vec![Tag {
                id: "forge:ingots/iron".to_owned(),
                registry: RegistryIndex(0),
            }],
            recipe_types: vec!["minecraft:smelting".to_owned()],
            classes: vec!["net.minecraft.world.item.Item".to_owned()],
        };

        let first = serde_json::to_string(&graph).expect("serializing a new Graph");
        let deserialized: Graph = serde_json::from_str(&first)
            .expect("deserializing shears' own graph.json serde_json output");
        let second = serde_json::to_string(&deserialized)
            .expect("serializing the deserialized Graph again");

        assert_eq!(first, second, "graph.json should round-trip identically");
    }

    #[test]
    fn item_returns_the_item_at_that_index() {
        let (graph, _required) = graph_dsl::parse("oak_planks: oak_log -> 4 oak_planks");

        // Items are sorted by id.
        assert_eq!(graph.item(ItemIndex::new(0)).id(), "oak_log");
        assert_eq!(graph.item(ItemIndex::new(1)).id(), "oak_planks");
    }

    #[test]
    #[should_panic(expected = "item index in bounds")]
    fn item_panics_on_an_out_of_bounds_index() {
        let (graph, _required) = graph_dsl::parse("oak_planks: oak_log -> 4 oak_planks");

        let _item = graph.item(ItemIndex::new(2));
    }

    #[test]
    fn recipe_returns_the_recipe_at_that_index() {
        let (graph, _required) = graph_dsl::parse("oak_planks: oak_log -> 4 oak_planks");

        assert_eq!(graph.recipe(super::RecipeIndex::new(0)).id(), "oak_planks");
    }

    #[test]
    #[should_panic(expected = "recipe index in bounds")]
    fn recipe_panics_on_an_out_of_bounds_index() {
        let (graph, _required) = graph_dsl::parse("oak_planks: oak_log -> 4 oak_planks");

        let _recipe = graph.recipe(super::RecipeIndex::new(1));
    }

    proptest::proptest! {
        #[test]
        fn item_index_round_trips_through_usize(raw: u32) {
            let expected = usize::try_from(raw).expect("u32 always fits in usize on supported targets");
            proptest::prop_assert_eq!(ItemIndex::new(raw).index(), expected);
        }

        #[test]
        fn recipe_index_round_trips_through_usize(raw: u32) {
            let expected = usize::try_from(raw).expect("u32 always fits in usize on supported targets");
            proptest::prop_assert_eq!(super::RecipeIndex::new(raw).index(), expected);
        }
    }
}
