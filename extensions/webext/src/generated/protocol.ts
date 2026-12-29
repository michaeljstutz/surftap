// Generated from protocol/schema/protocol.schema.json by `mise run protocol:generate`.
// Do not edit.

/**
 * When a capability may run. The browser enforces this, never the hub.
 */
export type CapabilitySetting = "not_offered" | "prompt" | "silent" | "always";
/**
 * What a browser offers, as `Capabilities.access` and in the policy
 * document. Bookmark tools need `read`, `write`, or `delete`.
 */
export type Capability = "read" | "write" | "delete";
export type BookmarkKind = "bookmark" | "folder" | "separator";
export type RootRole = ("bar" | "other" | "menu" | "mobile") | "managed";
/**
 * Whether a root syncs with the browser account or stays on this device.
 */
export type RootStorage = "account" | "local";
/**
 * One step of `bookmarks_batch`. Any `id` or `parentId` may name an earlier
 * create's `ref` instead of a browser ID.
 */
export type BatchOp =
  | {
      index?: number | null;
      op: "create";
      parentId: string;
      /**
       * A name such as `$daily` for later operations to use as an ID.
       */
      ref?: string | null;
      title: string;
      url?: string | null;
    }
  | {
      id: string;
      op: "update";
      title?: string | null;
      url?: string | null;
    }
  | {
      id: string;
      index?: number | null;
      op: "move";
      parentId?: string | null;
    }
  | {
      id: string;
      op: "delete";
      recursive?: boolean | null;
    };
/**
 * Why an extension could not complete a call.
 */
export type ToolErrorCode =
  | "invalid_args"
  | "unknown_tool"
  | "internal"
  | "not_offered"
  | "paused"
  | "locked"
  | "approval_required"
  | "denied"
  | "expired"
  | "too_many_pending"
  | "not_found"
  | "ambiguous_path"
  | "read_only"
  | "not_empty"
  | "backup_failed"
  | "conflict"
  | "batch_too_large";
export type BatchOpKind = "create" | "update" | "move" | "delete";
export type BatchStatus = ("applied" | "failed") | "planned";
export type ErrorCode =
  | ("unsupported_version" | "repair_needed" | "auth_failed" | "invalid_message" | "timeout")
  | "pairing_unavailable"
  | "pairing_failed"
  | "pairing_rejected";
/**
 * Messages the extension sends. The hub tolerates unknown fields here so a
 * newer extension can add optional fields without a version bump.
 *
 * Nonces, public keys, and signatures are base64url without padding.
 */
export type ExtensionMessage =
  | {
      extNonce: string;
      instanceId: string;
      meta: ExtensionMeta;
      protocolVersion: number;
      type: "hello";
    }
  | {
      extSig: string;
      type: "auth";
    }
  | {
      alias?: string | null;
      extCommit: string;
      extPublicKey: string;
      machine: string;
      meta: ExtensionMeta;
      profile: string;
      protocolVersion: number;
      type: "pair_hello";
    }
  | {
      extMac: string;
      extNonce: string;
      type: "pair_confirm";
    }
  | {
      type: "ping";
    }
  | {
      callId: number;
      result: unknown;
      type: "call_result";
    }
  | {
      callId: number;
      data: string;
      last: boolean;
      type: "call_result_part";
    }
  | {
      callId: number;
      /**
       * ISO 8601.
       */
      expiresAt: string;
      requestId: string;
      type: "call_pending";
    }
  | {
      access: Access;
      pendingApprovals: number;
      type: "status";
    }
  | {
      callId: number;
      data: string;
      last: boolean;
      type: "backup_part";
    }
  | {
      callId: number;
      code: ToolErrorCode;
      message: string;
      type: "call_error";
    };
/**
 * Messages the hub sends. The extension rejects unknown fields.
 */
export type HubMessage =
  | {
      hubId: string;
      hubNonce: string;
      hubSig: string;
      hubVersion: string;
      protocolVersion: number;
      type: "hello_ack";
    }
  | {
      targetKey: string;
      type: "ready";
    }
  | {
      hubId: string;
      hubMac: string;
      hubNonce: string;
      hubPublicKey: string;
      protocolVersion: number;
      type: "pair_hello_ack";
    }
  | {
      targetKey: string;
      type: "pair_complete";
    }
  | {
      type: "pong";
    }
  | {
      args: unknown;
      callId: number;
      caller: string;
      callerId: string;
      tool: string;
      type: "call";
    }
  | {
      backup: BackupResult;
      callId: number;
      type: "backup_saved";
    }
  | {
      callId: number;
      message: string;
      type: "backup_failed";
    }
  | {
      code: ErrorCode;
      message: string;
      type: "error";
    };
export type UnlockDuration = "1m" | "5m" | "10m" | "30m" | "1h";

/**
 * The browser's access settings and any open unlock window or pause.
 */
export interface Access {
  /**
   * Leaves out folders that agents cannot see or change anyway.
   */
  folderLimits?: FolderLimits | null;
  pause?: Pause | null;
  settings: CapabilitySettings;
  unlock?: Unlock | null;
}
/**
 * IDs of the folders the user limits a capability to. A capability with no
 * list is allowed in any folder; one with an empty list, in none. Items may
 * be created in a listed folder and changed anywhere inside it, but the
 * listed folder itself cannot be changed.
 */
export interface FolderLimits {
  /**
   * Where `delete` is allowed. Items outside these folders cannot be
   * moved into them.
   *
   * @maxItems 100
   */
  delete?: string[] | null;
  /**
   * Where `write` is allowed.
   *
   * @maxItems 100
   */
  write?: string[] | null;
}
/**
 * Every capability is blocked while paused.
 */
export interface Pause {
  /**
   * ISO 8601; absent when paused until the user resumes.
   */
  until?: string | null;
}
export interface CapabilitySettings {
  delete: CapabilitySetting;
  read: CapabilitySetting;
  write: CapabilitySetting;
}
/**
 * An unlock window the user opened in the browser.
 */
export interface Unlock {
  capabilities: Capability[];
  /**
   * ISO 8601.
   */
  expiresAt: string;
}
/**
 * `bookmarks_backup` arguments, after the hub removes `target`.
 */
export interface BackupArgs {
  /**
   * Saved with the backup to say why it was taken; up to 200 characters.
   */
  note?: string | null;
}
/**
 * What the browser sends the hub to save, before a call changes anything or
 * for `bookmarks_backup`: every node, flat and in tree order, each
 * without `children`.
 */
export interface BackupData {
  nodes: BookmarkNode[];
  note?: string | null;
}
/**
 * A bookmark, folder, or separator as tools return it. Like every
 * extension message, unknown fields are tolerated.
 */
export interface BookmarkNode {
  childCount?: number | null;
  children?: BookmarkNode[] | null;
  dateAdded?: string | null;
  id: string;
  index: number;
  kind: BookmarkKind;
  parentId?: string | null;
  path: string;
  /**
   * Only in backups: a folder the user protected, standing in for it
   * with an empty title and nothing inside.
   */
  protected?: boolean;
  /**
   * Only on top-level folders: the browser refuses changes in it, as the
   * roots report says.
   */
  readOnly?: boolean;
  role?: RootRole | null;
  storage?: RootStorage | null;
  title: string;
  url?: string | null;
}
/**
 * A backup the hub saved; also the `bookmarks_backup` result.
 */
export interface BackupResult {
  backupId: string;
  bookmarkCount: number;
  folderCount: number;
}
/**
 * `bookmarks_batch` arguments, after the hub removes `target`.
 */
export interface BatchArgs {
  /**
   * Check the operations and return the planned changes with paths,
   * changing nothing. Needs only read access.
   */
  dryRun?: boolean | null;
  /**
   * Run in order, at most 5,000.
   *
   * @minItems 1
   * @maxItems 5000
   */
  operations: [BatchOp, ...BatchOp[]];
  /**
   * Stop at the first operation that fails; `true` by default.
   */
  stopOnError?: boolean | null;
}
export interface BatchError {
  code: ToolErrorCode;
  message: string;
}
export interface BatchOutcome {
  error?: BatchError | null;
  index: number;
  /**
   * The node after the operation; for a delete, as it was before. In a
   * dry run, a node not yet created has its `ref` or a placeholder as ID.
   * Left out of later outcomes when the nodes would make the result too
   * large to return; read them again instead.
   */
  node?: BookmarkNode | null;
  op: BatchOpKind;
  /**
   * The create's `ref`, if it declared one.
   */
  ref?: string | null;
  status: BatchStatus;
}
/**
 * What `bookmarks_batch` did or, in a dry run, would do.
 */
export interface BatchResult {
  /**
   * The backup saved before the batch, to restore from. Dry runs and
   * batches of only creates do not take one.
   */
  backupId?: string | null;
  /**
   * Every operation was applied or, in a dry run, would be.
   */
  complete: boolean;
  /**
   * One per operation attempted, in order; after a failure with
   * `stopOnError`, the rest are absent.
   */
  operations: BatchOutcome[];
}
/**
 * A top-level bookmark folder, such as the bookmarks bar.
 */
export interface BookmarkRoot {
  /**
   * Chromium's `folderType`, as reported.
   */
  folderType?: string | null;
  /**
   * Hidden by the user: agents see nothing in it.
   */
  hidden?: boolean;
  /**
   * Browser-native ID.
   */
  id: string;
  /**
   * `/bar`, `/bar.account`, or `/x-<id>` for a root with no known role.
   */
  path: string;
  readOnly: boolean;
  role?: RootRole | null;
  storage?: RootStorage | null;
  /**
   * Chromium's `syncing`, as reported.
   */
  syncing?: boolean | null;
  title: string;
}
/**
 * `surftap_get_capabilities`: what this browser offers and how its bookmark
 * roots map to paths. Never includes bookmark contents.
 */
export interface Capabilities {
  /**
   * Absent from extensions older than the access gate.
   */
  access?: Access | null;
  /**
   * Feature areas this extension implements, e.g. `bookmarks`.
   */
  modules: string[];
  roots: BookmarkRoot[];
  /**
   * Duplicate role folders, unknown roots, and similar surprises.
   */
  warnings?: string[];
}
/**
 * `bookmarks_create` arguments, after the hub removes `target`.
 */
export interface CreateArgs {
  /**
   * Position among the folder's children; the end by default.
   */
  index?: number | null;
  /**
   * The folder to create it in.
   */
  parentId: string;
  title: string;
  /**
   * An `http` or `https` URL for a bookmark; without it, a folder.
   */
  url?: string | null;
}
/**
 * `bookmarks_delete` arguments, after the hub removes `target`.
 */
export interface DeleteArgs {
  id: string;
  /**
   * Required to delete a folder that is not empty. Defaults to `false`.
   */
  recursive?: boolean | null;
}
export interface DuplicateGroup {
  nodes: BookmarkNode[];
  url: string;
}
/**
 * Self-reported and informational only; never grants access.
 */
export interface ExtensionMeta {
  browser: string;
  browserVersion?: string | null;
  extensionVersion: string;
  os?: string | null;
  profileLabel?: string | null;
}
/**
 * `bookmarks_get` arguments, after the hub removes `target`.
 */
export interface GetArgs {
  /**
   * @minItems 1
   * @maxItems 1000
   */
  ids: [string, ...string[]];
}
/**
 * `bookmarks_get_children` arguments, after the hub removes `target`.
 */
export interface GetChildrenArgs {
  /**
   * The folder to list. Give exactly one of `folderId` and `path`.
   */
  folderId?: string | null;
  /**
   * The folder's exact path, e.g. `/other/Research`.
   */
  path?: string | null;
}
/**
 * `bookmarks_get_tree` arguments, after the hub removes `target`.
 */
export interface GetTreeArgs {
  /**
   * Start at this folder instead of the whole tree. Give at most one of
   * `folderId` and `path`.
   */
  folderId?: string | null;
  /**
   * `false` returns only folders, each with `childCount`, to map a large
   * tree cheaply. Defaults to `true`.
   */
  includeBookmarks?: boolean | null;
  /**
   * Folder levels to expand below the start, up to 40; 0 returns only the
   * start with `childCount`. Without it, every level is expanded, and a
   * tree nested deeper than 40 levels is an error.
   */
  maxDepth?: number | null;
  /**
   * Start at the folder with this exact path, e.g. `/bar/Dev`. Escape `/`
   * in a title as `\/` and `\` as `\\`; an empty title is `""` and a
   * title of exactly `""` is `\"\"`.
   */
  path?: string | null;
}
/**
 * `bookmarks_move` arguments, after the hub removes `target`. Give at least
 * one of `parentId` and `index`.
 */
export interface MoveArgs {
  id: string;
  /**
   * Its position in the destination once moved, counting from 0; the end
   * by default.
   */
  index?: number | null;
  /**
   * The destination folder; the current one by default.
   */
  parentId?: string | null;
}
/**
 * What `bookmarks_create`, `bookmarks_update`, `bookmarks_move`, and
 * `bookmarks_delete` changed.
 */
export interface MutationResult {
  /**
   * The backup saved before the change, to restore from. Creates do not
   * take one.
   */
  backupId?: string | null;
  node: BookmarkNode1;
}
/**
 * A bookmark, folder, or separator as tools return it. Like every
 * extension message, unknown fields are tolerated.
 */
export interface BookmarkNode1 {
  childCount?: number | null;
  children?: BookmarkNode[] | null;
  dateAdded?: string | null;
  id: string;
  index: number;
  kind: BookmarkKind;
  parentId?: string | null;
  path: string;
  /**
   * Only in backups: a folder the user protected, standing in for it
   * with an empty title and nothing inside.
   */
  protected?: boolean;
  /**
   * Only on top-level folders: the browser refuses changes in it, as the
   * roots report says.
   */
  readOnly?: boolean;
  role?: RootRole | null;
  storage?: RootStorage | null;
  title: string;
  url?: string | null;
}
/**
 * Nodes from `bookmarks_get_tree`, `bookmarks_get_children`, and
 * `bookmarks_get`.
 */
export interface NodesResult {
  nodes: BookmarkNode[];
}
/**
 * The extension's stored policy document. Versioned so it can be exported
 * and imported later.
 */
export interface PolicyConfig {
  capabilities: CapabilitySettings;
  folderLimits?: FolderLimits | null;
  /**
   * IDs of folders, below the top-level ones, that agents never see or
   * change.
   *
   * @maxItems 100
   */
  protectedFolders?: string[];
  /**
   * Changes the user made to how top-level folders are detected.
   *
   * @maxItems 50
   */
  rootOverrides?: RootOverride[];
  version: number;
}
/**
 * The user's change to one top-level folder. An override can take
 * writing away but only gives it by giving a role: managed bookmarks and
 * folders the browser marks unmodifiable stay read-only.
 */
export interface RootOverride {
  /**
   * Agents see nothing in it, as with a protected folder.
   */
  hidden?: boolean;
  /**
   * Browser-native ID of the top-level folder.
   */
  id: string;
  readOnly?: boolean;
  /**
   * Used in place of the detected role.
   */
  role?: RootRole | null;
}
/**
 * `bookmarks_search` arguments, after the hub removes `target`. Every
 * given filter must match.
 */
export interface SearchArgs {
  /**
   * A host name; also matches its subdomains.
   */
  domain?: string | null;
  /**
   * Return groups of bookmarks that share a URL instead of `nodes`.
   */
  findDuplicates?: boolean | null;
  kind?: BookmarkKind | null;
  /**
   * At most this many nodes or groups; 100 by default.
   */
  limit?: number | null;
  /**
   * Only items inside the folder with this exact path.
   */
  pathPrefix?: string | null;
  /**
   * Words that must all appear in the title or URL, ignoring case.
   */
  query?: string | null;
  /**
   * An exact URL.
   */
  url?: string | null;
}
/**
 * `bookmarks_search` matches, in tree order.
 */
export interface SearchResult {
  /**
   * With `findDuplicates`: bookmarks grouped by shared URL.
   */
  duplicates?: DuplicateGroup[];
  nodes?: BookmarkNode[];
  /**
   * More matched than `limit`.
   */
  truncated: boolean;
}
export interface TargetIdentity {
  aliases?: string[];
  browser: string;
  capabilities?: string[];
  displayName: string;
  instanceId: string;
  machine: string;
  profile: string;
  slug: string;
}
/**
 * `bookmarks_update` arguments, after the hub removes `target`. Give at
 * least one of `title` and `url`.
 */
export interface UpdateArgs {
  id: string;
  title?: string | null;
  /**
   * A new `http` or `https` URL; bookmarks only.
   */
  url?: string | null;
}
