// The page's handle on the Session living in session.worker.ts.
//
// Every call is a message to the worker and answered in order.

import type {
  Analysis,
  ItemDetail,
  Kind,
  SearchResults,
  RecipeDetail,
  RequestBody,
  Response,
  Results,
  SessionInfo,
} from "./session-protocol";

export type {
  About,
  Analysis,
  AnalysisDiff,
  Diagnostic,
  ItemDetail,
  ItemRef,
  Link,
  LinkKind,
  Links,
  SearchResults,
  RecipeDetail,
  WhyStep,
  ParseReport,
  SessionInfo,
} from "./session-protocol";

interface Pending {
  resolve: (result: Results[Kind]) => void;
  reject: (error: Error) => void;
}

export class SessionClient {
  #worker = new Worker(new URL("./session.worker.ts", import.meta.url), {
    type: "module",
  });
  #nextSeq = 0;
  #pending = new Map<number, Pending>();

  constructor() {
    this.#worker.onmessage = (event: MessageEvent<Response>) => {
      const response = event.data;
      const pending = this.#pending.get(response.seq);
      this.#pending.delete(response.seq);
      if (response.ok) {
        pending?.resolve(response.result);
      } else {
        pending?.reject(new Error(response.error));
      }
    };
    // Only for failures outside a request's own try/catch, e.g. the worker
    // script not loading at all. Fail everything waiting.
    this.#worker.onerror = (event) => {
      for (const pending of this.#pending.values()) {
        pending.reject(new Error(event.message || "the worker failed"));
      }
      this.#pending.clear();
    };
  }

  // Uploads an export archive and ingests it with parsingToml (parsing.shears.toml).
  // Replaces the current session only if this succeeds.
  async open(archive: Blob, parsingToml: string): Promise<SessionInfo> {
    const bytes = await archive.arrayBuffer();
    // Transferred (not copied) because the page doesn't need the bytes afterwards.
    return this.#send({ kind: "open", bytes, parsingToml }, [bytes]);
  }

  // Ingests the current export again with a new parsing.shears.toml. Keeps the old
  // result if parsingToml doesn't parse.
  reingest(parsingToml: string): Promise<SessionInfo> {
    return this.#send({ kind: "reingest", parsingToml });
  }

  // Applies rulesToml (rules.shears.toml) to the current graph. Fails if it doesn't
  // parse.
  analyze(rulesToml: string): Promise<Analysis> {
    return this.#send({ kind: "analyze", rulesToml });
  }

  // The items and recipes matching `query`.
  //
  // A selector like a rule's filter or an id /regex/, plain text matched
  // fuzzily, or text and a filter together, the text ranking the filter's.
  // Lists only the kinds asked for, at most `limit` of them.
  search(
    query: string,
    items: boolean,
    recipes: boolean,
    limit: number,
  ): Promise<SearchResults> {
    return this.#send({ kind: "search", query, items, recipes, limit });
  }

  // Everything about the item `id` in `registry` (its full name, e.g.
  // minecraft:fluid). Each list cuts off after `limit`.
  item(registry: string, id: string, limit: number): Promise<ItemDetail> {
    return this.#send({ kind: "item", registry, id, limit });
  }

  // Everything about one recipe, each slot's members cut off after `limit`.
  recipe(id: string, limit: number): Promise<RecipeDetail> {
    return this.#send({ kind: "recipe", id, limit });
  }

  // The text of the export's file at `path`, e.g. a recipe's JSON.
  fileText(path: string): Promise<string> {
    return this.#send({ kind: "file", path });
  }

  // The worker answers a request of kind K with Results[K]. TypeScript can't
  // see that across postMessage, hence the cast.
  #send<K extends Kind>(
    body: Extract<RequestBody, { kind: K }>,
    transfer: Transferable[] = [],
  ): Promise<Results[K]> {
    const seq = this.#nextSeq++;
    return new Promise<Results[K]>((resolve, reject) => {
      this.#pending.set(seq, {
        resolve: resolve as (result: Results[Kind]) => void,
        reject,
      });
      this.#worker.postMessage({ ...body, seq }, transfer);
    });
  }
}
