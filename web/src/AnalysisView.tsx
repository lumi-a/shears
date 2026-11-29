import { For, Show } from "solid-js";
import { CappedList, LazyDetails, OpenButton } from "./ParseReportView";
import type { Target } from "./Details";
import type { Analysis, AnalysisDiff, ItemRef } from "./session";

// What Analysis found or why rules.shears.toml didn't parse.
export interface AnalysisResult {
  // The rules.shears.toml this ran with.
  rulesToml: string;
  // Exactly one of these is set.
  analysis?: Analysis;
  error?: string;
}

const count = (value: number) => value.toLocaleString();

const percent = (part: number, whole: number) =>
  whole === 0 ? "" : ` (${((100 * part) / whole).toFixed(1)}%)`;

const itemTarget = (item: ItemRef): Target => ({ kind: "item", ...item });
const recipeTarget = (id: string): Target => ({
  kind: "recipe",
  registry: null,
  id,
});

// What changed since the previous analysis, one expandable list per kind of change.
// Kinds that didn't change are left out.
function DiffView(props: {
  diff: AnalysisDiff;
  open: (target: Target) => void;
}) {
  const changes = () =>
    [
      {
        sign: "+",
        label: "items newly required",
        targets: props.diff.items_added.map(itemTarget),
      },
      {
        sign: "−",
        label: "items no longer required",
        targets: props.diff.items_removed.map(itemTarget),
      },
      {
        sign: "+",
        label: "recipes newly useful",
        targets: props.diff.recipes_added.map(recipeTarget),
      },
      {
        sign: "−",
        label: "recipes no longer useful",
        targets: props.diff.recipes_removed.map(recipeTarget),
      },
    ].filter((change) => change.targets.length > 0);

  return (
    <>
      <h4>Compared to previous analysis</h4>
      <Show
        when={changes().length > 0}
        fallback={<p class="hint">No change.</p>}
      >
        <For each={changes()}>
          {(change) => (
            <LazyDetails
              summary={
                <>
                  <span class="count">
                    {change.sign}
                    {count(change.targets.length)}
                  </span>
                  <span class="label">{change.label}</span>
                </>
              }
            >
              <CappedList items={change.targets}>
                {(target) => <OpenButton target={target} open={props.open} />}
              </CappedList>
            </LazyDetails>
          )}
        </For>
      </Show>
    </>
  );
}

export function AnalysisView(props: {
  result: AnalysisResult | undefined;
  itemCount: number;
  recipeCount: number;
  // Opens an item or recipe in the Explorer.
  open: (target: Target) => void;
}) {
  return (
    <section class="analysis">
      <h3>Analysis</h3>
      <Show when={props.result === undefined}>
        <p class="hint">
          First write rules in rules.shears.toml, then press Analyze.
        </p>
      </Show>
      <Show when={props.result?.error}>
        {(error) => <pre class="error">{error()}</pre>}
      </Show>
      <Show when={props.result?.analysis}>
        {(analysis) => (
          <>
            <ul>
              <li>
                {count(analysis().required_count)} of {count(props.itemCount)}{" "}
                items directly required{" "}
                {percent(analysis().required_count, props.itemCount)}
              </li>
              <li>
                {count(analysis().transitively_required_item_count)} of{" "}
                {count(props.itemCount)} items transitively required
                {percent(
                  analysis().transitively_required_item_count,
                  props.itemCount,
                )}
              </li>
              <li>
                {count(analysis().transitively_required_recipe_count)} of{" "}
                {count(props.recipeCount)} recipes useful
                {percent(
                  analysis().transitively_required_recipe_count,
                  props.recipeCount,
                )}
              </li>
            </ul>
            <Show when={analysis().warnings.length > 0}>
              <h4>Warnings</h4>
              <ul>
                <For each={analysis().warnings}>
                  {(warning) => <li>{warning}</li>}
                </For>
              </ul>
            </Show>
            <Show when={analysis().diff}>
              {(diff) => <DiffView diff={diff()} open={props.open} />}
            </Show>
          </>
        )}
      </Show>
    </section>
  );
}
