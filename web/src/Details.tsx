import { For, Show, type ParentProps } from "solid-js";
import type { ItemDetail, Link, Links, RecipeDetail, WhyStep } from "./session";

// What the Explorer shows details of. An item is its registry and its id.
export type Target = Pick<Link, "kind" | "registry" | "id">;

// How the details reach back into the Explorer.
export interface Navigation {
  // Shows `target`'s details.
  open: (target: Target) => void;
  // Searches for `query`.
  search: (query: string) => void;
  // Shows every list of the current details in full, up to `total` entries.
  showAll: (total: number) => void;
  // Shows the export's file at `path`.
  showFile: (path: string) => void;
}

// The last entry of a list that's been cut off.
// Specifies how many more there are and a button to show them all.
export function ShowAll(props: { hidden: number; onClick: () => void }) {
  return (
    <Show when={props.hidden > 0}>
      <li class="more">
        and {props.hidden.toLocaleString()} more.{" "}
        <button type="button" class="link" onClick={() => props.onClick()}>
          Show all
        </button>
      </li>
    </Show>
  );
}

// A registry's name to show: vanilla's without their minecraft: namespace,
// e.g. item and fluid, others in full. Selectors still need the full name.
export function registryLabel(registry: string) {
  return registry.startsWith("minecraft:")
    ? registry.slice("minecraft:".length)
    : registry;
}

// An item or recipe id, coloured and underlined by which of the two it is.
// This is struck through if the latest analysis found it not needed. Hovering
// shows its registry (or that it's a recipe) and its id.
export function LinkText(props: { link: Link }) {
  const kind = () =>
    props.link.registry === null
      ? "recipe"
      : registryLabel(props.link.registry);
  return (
    <span
      classList={{ dead: props.link.live === false }}
      title={`${kind()} ${props.link.id}`}
    >
      <span class={`link-text ${props.link.kind}`}>{props.link.id}</span>
    </span>
  );
}

// A tag id, marked like LinkText's ids but with a leading #.
export function TagText(props: { id: string }) {
  return <span class="link-text tag">#{props.id}</span>;
}

const percent = (chance: number) => `${Math.round(chance * 1000) / 10}%`;

// Whether the latest analysis found it needed, in words.
function Liveness(props: { live: boolean; needed: string }) {
  return (
    <span classList={{ dead: !props.live }}>
      {props.live ? props.needed : `Not ${props.needed.toLowerCase()}`}
    </span>
  );
}

// A step of why an item's needed as what it lists: the recipe and what it
// makes, or the rule's reason.
const entriesOf = (step: WhyStep): (Link | string)[] =>
  "via" in step ? [step.via.recipe, step.via.output] : [step.required];

// A clickable id, opening that item's or recipe's details.
function LinkButton(props: { link: Link; navigation: Navigation }) {
  return (
    <button
      type="button"
      class="link"
      onClick={() =>
        props.navigation.open({
          kind: props.link.kind,
          registry: props.link.registry,
          id: props.link.id,
        })
      }
    >
      <LinkText link={props.link} />
    </button>
  );
}

// The links of a list the Session cut off and a button to fetch the rest.
function LinkItems(props: { links: Links; navigation: Navigation }) {
  return (
    <>
      <For each={props.links.shown}>
        {(link) => (
          <li>
            <LinkButton link={link} navigation={props.navigation} />
          </li>
        )}
      </For>
      <ShowAll
        hidden={props.links.total - props.links.shown.length}
        onClick={() => props.navigation.showAll(props.links.total)}
      />
    </>
  );
}

// A part of the details that can be collapsed, open to begin with. `count` is
// how many entries it has, if that's worth showing. It goes first, like the
// report's.
function Section(props: ParentProps<{ title: string; count?: number }>) {
  return (
    <details class="detail-section" open>
      <summary>
        <Show when={props.count !== undefined}>
          <span class="count">{props.count?.toLocaleString()}</span>
        </Show>
        <span class="label">{props.title}</span>
      </summary>
      {props.children}
    </details>
  );
}

// A capped list of links, with how many there are in its summary.
function LinkList(props: {
  title: string;
  links: Links;
  navigation: Navigation;
}) {
  return (
    <Section title={props.title} count={props.links.total}>
      <ul class="links">
        <LinkItems links={props.links} navigation={props.navigation} />
      </ul>
    </Section>
  );
}

export function ItemDetailView(props: {
  detail: ItemDetail;
  navigation: Navigation;
}) {
  const why = () => props.detail.why.flatMap(entriesOf);
  return (
    <>
      <h3 class="detail-title item">
        {props.detail.id}{" "}
        <span class="detail-kind">{registryLabel(props.detail.registry)}</span>
      </h3>
      <Show when={props.detail.class}>
        {(javaClass) => (
          <p>
            <button
              type="button"
              class="link"
              title="Search for entries of this class"
              onClick={() =>
                props.navigation.search(`{ class = "${javaClass()}" }`)
              }
            >
              <span class="java-class">{javaClass()}</span>
            </button>
          </p>
        )}
      </Show>
      <Show when={props.detail.live !== null}>
        <p>
          <Liveness live={props.detail.live === true} needed="Needed" />
          <Show when={props.detail.required}>
            {(cause) => <>, required directly by {cause()}</>}
          </Show>
        </p>
      </Show>

      <Show when={props.detail.why.length > 0}>
        <Section title="Why it's needed">
          {/* The item itself, then each recipe it's an input of and what that
              makes, up to the rule requiring the last one. */}
          <ol class="why">
            <li class="why-start">{props.detail.id}</li>
            <For each={why()}>
              {(entry) => (
                <li>
                  <span class="hint" aria-hidden="true">
                    ↳{" "}
                  </span>
                  {typeof entry === "string" ? (
                    entry
                  ) : (
                    <LinkButton link={entry} navigation={props.navigation} />
                  )}
                </li>
              )}
            </For>
          </ol>
        </Section>
      </Show>

      <Show when={props.detail.tags.length > 0}>
        <Section title="Tags" count={props.detail.tags.length}>
          <ul class="links">
            <For each={props.detail.tags}>
              {(tag) => (
                <li>
                  <button
                    type="button"
                    class="link"
                    title="Search for items with this tag"
                    onClick={() =>
                      props.navigation.search(
                        `{ registry = "${props.detail.registry}", tag = "${tag}" }`,
                      )
                    }
                  >
                    <TagText id={tag} />
                  </button>
                </li>
              )}
            </For>
          </ul>
        </Section>
      </Show>

      <LinkList
        title="Producers"
        links={props.detail.produced_by}
        navigation={props.navigation}
      />
      <LinkList
        title="Consumers"
        links={props.detail.used_in}
        navigation={props.navigation}
      />
    </>
  );
}

export function RecipeDetailView(props: {
  detail: RecipeDetail;
  navigation: Navigation;
}) {
  const recipeType = () => props.detail.recipe_type;
  return (
    <>
      <h3 class="detail-title recipe">
        {props.detail.id} <span class="detail-kind">recipe</span>
      </h3>
      <Show when={props.detail.live !== null}>
        <p>
          <Liveness live={props.detail.live === true} needed="Useful" />
        </p>
      </Show>
      <p>
        <button
          type="button"
          class="link"
          title="Search for recipes of this type"
          onClick={() =>
            props.navigation.search(`{ type = "${recipeType()}" }`)
          }
        >
          {recipeType()}
        </button>
        <Show when={props.detail.eu_per_tick}>
          {(eu) => <>, {eu().toLocaleString()} EU/t</>}
        </Show>
        <Show when={props.detail.ticks}>
          {(ticks) => <>, {(ticks() / 20).toLocaleString()} s</>}
        </Show>
        <Show when={props.detail.file}>
          {(file) => (
            <>
              {" · "}
              <button
                type="button"
                class="link"
                title={`Show ${file()}`}
                onClick={() => props.navigation.showFile(file())}
              >
                JSON
              </button>
            </>
          )}
        </Show>
      </p>

      <Section title="Inputs" count={props.detail.inputs.length}>
        <ul class="slots">
          <For each={props.detail.inputs}>
            {(slot) => {
              // The only item that fits, if there's no tag either. That one
              // goes on the slot's own line, like an output.
              const single = () =>
                slot.tag === null && slot.members.total === 1
                  ? slot.members.shown[0]
                  : undefined;
              return (
                <li>
                  {slot.count.toLocaleString()}×
                  <Show when={single()}>
                    {(link) => (
                      <>
                        {" "}
                        <LinkButton
                          link={link()}
                          navigation={props.navigation}
                        />
                      </>
                    )}
                  </Show>
                  <Show when={slot.tag}>{(tag) => <> #{tag()}</>}</Show>
                  <Show when={slot.chance >= 0 && slot.chance < 1}>
                    <span class="hint"> ({percent(slot.chance)})</span>
                  </Show>
                  <Show when={single() === undefined}>
                    <ul class="links">
                      <LinkItems
                        links={slot.members}
                        navigation={props.navigation}
                      />
                    </ul>
                  </Show>
                </li>
              );
            }}
          </For>
        </ul>
      </Section>

      <Section title="Outputs" count={props.detail.outputs.length}>
        <ul class="slots">
          <For each={props.detail.outputs}>
            {(output) => (
              <li>
                {output.count.toLocaleString()}×{" "}
                <LinkButton link={output.item} navigation={props.navigation} />
                <Show when={output.chance < 1}>
                  <span class="hint"> ({percent(output.chance)})</span>
                </Show>
                <Show
                  when={output.edge !== null && output.edge !== "propagate"}
                >
                  <span class="hint">
                    {" "}
                    {output.edge}, by {output.edge_cause}
                  </span>
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Section>
    </>
  );
}
