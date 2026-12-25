// What the explorer lists, as one flat list of visible rows (the desktop's sidebar tree).
import type { Column, ConnectionProfile, Schema, Table, TableKind } from "@protocol";
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { useConnections } from "./connections";
import { isDeclared, isReadOnly } from "./form";
import { useLayout } from "./layout";
import { useWorkspace, schemasOf, type DatabaseNode } from "./workspace";

export type NodeKind =
  | "instance"
  | "database"
  | "schema"
  | "group"
  | "table"
  | "column"
  | "message";

export interface TreeNode {
  key: string;
  kind: NodeKind;
  level: number;
  label: string;
  /** Muted text after the label. */
  detail?: string;
  /** `null`: it cannot be expanded. */
  expanded: boolean | null;
  posinset: number;
  setsize: number;
  connection: string;
  session?: number;
  database?: DatabaseNode;
  schema?: string;
  table?: Table;
  tableKind?: TableKind;
  column?: Column;
  primary?: boolean;
  /** For a message: what clicking it does. */
  action?: "open-database" | "retry-database" | "retry-schema";
  tone?: "error" | "loading" | "link";
}

export function placeOf(profile: ConnectionProfile): string {
  if (profile.driver_kind === "sqlite") return profile.database?.split(/[\\/]/).pop() ?? "";
  return profile.port === null ? profile.host : `${profile.host}:${profile.port}`;
}

type Entry = { node: Omit<TreeNode, "posinset" | "setsize" | "level">; children?: () => Entry[] };

export const useExplorer = defineStore("explorer", () => {
  const filter = ref("");
  /** What the user opened or closed, over the defaults. */
  const toggled = ref(new Map<string, boolean>());
  const selected = ref<string | null>(null);

  const isExpanded = (key: string, byDefault: boolean) => toggled.value.get(key) ?? byDefault;

  const nodes = computed<TreeNode[]>(() => {
    const workspace = useWorkspace();
    const layout = useLayout();
    const connections = useConnections();
    const needle = filter.value.trim().toLowerCase();
    const matches = (t: Table) => !needle || t.name.toLowerCase().includes(needle);

    const message = (
      key: string,
      connection: string,
      label: string,
      extra: Partial<TreeNode> = {},
    ): Entry => ({ node: { key, kind: "message", label, connection, expanded: null, ...extra } });

    const tableEntry = (
      connection: string,
      session: number,
      schema: string,
      table: Table,
    ): Entry => {
      const key = `t:${connection}:${session}:${schema}:${table.name}`;
      const expanded = isExpanded(key, false);
      return {
        node: {
          key,
          kind: "table",
          label: table.name,
          expanded: table.columns.length ? expanded : null,
          connection,
          session,
          schema,
          table,
          tableKind: table.kind,
        },
        children: () =>
          table.columns.map((column) => ({
            node: {
              key: `${key}:${column.name}`,
              kind: "column",
              label: column.name,
              detail: column.nullable ? column.data_type : `${column.data_type} not null`,
              expanded: null,
              connection,
              column,
              primary: table.primary_key.includes(column.name),
            },
          })),
      };
    };

    /** The "Tables" and "Views" of one schema. */
    const groups = (connection: string, session: number, schema: Schema): Entry[] =>
      (["Table", "View"] as const).flatMap((kind) => {
        const tables = schema.tables.filter((t) => t.kind === kind && matches(t));
        if (kind === "View" && !tables.length) return [];
        const key = `g:${connection}:${session}:${schema.name}:${kind}`;
        const expanded = isExpanded(key, kind === "Table" || !!needle);
        return [
          {
            node: {
              key,
              kind: "group" as const,
              label: kind === "Table" ? "Tables" : "Views",
              detail: String(tables.length),
              expanded,
              connection,
              session,
              schema: schema.name,
            },
            children: () => tables.map((t) => tableEntry(connection, session, schema.name, t)),
          },
        ];
      });

    const schemaEntries = (connection: string, session: number, schemas: Schema[]): Entry[] =>
      schemas
        .filter((s) => !needle || s.tables.some(matches))
        .map((schema) => {
          const key = `s:${connection}:${session}:${schema.name}`;
          return {
            node: {
              key,
              kind: "schema" as const,
              label: schema.name,
              expanded: isExpanded(key, schemas.length <= 3 || !!needle),
              connection,
              session,
              schema: schema.name,
            },
            children: () => groups(connection, session, schema),
          };
        });

    const databaseBody = (connection: string, database: DatabaseNode): Entry[] => {
      const key = `m:${connection}:${database.name}`;
      const state = database.state;
      switch (state.kind) {
        case "closed":
          return database.accessible
            ? [message(key, connection, "Open", { action: "open-database", tone: "link", database })]
            : [message(key, connection, "You may not open this database.")];
        case "opening":
          return [message(key, connection, "Opening...", { tone: "loading" })];
        case "loading":
          return [message(key, connection, "Loading schema...", { tone: "loading" })];
        case "failed":
          return [
            message(key, connection, state.error, { tone: "error" }),
            message(`${key}:retry`, connection, "Retry", {
              action: "retry-database",
              tone: "link",
              database,
            }),
          ];
        case "ready": {
          const session = database.session;
          if (session === null) return [];
          if (database.schemas.every((s) => !s.tables.length)) {
            return [message(key, connection, "No tables.")];
          }
          // A shared engine's database is the schema: no level in between.
          return workspace.modelOf(connection) === "Shared"
            ? database.schemas.flatMap((s) => groups(connection, session, s))
            : schemaEntries(connection, session, database.schemas);
        }
      }
    };

    const databaseEntry = (connection: string, database: DatabaseNode): Entry => {
      const key = `d:${connection}:${database.name}`;
      const current = workspace.selectedTab();
      const isCurrent = current?.connection === connection && current.database === database.name;
      const byDefault = database.state.kind !== "closed" && (isCurrent || !!needle);
      return {
        node: {
          key,
          kind: "database",
          label: database.name,
          detail: !database.accessible ? "no access" : database.system ? "system" : "",
          expanded: isExpanded(key, byDefault),
          connection,
          database,
        },
        children: () => databaseBody(connection, database),
      };
    };

    const instanceBody = (connection: string): Entry[] => {
      const databases = layout.explorerDatabases(connection);
      if (databases) {
        if (!databases.length) return [message(`m:${connection}`, connection, "No databases shown.")];
        return databases
          .filter(
            (d) =>
              !needle ||
              d.name.toLowerCase().includes(needle) ||
              d.schemas.some((s) => s.tables.some(matches)),
          )
          .map((d) => databaseEntry(connection, d));
      }
      const open = workspace.sessionsOf(connection)[0];
      if (!open) return [];
      const key = `m:${connection}`;
      switch (open.schema.kind) {
        case "loading":
          return [message(key, connection, "Loading schema...", { tone: "loading" })];
        case "failed":
          return [
            message(key, connection, open.schema.error, { tone: "error" }),
            message(`${key}:retry`, connection, "Retry", {
              action: "retry-schema",
              tone: "link",
              session: open.session,
            }),
          ];
        case "ready": {
          // Where databases are isolated, the visibility choice is about them, not about the
          // schemas of one.
          const isolated = workspace.modelOf(connection) === "Isolated";
          const shown = schemasOf(open.schema.value).filter(
            (s) => isolated || layout.isDatabaseVisible(connection, s.name),
          );
          return schemaEntries(connection, open.session, shown);
        }
      }
    };

    const instances: Entry[] = connections.list.map((profile) => {
      const open = workspace.isOpen(profile.id);
      const key = `i:${profile.id}`;
      const status = open
        ? placeOf(profile) || profile.driver_kind
        : connections.connecting.has(profile.id)
          ? "Connecting..."
          : `${profile.driver_kind} · Disconnected`;
      const marks = [isReadOnly(profile) ? "read-only" : "", isDeclared(profile) ? "declared" : ""]
        .filter(Boolean)
        .join(", ");
      return {
        node: {
          key,
          kind: "instance",
          label: marks ? `${profile.name} (${marks})` : profile.name,
          detail: status,
          expanded: open ? isExpanded(key, true) : null,
          connection: profile.id,
          session: workspace.sessionsOf(profile.id)[0]?.session,
        },
        children: () => instanceBody(profile.id),
      };
    });

    const out: TreeNode[] = [];
    const walk = (entries: Entry[], level: number) => {
      entries.forEach(({ node, children }, index) => {
        out.push({ ...node, level, posinset: index + 1, setsize: entries.length });
        if (node.expanded && children) walk(children(), level + 1);
      });
    };
    walk(instances, 1);
    return out;
  });

  function setExpanded(node: TreeNode, expanded: boolean): void {
    if (node.expanded === null || node.expanded === expanded) return;
    toggled.value.set(node.key, expanded);
    // Expanding a database that is not open opens it.
    const database = node.database;
    if (expanded && node.kind === "database" && database?.state.kind === "closed" && database.accessible) {
      useWorkspace().openDatabase(node.connection, database.name);
    }
  }

  /** What Enter or a click on the name does. */
  function activate(node: TreeNode): void {
    const workspace = useWorkspace();
    selected.value = node.key;
    switch (node.kind) {
      case "instance":
        if (node.expanded === null) useConnections().connect(node.connection);
        else setExpanded(node, !node.expanded);
        return;
      case "table":
        workspace.openTable(node.session!, node.schema!, node.table!.name);
        return;
      case "message":
        if (node.action === "open-database") {
          workspace.openDatabase(node.connection, node.database!.name);
        } else if (node.action === "retry-database") {
          workspace.refreshDatabase(node.connection, node.database!.name);
        } else if (node.action === "retry-schema") {
          workspace.refreshSchema(node.session!);
        }
        return;
      default:
        setExpanded(node, !node.expanded);
    }
  }

  return { filter, toggled, selected, nodes, setExpanded, activate };
});

