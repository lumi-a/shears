//! Interning item ids as recipes reference them, and remapping their provisional indices to
//! final ones once every recipe has been read.

use std::collections::{BTreeMap, BTreeSet};

use super::{RecipeDraft, with_namespace};
use crate::model::{ItemIndex, Output, RegistryIndex, Slot};

/// A plain registered id and a synthetic one (folded from a base id and an NBT string or
/// circuit configuration, see `shapes::fold_id_suffix`) are treated identically here.
///
/// An item is its registry and its id, so the same id in two registries is interned twice.
///
/// None of this is final until every recipe file has been seen because that's the only point
/// at which the full set of referenced ids is known, which is needed to sort them
/// (determinism). So [`ItemInterner::intern`] hands out a provisional index for now, in
/// first-seen-order. [`ItemInterner::finish`] merges every interned id with every registered
/// one (so a registered-but-unreferenced id still gets a place in `Graph::items`), sorts the
/// result, and hands back a table remapping every provisional index to its final one.
#[derive(Debug)]
pub(super) struct ItemInterner {
    /// `by_key[i]` refers to the `i`'th registry in the graph, each item id therein idd mapped
    /// to its provisional index.
    by_key: Vec<BTreeMap<String, ItemIndex>>,
    /// How many ids are interned across all registries.
    len: u32,
}

impl ItemInterner {
    /// An empty interner for `registry_count` registries.
    pub(super) fn new(registry_count: usize) -> Self {
        Self {
            by_key: vec![BTreeMap::new(); registry_count],
            len: 0,
        }
    }

    /// Interns `key` in the registry at `registry`, returning its provisional index. Stable
    /// across repeated calls with the same registry and key.
    ///
    /// `key` gets [`with_namespace`] first, so `dirt` and `minecraft:dirt` are one item.
    ///
    /// # Panics
    ///
    /// If `registry` is out of bounds for the registry count this was made with, which ingest
    /// never passes since every registry index comes from that same list. Or if a single
    /// export references more than [`u32::MAX`] distinct ids, which isn't a real export this
    /// tool will ever see.
    pub(super) fn intern(&mut self, registry: RegistryIndex, raw_key: &str) -> ItemIndex {
        let key = with_namespace(raw_key);
        let ids = self.by_key.get_mut(registry.index()).expect(
            "every registry index comes from the registries this interner was made for",
        );
        if let Some(&index) = ids.get(key.as_ref()) {
            return index;
        }
        let index = ItemIndex::new(self.len);
        self.len = self.len.checked_add(1).expect(
            "fewer than u32::MAX referenced ids in one export. \
            Please open an issue if this is a problem for you.",
        );
        let _: Option<ItemIndex> = ids.insert(key.into_owned(), index);
        index
    }

    /// Every interned id as its provisional index mapped to its registry's index and its id.
    fn by_index(&self) -> BTreeMap<ItemIndex, (RegistryIndex, &str)> {
        self.entries()
            .map(|(registry, key, index)| (index, (registry, key)))
            .collect()
    }

    /// Every interned id with its registry's index and provisional index.
    fn entries(&self) -> impl Iterator<Item = (RegistryIndex, &str, ItemIndex)> {
        let registries = (0_u32..).map(RegistryIndex::new);
        self.by_key
            .iter()
            .zip(registries)
            .flat_map(|(ids, registry)| {
                ids.iter()
                    .map(move |(key, &index)| (registry, key.as_str(), index))
            })
    }

    /// Consumes every interned id, merges it with every id in `registered` (each with its
    /// registry's index, so a registered-but-unreferenced id still gets a place in the final
    /// set), and returns the merged keys sorted by id and then registry, plus a table mapping
    /// a provisional index to its final one.
    pub(super) fn finish(
        self,
        registered: impl Iterator<Item = (String, RegistryIndex)>,
    ) -> (Vec<(String, RegistryIndex)>, Vec<ItemIndex>) {
        let mut final_keys: BTreeSet<(String, RegistryIndex)> = self
            .entries()
            .map(|(registry, key, _)| (key.to_owned(), registry))
            .collect();
        final_keys.extend(registered);
        let sorted_keys: Vec<(String, RegistryIndex)> = final_keys.into_iter().collect();

        let final_index_of: BTreeMap<(&str, RegistryIndex), ItemIndex> = sorted_keys
            .iter()
            .enumerate()
            .map(|(index, (key, registry))| {
                let index_u32 = u32::try_from(index).expect(
                    "fewer than u32::MAX items in one export. \
                    Please open an issue if this is a problem for you.",
                );
                ((key.as_str(), *registry), ItemIndex::new(index_u32))
            })
            .collect();

        let interned = usize::try_from(self.len).expect("u32 always fits in usize");
        let mut remap = vec![ItemIndex::new(0); interned];
        for (registry, key, provisional) in self.entries() {
            let final_index = *final_index_of
                .get(&(key, registry))
                .expect("every referenced key is included in final_keys by construction");
            *remap
                .get_mut(provisional.index())
                .expect("provisional indices are 0..len, the exact size of remap") =
                final_index;
        }
        (sorted_keys, remap)
    }
}

/// Rewrites every provisional [`ItemIndex`] in `drafts` to its final one, per `remap` (see
/// [`ItemInterner::finish`]).
pub(super) fn remap_item_indices(drafts: &mut [(String, RecipeDraft)], remap: &[ItemIndex]) {
    for (_, draft) in drafts.iter_mut() {
        for slot in &mut draft.inputs {
            let members: BTreeSet<ItemIndex> = slot
                .members()
                .iter()
                .copied()
                .map(|id| remap_index(id, remap))
                .collect();
            *slot = Slot::new(members, slot.tag(), slot.count(), slot.chance());
        }
        for output in &mut draft.outputs {
            *output = Output::new(
                remap_index(output.item(), remap),
                output.count(),
                output.chance(),
            );
        }
    }
}

/// Looks up `id`'s final index in `remap` (see [`ItemInterner::finish`]).
pub(super) fn remap_index(id: ItemIndex, remap: &[ItemIndex]) -> ItemIndex {
    remap
        .get(id.index())
        .copied()
        .expect("every id referenced while parsing was interned, so has an entry here")
}

/// Every id actually referenced by some recipe, directly or indirectly via a tag, with its
/// registry's index.
///
/// `direct_refs` and `used_tags` are provisional indices (see [`Resolver`](super::Resolver)).
pub(super) fn resolve_referenced(
    interner: &ItemInterner,
    direct_refs: &BTreeSet<ItemIndex>,
    used_tags: BTreeSet<u32>,
    provisional_tag_members: &[BTreeSet<ItemIndex>],
) -> BTreeSet<(RegistryIndex, String)> {
    let index_to_key = interner.by_index();
    let key_of = |index: &ItemIndex| {
        let &(registry, key) = index_to_key
            .get(index)
            .expect("every referenced index was interned, so has an entry in by_key");
        (registry, key.to_owned())
    };

    let mut referenced: BTreeSet<(RegistryIndex, String)> =
        direct_refs.iter().map(key_of).collect();
    for tag_position in used_tags {
        let position = usize::try_from(tag_position).expect("tag position fits usize");
        let members = provisional_tag_members.get(position).expect(
            "used_tags positions come from tag_index, in bounds for provisional_tag_members",
        );
        referenced.extend(members.iter().map(key_of));
    }
    referenced
}

#[cfg(test)]
mod tests {
    use core::iter;

    use super::ItemInterner;
    use crate::model::{ItemIndex, RegistryIndex};

    const FIRST: RegistryIndex = RegistryIndex::new(0);
    const SECOND: RegistryIndex = RegistryIndex::new(1);

    #[test]
    fn item_interner_assigns_final_indices_in_sorted_order_regardless_of_discovery_order() {
        let mut interner = ItemInterner::new(1);

        // Discovered in this order, but "a_first" sorts before "z_last".
        let z_last_provisional = interner.intern(FIRST, "z_last");
        let a_first_provisional = interner.intern(FIRST, "a_first");
        assert_eq!(z_last_provisional, ItemIndex::new(0), "first discovered");
        assert_eq!(a_first_provisional, ItemIndex::new(1));
        assert_eq!(
            interner.intern(FIRST, "z_last"),
            z_last_provisional,
            "interning again is stable"
        );

        let (sorted_keys, remap) = interner.finish(iter::empty());

        assert_eq!(
            sorted_keys,
            vec![
                ("minecraft:a_first".to_owned(), FIRST),
                ("minecraft:z_last".to_owned(), FIRST)
            ]
        );
        // "z_last"'s provisional index was 0.
        assert_eq!(
            remap.first().copied(),
            Some(ItemIndex::new(1)),
            "z_last sorts second, so index 1"
        );
        // "a_first"'s provisional index was 1.
        assert_eq!(
            remap.get(1).copied(),
            Some(ItemIndex::new(0)),
            "a_first sorts first, so index 0"
        );
    }

    #[test]
    fn item_interner_treats_an_id_without_a_namespace_as_a_minecraft_id() {
        let mut interner = ItemInterner::new(1);

        assert_eq!(
            interner.intern(FIRST, "dirt"),
            interner.intern(FIRST, "minecraft:dirt")
        );
    }

    #[test]
    fn item_interner_keeps_the_same_id_in_two_registries_apart() {
        let mut interner = ItemInterner::new(2);

        let gas = interner.intern(FIRST, "mekanism:hydrogen");
        let fluid = interner.intern(SECOND, "mekanism:hydrogen");
        assert_ne!(gas, fluid);

        let (sorted_keys, remap) = interner.finish(iter::empty());
        assert_eq!(
            sorted_keys,
            vec![
                ("mekanism:hydrogen".to_owned(), FIRST),
                ("mekanism:hydrogen".to_owned(), SECOND)
            ]
        );
        assert_eq!(remap, vec![ItemIndex::new(0), ItemIndex::new(1)]);
    }

    #[test]
    fn item_interner_finish_includes_a_registered_but_unreferenced_id() {
        let mut interner = ItemInterner::new(1);
        let _provisional = interner.intern(FIRST, "minecraft:referenced");

        let (sorted_keys, _remap) =
            interner.finish(iter::once(("minecraft:unreferenced".to_owned(), FIRST)));

        assert_eq!(
            sorted_keys,
            vec![
                ("minecraft:referenced".to_owned(), FIRST),
                ("minecraft:unreferenced".to_owned(), FIRST),
            ]
        );
    }
}
