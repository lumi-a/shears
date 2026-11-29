import { createSignal, For, Show } from "solid-js";
import { TomlEditor } from "./TomlEditor";

type Tab = "rules.shears.toml" | "parsing.shears.toml";
const TABS: Tab[] = ["rules.shears.toml", "parsing.shears.toml"];

const RULES_PLACEHOLDER = `# Which items are needed. For example:
#
# [[item]]
# reason = "the pack's goal"
# filter = { id = "gtceu:creative_chest" }
# action = { required = true }`;

// Saves `text` as a file called `name` through the browser's download.
function download(name: string, text: string) {
  const url = URL.createObjectURL(
    new Blob([text], { type: "application/toml" }),
  );
  // What?
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 0);
}

// The editors for rules.shears.toml and parsing.shears.toml.
export function RulesPane(props: {
  rulesToml: string;
  setRulesToml: (value: string) => void;
  parsingToml: string;
  setParsingToml: (value: string) => void;
  // parsing.shears.toml differs from what the current report was ingested with.
  shapesChanged: boolean;
  // rules.shears.toml differs from what the current analysis ran with.
  rulesChanged: boolean;
  busy: boolean;
  // Whether there's an export to analyze.
  canAnalyze: boolean;
  onReingest: () => void;
  onAnalyze: () => void;
}) {
  const [tab, setTab] = createSignal<Tab>("rules.shears.toml");
  const textOf = (name: Tab) =>
    name === "rules.shears.toml" ? props.rulesToml : props.parsingToml;

  // Shared by the buttons and Ctrl+Enter in the editors.
  const canAnalyze = () => !props.busy && props.canAnalyze;
  const canReingest = () => !props.busy && props.shapesChanged;
  const analyze = () => {
    if (canAnalyze()) props.onAnalyze();
  };
  const reingest = () => {
    if (canReingest()) props.onReingest();
  };

  return (
    <div class="rules-pane">
      <div class="tabs" role="tablist" aria-label="Files">
        <For each={TABS}>
          {(name) => (
            <button
              type="button"
              role="tab"
              id={`tab-${name}`}
              aria-selected={tab() === name}
              aria-controls={`panel-${name}`}
              onClick={() => setTab(name)}
            >
              {name}
            </button>
          )}
        </For>
        <button
          type="button"
          class="download"
          onClick={() => download(tab(), textOf(tab()))}
        >
          Download
        </button>
      </div>

      <div class="tab-panels">
        <div
          class="tab-panel"
          role="tabpanel"
          id="panel-rules.shears.toml"
          aria-labelledby="tab-rules.shears.toml"
          hidden={tab() !== "rules.shears.toml"}
        >
          <TomlEditor
            label="rules.shears.toml"
            placeholder={RULES_PLACEHOLDER}
            value={props.rulesToml}
            onChange={(value) => props.setRulesToml(value)}
            onRun={analyze}
          />
        </div>
        <div
          class="tab-panel"
          role="tabpanel"
          id="panel-parsing.shears.toml"
          aria-labelledby="tab-parsing.shears.toml"
          hidden={tab() !== "parsing.shears.toml"}
        >
          <TomlEditor
            label="parsing.shears.toml"
            placeholder="# How to parse recipe types that aren't vanilla. Empty: vanilla recipe types only."
            value={props.parsingToml}
            onChange={(value) => props.setParsingToml(value)}
            onRun={reingest}
          />
        </div>
      </div>

      <div class="rules-actions">
        <Show
          when={tab() === "parsing.shears.toml"}
          fallback={
            <>
              <button
                type="button"
                disabled={!canAnalyze()}
                onClick={analyze}
                title="Shortcut: Ctrl+Enter"
              >
                Analyze
              </button>
              <Show when={props.rulesChanged}>
                <span class="hint">changed since the last analysis</span>
              </Show>
            </>
          }
        >
          <button
            type="button"
            disabled={!canReingest()}
            onClick={reingest}
            title="Shortcut: Ctrl+Enter"
          >
            Re-ingest
          </button>
          <Show when={props.shapesChanged}>
            <span class="hint">changed since the last ingest</span>
          </Show>
        </Show>
      </div>
    </div>
  );
}
