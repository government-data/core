import "./quality.css";
import { createResource, createSignal, For, onCleanup, Show, type Component } from "solid-js";
import {
  lakeApi,
  may,
  me,
  sourcesApi,
  type DatasetOut,
  type DeclaredSource,
  type ListingView,
  type SourceView,
} from "./api";
import {
  databaseOf,
  filterSchemas,
  lakeOnly,
  lakeSchemas,
  matches,
  readsWhat,
  sourceSchemas,
  withDatasets,
  type SchemaNode,
  type TableNode,
} from "./explorer";
import { Branch } from "./Branch";
import { ColumnHistoryHost } from "./ColumnHistory";
import { ConsoleHost, schemaMenu } from "./Console";
import { deleteMenu, DeleteHost } from "./DeleteDialog";
import { RuleDeleteHost } from "./RuleDelete";
import { openMenu, TreeMenuHost } from "./TreeMenu";
import { RunHost } from "./RunDialog";
import { listings, listingsChanged, mappings } from "./explorerCache";
import { DatasetBranch, LakeDatasets } from "./DatasetBranch";
import { ExplorerTable } from "./ExplorerTable";
import { ListingStatus } from "./ListingStatus";
import { MapDialog } from "./MapDialog";
import { LakeIcon, ServerIcon, SourcesNavIcon } from "./NavIcon";
import { declaredMenu, NewSource, SourceActionsHost, sourceMenu } from "./SourceActions";
import { t } from "./i18n";
import { LoadFailed, NoCatalog } from "./Notify";
import { datasetsOrNone, declaredOrNone, sourcesOrNone } from "./explorerLoad";
import { onItsWay } from "./sources";

/** How often a listing on its way is asked again. */
const POLL_MS = 2000;

/** Whether a dataset is kept by the filter: by its name, what it reads or a field. */
const datasetShown = (d: DatasetOut, query: string) =>
  !query.trim() || matches(query, d.name, readsWhat(d), ...d.fields.map((f) => f.field));

/**
 * A database's schemas, each with its tables; a table a dataset reads is
 * that dataset's node, in its place (one per dataset that reads it); those
 * the filter leaves out hidden.
 */
const Schemas: Component<{
  schemas: SchemaNode[];
  /** The schemas and `schema.table`s the filter keeps by their names. */
  shown: Set<string>;
  source?: string;
  datasets: DatasetOut[];
  query: string;
  pipelines: boolean;
  onMap?: (table: string) => void;
}> = (props) => {
  const byName = (name: string) => props.datasets.find((d) => d.name === name);
  // A source's table no dataset reads shows only when the filter asks for
  // it (to map it); the tree is the datasets'.
  const tableShown = (schema: string, table: TableNode) =>
    (props.shown.has(`${schema}.${table.name}`) &&
      (!props.source || table.datasets.length > 0 || !!props.query.trim())) ||
    table.datasets.some((n) => {
      const d = byName(n);
      return !!d && !!props.query.trim() && datasetShown(d, props.query);
    });
  return (
    <For each={props.schemas}>
      {(schema) => (
        <Branch
          id={`${props.source ?? ""}/${schema.name}`}
          hidden={!schema.tables.some((t) => tableShown(schema.name, t))}
          class="qd-tree-schema"
          open={!!props.query.trim()}
          onMenu={(e) =>
            !props.source &&
            openMenu(e, [
              ...schemaMenu(schema.name, schema.tables),
              ...deleteMenu({ namespace: schema.name, tables: schema.tables.length }),
            ])
          }
          label={<span class="qd-mono">{schema.name || "—"}</span>}
        >
          {() => (
            <For each={schema.tables}>
              {(table) => (
                <Show
                  when={table.datasets.length && props.source}
                  fallback={
                    <ExplorerTable
                      table={table}
                      source={props.source}
                      hidden={!tableShown(schema.name, table)}
                      datasets={props.datasets}
                      onMap={props.onMap}
                    />
                  }
                >
                  <For each={table.datasets}>
                    {(name) => (
                      <Show when={byName(name)}>
                        {(d) => (
                          <Show
                            when={datasetShown(d(), props.query) || tableShown(schema.name, table)}
                          >
                            <DatasetBranch dataset={d()} pipelines={props.pipelines} inPlace />
                          </Show>
                        )}
                      </Show>
                    )}
                  </For>
                </Show>
              )}
            </For>
          )}
        </Branch>
      )}
    </For>
  );
};

/** The tables a listing has, kept by the filter, as `schema` and `schema.table`. */
const keptBy = (schemas: SchemaNode[], query: string) =>
  new Set(
    filterSchemas(schemas, query).flatMap((s) => [
      s.name,
      ...s.tables.map((t) => `${s.name}.${t.name}`),
    ]),
  );

/**
 * A server of the lake (decision 0043): its listing, asked for when opened
 * and again while it is on its way; its database, schemas and tables, each
 * dataset in place of the table it reads. Its menu lists it again, edits or
 * deletes it.
 */
const ServerBranch: Component<{
  source: SourceView;
  datasets: DatasetOut[];
  query: string;
  manages: boolean;
  pipelines: boolean;
  onMap: (table: string) => void;
  onChanged: () => void;
}> = (props) => {
  const [refused, setRefused] = createSignal(false);
  const again = async () => {
    setRefused(false);
    try {
      await sourcesApi.listTables(props.source.name);
      listingsChanged();
    } catch {
      setRefused(true);
    }
  };
  const mine = () => props.datasets.filter((d) => d.from?.source === props.source.name);
  return (
    <Branch
      id={props.source.name}
      class="qd-tree-source"
      open={!!props.query.trim() && mine().some((d) => datasetShown(d, props.query))}
      onMenu={(e) =>
        openMenu(
          e,
          sourceMenu(props.source, props.manages, () => void again(), props.onChanged),
        )
      }
      menuButton={props.manages}
      label={
        <span>
          <span class="qd-tree-icon">
            <ServerIcon size={14} />
          </span>
          {props.source.name}
        </span>
      }
    >
      {() => {
        const [listing, { refetch }] = createResource(listings, () =>
          sourcesApi.tables(props.source.name),
        );
        const timer = setInterval(() => onItsWay(listing()) && void refetch(), POLL_MS);
        onCleanup(() => clearInterval(timer));
        const schemas = () =>
          withDatasets(
            listing() ? sourceSchemas(props.source.name, listing()!, props.datasets) : [],
            props.source.name,
            props.datasets,
          );
        const tree = () => (
          <Schemas
            schemas={schemas()}
            shown={keptBy(schemas(), props.query)}
            source={props.source.name}
            datasets={props.datasets}
            query={props.query}
            pipelines={props.pipelines}
            onMap={props.onMap}
          />
        );
        const database = databaseOf(props.source.fields);
        return (
          <>
            <li class="qd-tree-note">
              <LoadFailed when={listing.error} />
              <Show when={listing()}>{(l) => <ListingStatus listing={l()} />}</Show>
              <Show when={refused()}>
                <p class="qd-error">{t("quality:sources.tables.refused")}</p>
              </Show>
            </li>
            <Show when={database} fallback={tree()}>
              {(db) => (
                <Branch
                  id={`${props.source.name}/+database`}
                  class="qd-tree-schema"
                  open
                  label={
                    <span>
                      <span class="qd-tree-icon">
                        <SourcesNavIcon size={14} />
                      </span>
                      <span class="qd-mono">{db()}</span>
                    </span>
                  }
                >
                  {tree}
                </Branch>
              )}
            </Show>
          </>
        );
      }}
    </Branch>
  );
};

/**
 * A source the configuration declares and no one has saved (sdk decision
 * 0025): marked without credentials; its menu writes them.
 */
const DeclaredBranch: Component<{ source: DeclaredSource; onChanged: () => void }> = (props) => (
  <Branch
    id={`declared/${props.source.name}`}
    class="qd-tree-source qd-tree-declared"
    onMenu={(e) => openMenu(e, declaredMenu(props.source, props.onChanged))}
    menuButton
    label={
      <span>
        <span class="qd-tree-icon">
          <ServerIcon size={14} />
        </span>
        {props.source.name}
        <span class="qd-pill">{t("quality:sources.declared")}</span>
      </span>
    }
  >
    {() => (
      <li class="qd-tree-note">
        <p class="qd-muted">
          {t("quality:sources.declaredNote", { version: props.source.version })}
        </p>
      </li>
    )}
  </Branch>
);

/**
 * The lake's own (decision 0049): the tables of the lake no dataset reads,
 * to map, and the datasets read from no source; shown only when there is
 * one of either.
 */
const LakeOwn: Component<{
  listing?: ListingView;
  datasets: DatasetOut[];
  query: string;
  manages: boolean;
  pipelines: boolean;
}> = (props) => {
  const schemas = () => (props.listing ? lakeSchemas(props.listing, props.datasets) : []);
  const own = () => lakeOnly(props.datasets);
  return (
    <Show when={schemas().length || own().length}>
      <Branch
        id="lake/+own"
        class="qd-tree-source"
        open={!!props.query.trim()}
        onMenu={(e) =>
          props.manages &&
          openMenu(e, [
            {
              label: t("quality:explorer.listAgain"),
              run: () => void lakeApi.listTables().then(listingsChanged, () => undefined),
            },
          ])
        }
        label={
          <span>
            <span class="qd-tree-icon">
              <LakeIcon size={14} />
            </span>
            {t("quality:explorer.lakeOwn")}
          </span>
        }
      >
        {() => (
          <>
            <Show when={props.listing}>
              {(l) => (
                <li class="qd-tree-note">
                  <ListingStatus listing={l()} />
                </li>
              )}
            </Show>
            <Schemas
              schemas={schemas()}
              shown={keptBy(schemas(), props.query)}
              datasets={props.datasets}
              query={props.query}
              pipelines={props.pipelines}
            />
            <LakeDatasets datasets={own()} query={props.query} pipelines={props.pipelines} />
          </>
        )}
      </Branch>
    </Show>
  );
};

/**
 * The explorer (decisions 0043 and 0049), the quality panel in the
 * sidebar: the lake, holding every server browsed as a database client
 * shows it, down to each table; a table a dataset reads is that dataset,
 * with its fields and the rules that read them, its runs and schedules in
 * its menu; and the lake's own tables and datasets apart. Kept as the
 * pages change.
 */
export const Explorer: Component = () => {
  const [sources, { refetch: refetchSources }] = createResource(sourcesOrNone);
  const [catalogMissing, setCatalogMissing] = createSignal(false);
  const [asked] = createResource(mappings, () => datasetsOrNone(setCatalogMissing));
  // The last answer while it is asked again (a table mapped): the tree stays.
  const datasets = () => asked.latest;
  const [who] = createResource(me);
  const [query, setQuery] = createSignal("");
  const [mapping, setMapping] = createSignal<{ source: string; table: string }>();
  const manages = () => may(who(), "quality:ManageSources");
  const pipelines = () => may(who(), "quality:ViewPipelines");
  // Asked only of whoever may write their credentials.
  const [declared, { refetch: refetchDeclared }] = createResource(
    () => manages() || undefined,
    declaredOrNone,
  );
  const changed = () => {
    void refetchSources();
    void refetchDeclared();
  };
  const [lake] = createResource(listings, () => lakeApi.tables().catch(() => undefined));

  return (
    <div class="qd-explorer">
      <ColumnHistoryHost />
      <ConsoleHost />
      <DeleteHost />
      <RuleDeleteHost />
      <TreeMenuHost />
      <RunHost />
      <SourceActionsHost />
      <NewSource
        manages={manages()}
        campaigns={may(who(), "quality:ViewRules")}
        onSaved={changed}
      />
      <input
        class="qd-explorer__filter"
        type="search"
        autocomplete="off"
        placeholder={t("quality:explorer.filter")}
        aria-label={t("quality:explorer.filter")}
        value={query()}
        onInput={(e) => setQuery(e.currentTarget.value)}
      />
      <LoadFailed when={sources.error || asked.error} />
      <Show when={catalogMissing()}>
        <NoCatalog />
      </Show>
      <Show when={sources() && datasets()}>
        <ul class="qd-tree" role="tree" aria-label={t("quality:explorer.title")}>
          <Branch
            id="lake"
            class="qd-tree-source qd-tree-lake"
            open
            label={
              <span>
                <span class="qd-tree-icon">
                  <LakeIcon size={14} />
                </span>
                {t("quality:explorer.lake")}
              </span>
            }
          >
            {() => (
              <>
                <For each={sources()}>
                  {(source) => (
                    <ServerBranch
                      source={source}
                      datasets={datasets()!}
                      query={query()}
                      manages={manages()}
                      pipelines={pipelines()}
                      onMap={(table) => setMapping({ source: source.name, table })}
                      onChanged={changed}
                    />
                  )}
                </For>
                <For each={declared() ?? []}>
                  {(source) => <DeclaredBranch source={source} onChanged={changed} />}
                </For>
                <LakeOwn
                  listing={lake()}
                  datasets={datasets()!}
                  query={query()}
                  manages={manages()}
                  pipelines={pipelines()}
                />
              </>
            )}
          </Branch>
        </ul>
      </Show>
      <Show when={mapping()}>
        {(m) => (
          <MapDialog source={m().source} table={m().table} onClose={() => setMapping(undefined)} />
        )}
      </Show>
    </div>
  );
};
