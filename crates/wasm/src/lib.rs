//! WASM bindings for shears.
//!
//! Build with `wasm-bindgen`.
//!
//! Big data stays in WASM memory. JS hands over the archive's bytes just once and only ever
//! gets small results (counts, the parse report) back.

#![expect(
    clippy::missing_inline_in_public_items,
    reason = "wasm-bindgen exported functions can't be #[inline]: it's ignored on externally \
              exported functions, and emits its own warning if added"
)]

mod details;
mod explore;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use serde::Serialize;
use shears_core::analysis::adjacency::Lookups;
use shears_core::analysis::edges::{EdgeStates, NodeAttrs};
use shears_core::analysis::transitively_required::{
    transitively_required, TransitivelyRequired,
};
use shears_core::archive;
use shears_core::ingest::{self, find_root_directory, ParseReport, RawFile};
use shears_core::model::{Graph, ItemIndex, RecipeIndex};
use shears_core::rules::selector::{self, Context, Selector};
use shears_core::rules::RuleSet;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::JsValue;

/// What went wrong in one of [`Session`]'s methods.
///
/// Becomes a JS value only when it's thrown in JS, so tests outside WASM can look at it. Just
/// its message for now.
/// TODO: Should be a structured value at some point.
#[derive(Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    /// An error with `error`'s message.
    fn new(error: &impl ToString) -> Self {
        Self(error.to_string())
    }
}

impl From<Error> for JsValue {
    fn from(error: Error) -> Self {
        Self::from_str(&error.0)
    }
}

/// The results of applying rules.shears.toml to the current graph.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
struct Analysis {
    /// Items marked required directly by a rule.
    required_count: usize,
    /// Items that ended up transitively required.
    transitively_required_item_count: usize,
    /// Recipes that propagate at least one transitively required output.
    transitively_required_recipe_count: usize,
    /// Things in the rules that parsed fine but are probably mistakes.
    warnings: Vec<String>,
    /// What changed since the previous analysis, `None` for the first one.
    diff: Option<Diff>,
}

/// What one analysis found transitively required, by id.
///
/// Only needed across a re-ingest. A re-ingest can change indices, so the analysis before it
/// can only be compared by id. Without a re-ingest in between, [`Diff::on_graph`] compares the
/// kept [`Analyzed`] directly.
#[derive(Debug)]
struct Snapshot {
    /// The transitively required items.
    items: BTreeSet<ItemRef>,
    /// Ids of the recipes that propagate.
    recipes: BTreeSet<String>,
}

impl Snapshot {
    /// The ids of everything `live` found transitively required in `graph`.
    fn of(graph: &Graph, live: &TransitivelyRequired) -> Self {
        Self {
            items: live
                .transitively_required_items()
                .map(|item| entry(graph, item))
                .collect(),
            recipes: live
                .transitively_required_recipes()
                .map(|recipe| graph.recipe(recipe).id().to_owned())
                .collect(),
        }
    }
}

/// An item, by its id and its registry's full name, which stay the same across a re-ingest.
///
/// Ordered by id, then registry, like the graph's items.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
struct ItemRef {
    /// Its id.
    id: String,
    /// The full name of its registry, e.g. `minecraft:fluid`.
    registry: String,
}

/// `item` of `graph` as an [`ItemRef`].
fn entry(graph: &Graph, item: ItemIndex) -> ItemRef {
    let data = graph.item(item);
    ItemRef {
        id: data.id().to_owned(),
        registry: graph.registry(data.registry()).to_owned(),
    }
}

/// The difference between two analyses.
///
/// Every list is sorted by id, the way strings are totally ordered in Rust, and items then by
/// registry. That's also the graph's index order.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "AnalysisDiff"))]
struct Diff {
    /// Items that are transitively required now, but weren't before.
    items_added: Vec<ItemRef>,
    /// Items that were transitively required before, but aren't now.
    items_removed: Vec<ItemRef>,
    /// Recipes that propagate now, but didn't before.
    recipes_added: Vec<String>,
    /// Recipes that propagated before, but don't now.
    recipes_removed: Vec<String>,
}

impl Diff {
    /// What changed from `before` to `now`.
    fn on_graph(
        graph: &Graph,
        before: &TransitivelyRequired,
        now: &TransitivelyRequired,
    ) -> Self {
        let items = |was: bool, is: bool| -> Vec<ItemRef> {
            graph
                .item_indices()
                .filter(|&item| {
                    before.is_transitively_required(item) == was
                        && now.is_transitively_required(item) == is
                })
                .map(|item| entry(graph, item))
                .collect()
        };
        let recipes = |was: bool, is: bool| -> Vec<String> {
            graph
                .recipe_indices()
                .filter(|&recipe| {
                    before.is_recipe_transitively_required(recipe) == was
                        && now.is_recipe_transitively_required(recipe) == is
                })
                .map(|recipe| graph.recipe(recipe).id().to_owned())
                .collect()
        };
        Self {
            items_added: items(false, true),
            items_removed: items(true, false),
            recipes_added: recipes(false, true),
            recipes_removed: recipes(true, false),
        }
    }

    /// What changed from `before`, an analysis of an earlier graph, to `now`.
    fn across_graphs(before: &Snapshot, now: &Snapshot) -> Self {
        /// What's in `now` but not in `before`. Maintains the order.
        fn added<T: Ord + Clone>(before: &BTreeSet<T>, now: &BTreeSet<T>) -> Vec<T> {
            now.difference(before).cloned().collect()
        }
        Self {
            items_added: added(&before.items, &now.items),
            items_removed: added(&now.items, &before.items),
            recipes_added: added(&before.recipes, &now.recipes),
            recipes_removed: added(&now.recipes, &before.recipes),
        }
    }
}

/// Whether a [`Link`] goes to an item or a recipe.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "LinkKind"))]
#[serde(rename_all = "snake_case")]
enum Kind {
    /// An item, or a fluid.
    Item,
    /// A recipe.
    Recipe,
}

/// A reference to an item or recipe.
///
/// The page will use this to link to.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
struct Link {
    /// Whether this is an item or a recipe.
    kind: Kind,
    /// The full name of an item's registry, e.g. `minecraft:fluid`. `None` for a recipe.
    registry: Option<String>,
    /// The item's or recipe's id.
    id: String,
    /// Whether it's transitively required (in case of an item) or propagates (in case of a
    /// recipe). `None` before the first analysis.
    live: Option<bool>,
}

impl Link {
    /// A link to `node` in `graph`, with its liveness from `liveness` if there's an
    /// analysis.
    fn to<N: Node>(node: N, graph: &Graph, liveness: Option<&TransitivelyRequired>) -> Self {
        Self {
            kind: N::KIND,
            registry: node.registry(graph).map(str::to_owned),
            id: node.id(graph).to_owned(),
            live: liveness.map(|live| node.is_live(live)),
        }
    }
}

/// An item's or a recipe's index, for code that treats both alike.
trait Node: Copy {
    /// Which of the two it is.
    const KIND: Kind;
    /// The [`Context`] a selector for it is parsed in.
    const CONTEXT: Context;

    /// Every one in `graph`, in index order, so sorted by id.
    fn all(graph: &Graph) -> impl Iterator<Item = Self>;

    /// Its id.
    fn id(self, graph: &Graph) -> &str;

    /// The full name of its registry, for an item. `None` for a recipe.
    fn registry(self, graph: &Graph) -> Option<&str>;

    /// Whether `live` found it transitively required, for an item, or propagating, for a
    /// recipe.
    fn is_live(self, live: &TransitivelyRequired) -> bool;

    /// Whether it matches `selector`, which was parsed in [`Self::CONTEXT`].
    fn matches(self, selector: &Selector, graph: &Graph) -> bool;
}

impl Node for ItemIndex {
    const KIND: Kind = Kind::Item;
    const CONTEXT: Context = Context::Item;

    fn all(graph: &Graph) -> impl Iterator<Item = Self> {
        graph.item_indices()
    }

    fn id(self, graph: &Graph) -> &str {
        graph.item(self).id()
    }

    fn registry(self, graph: &Graph) -> Option<&str> {
        Some(graph.registry(graph.item(self).registry()))
    }

    fn is_live(self, live: &TransitivelyRequired) -> bool {
        live.is_transitively_required(self)
    }

    fn matches(self, selector: &Selector, graph: &Graph) -> bool {
        selector::matches_item(selector, graph, self)
    }
}

impl Node for RecipeIndex {
    const KIND: Kind = Kind::Recipe;
    const CONTEXT: Context = Context::Recipe;

    fn all(graph: &Graph) -> impl Iterator<Item = Self> {
        graph.recipe_indices()
    }

    fn id(self, graph: &Graph) -> &str {
        graph.recipe(self).id()
    }

    fn registry(self, _graph: &Graph) -> Option<&str> {
        None
    }

    fn is_live(self, live: &TransitivelyRequired) -> bool {
        live.is_recipe_transitively_required(self)
    }

    fn matches(self, selector: &Selector, graph: &Graph) -> bool {
        selector::matches_recipe(selector, graph, self)
    }
}

/// The first few of a list of links, and how long the whole list is.
///
/// Mirrored by `Links` in `web/src/session-protocol.ts`.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
struct Links {
    /// How many there are in total.
    total: usize,
    /// The first of them, in order, at most as many as asked for.
    shown: Vec<Link>,
}

/// The latest successful analysis.
///
/// Kept for the explorer, and to diff the next analysis against.
///
/// Only valid for the graph it ran on, so a re-ingest turns it into a [`Snapshot`].
#[derive(Debug)]
struct Analyzed {
    /// The rules the analysis ran with, as the one-element list [`RuleSet::apply`]'s `file`
    /// indexes.
    rule_sets: Vec<RuleSet>,
    /// Which items the rules required directly.
    attrs: NodeAttrs,
    /// Which edges the rules changed.
    edges: EdgeStates,
    /// What ended up transitively required.
    live: TransitivelyRequired,
}

/// One uploaded export, consisting of its files and the graph ingested from them.
///
/// The files stay in WASM so a changed parsing.shears.toml can re-ingest without another
/// upload.
#[derive(Debug)]
#[wasm_bindgen]
pub struct Session {
    /// The wrapper directory the export sat in, empty if there was no wrapper.
    root_directory: String,
    /// The export's files, paths relative to its root.
    files: Vec<RawFile>,
    /// The graph from the latest successful ingest.
    graph: Graph,
    /// The parse report from the latest successful ingest.
    report: ParseReport,
    /// Lookups into `graph`. For the explorer.
    lookups: Lookups,
    /// The latest successful analysis on the current graph.
    analyzed: Option<Analyzed>,
    /// What the latest successful analysis found, if a re-ingest replaced the graph it ran on
    /// since. The next analysis diffs against this, since there's no `analyzed` then.
    before_reingest: Option<Snapshot>,
}

#[wasm_bindgen]
#[expect(
    clippy::missing_const_for_fn,
    reason = "wasm-bindgen exported functions can't be const"
)]
impl Session {
    /// Unpacks `bytes` (a `.zip` or `.tar.zst`), finds the export inside, and ingests it with
    /// `parsing_toml` (parsing.shears.toml's contents).
    ///
    /// # Errors
    ///
    /// If `bytes` isn't a recognized or intact archive, doesn't contain an export, or
    /// `parsing_toml` doesn't parse.
    pub fn open(bytes: &[u8], parsing_toml: &str) -> Result<Self, Error> {
        let unpacked = archive::unpack(bytes).map_err(|error| Error::new(&error))?;
        let (root_directory, files) =
            find_root_directory::strip(unpacked).map_err(|error| Error::new(&error))?;
        Self::ingesting(root_directory, files, parsing_toml)
    }

    /// A session for the export `files`, from the wrapper directory `root_directory`,
    /// ingested with `parsing_toml`.
    ///
    /// # Errors
    ///
    /// If `parsing_toml` doesn't parse.
    fn ingesting(
        root_directory: String,
        files: Vec<RawFile>,
        parsing_toml: &str,
    ) -> Result<Self, Error> {
        let (graph, report) =
            ingest::ingest(&files, parsing_toml).map_err(|error| Error::new(&error))?;
        let lookups = Lookups::build(&graph);
        Ok(Self {
            root_directory,
            files,
            lookups,
            graph,
            report,
            analyzed: None,
            before_reingest: None,
        })
    }

    /// Ingests the same files again with a new `parsing_toml`.
    ///
    /// # Errors
    ///
    /// If `parsing_toml` doesn't parse. The previous graph and report are kept then.
    ///
    /// The latest analysis doesn't apply to the new graph, so it's kept only by id, to diff
    /// the next analysis against.
    pub fn reingest(&mut self, parsing_toml: &str) -> Result<(), Error> {
        let (graph, report) =
            ingest::ingest(&self.files, parsing_toml).map_err(|error| Error::new(&error))?;
        // Without an analysis since the last re-ingest, the snapshot from before that stays.
        if let Some(analyzed) = self.analyzed.take() {
            self.before_reingest = Some(Snapshot::of(&self.graph, &analyzed.live));
        }
        self.lookups = Lookups::build(&graph);
        self.graph = graph;
        self.report = report;
        Ok(())
    }

    /// The wrapper directory the export sat in, empty if there was none.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn root_directory(&self) -> String {
        self.root_directory.clone()
    }

    /// How many files the export has.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// How many items and fluids the graph has.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.graph.items().len()
    }

    /// How many recipes the graph has.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn recipe_count(&self) -> usize {
        self.graph.recipes().len()
    }

    /// The text of the export's file at `path`, e.g. a recipe's JSON.
    ///
    /// Bytes that aren't UTF-8 show up as U+FFFD.
    ///
    /// # Errors
    ///
    /// If the export has no file at `path`.
    pub fn file_text(&self, path: &str) -> Result<String, Error> {
        self.files
            .iter()
            .find(|file| file.path == path)
            .map(|file| String::from_utf8_lossy(&file.bytes).into_owned())
            .ok_or_else(|| Error::new(&format!("no file {path:?} in the export")))
    }

    /// The parse report as JSON (mirrored by `ParseReport` in `web/src/session.ts`).
    ///
    /// # Errors
    ///
    /// Never in practice: the report is plain strings and numbers.
    pub fn report_json(&self) -> Result<String, Error> {
        serde_json::to_string(&self.report).map_err(|error| Error::new(&error))
    }

    /// Applies `rules_toml` to the current graph and works out what's transitively required.
    ///
    /// Diffs the result against the previous successful analysis.
    ///
    /// # Errors
    ///
    /// If `rules_toml` isn't a valid rules file.
    pub fn analyze_json(&mut self, rules_toml: &str) -> Result<String, Error> {
        let rules = RuleSet::parse(rules_toml).map_err(|error| Error::new(&error))?;
        let mut attrs = NodeAttrs::defaults(&self.graph);
        let mut edges = EdgeStates::defaults(&self.graph);
        rules.apply(&self.graph, &mut attrs, &mut edges, 0);
        let live = transitively_required(&self.graph, &attrs, &edges);
        let diff = match (&self.analyzed, &self.before_reingest) {
            (Some(before), _) => Some(Diff::on_graph(&self.graph, &before.live, &live)),
            (None, Some(before)) => Some(Diff::across_graphs(
                before,
                &Snapshot::of(&self.graph, &live),
            )),
            (None, None) => None,
        };
        let analysis = Analysis {
            required_count: attrs.required_items().count(),
            transitively_required_item_count: live.transitively_required_item_count(),
            transitively_required_recipe_count: live.transitively_required_recipe_count(),
            warnings: rules
                .warnings()
                .iter()
                .cloned()
                .chain(rules.warnings_on(&self.graph))
                .collect(),
            diff,
        };
        self.before_reingest = None;
        self.analyzed = Some(Analyzed {
            rule_sets: vec![rules],
            attrs,
            edges,
            live,
        });
        serde_json::to_string(&analysis).map_err(|error| Error::new(&error))
    }
}
