// The settings file users export and import. It names folders by role and
// title, never by ID: Chromium's IDs are small numbers that mean a different
// folder in another browser.
import { CAPABILITIES, MAX_PROTECTED } from './access';
import { applyPolicy, Bookmarks, escapeTitle, kindOf, type TreeNode } from './bookmarks';
import { LIMITED, MAX_LIMIT_FOLDERS, type LimitedCapability } from './limits';
import type {
  BookmarkRoot,
  CapabilitySetting,
  CapabilitySettings,
  PolicyConfig,
  RootOverride,
  RootRole,
  RootStorage,
} from './protocol';
import { validate } from './protocol';
import { describeRoot, describeRoots } from './roots';

const FORMAT = 'surftap-settings';
const VERSION = 1;

/** A top-level folder: its detected role, or its title if it has none. */
type RootRef = { role: RootRole; storage?: RootStorage } | { title: string };
type OverrideChange = Omit<RootOverride, 'id'>;

/** `path` holds the titles from below the top-level folder down. */
interface FolderRef {
  root: RootRef;
  path: string[];
}

export interface SettingsFile {
  format: typeof FORMAT;
  version: typeof VERSION;
  capabilities: CapabilitySettings;
  protectedFolders: FolderRef[];
  rootOverrides: ({ root: RootRef } & OverrideChange)[];
  /** An empty `path` is the top-level folder itself. A capability is left out
   * when it has no limit. */
  folderLimits?: Partial<Record<LimitedCapability, FolderRef[]>>;
}

export interface ImportChange {
  text: string;
  /** Agents could do or see more than before. */
  loosens: boolean;
}

export interface ImportPlan {
  policy: PolicyConfig;
  changes: ImportChange[];
  /** What the file asks for that has no matching folder here. */
  unmatched: string[];
}

export const SETTING_LABELS: Record<CapabilitySetting, string> = {
  prompt: 'Ask first',
  silent: 'Only while unlocked',
  always: 'Always',
  not_offered: 'Not offered',
};
const STRICTEST_FIRST: CapabilitySetting[] = ['not_offered', 'silent', 'prompt', 'always'];

function overrideChange({ role, readOnly, hidden }: OverrideChange): OverrideChange {
  return {
    ...(role != null && { role }),
    ...(readOnly && { readOnly }),
    ...(hidden && { hidden }),
  };
}

function rootRef(root: BookmarkRoot): RootRef {
  return root.role
    ? { role: root.role, ...(root.storage && { storage: root.storage }) }
    : { title: root.title };
}

function refLabel(ref: RootRef): string {
  return 'role' in ref ? `/${ref.role}` : `/${escapeTitle(ref.title)}`;
}

function pathLabel(root: string, titles: readonly string[]): string {
  return [root, ...titles.map(escapeTitle)].join('/');
}

/** The file for `policy`, and how many of its folders no longer exist and so
 * could not be named in it. */
export function exportSettings(
  policy: PolicyConfig,
  tree: TreeNode[],
): { file: SettingsFile; omitted: number } {
  const roots = new Map(describeRoots(tree).roots.map((root) => [root.id, rootRef(root)]));
  const refs = new Map<string, FolderRef>();
  const walk = (nodes: TreeNode[], root: RootRef, above: string[]) => {
    for (const node of nodes) {
      const path = [...above, node.title];
      if (kindOf(node) === 'folder') {
        refs.set(node.id, { root, path });
      }
      walk(node.children ?? [], root, path);
    }
  };
  for (const node of tree[0]?.children ?? []) {
    refs.set(node.id, { root: roots.get(node.id)!, path: [] });
    walk(node.children ?? [], roots.get(node.id)!, []);
  }
  let omitted = 0;
  const named = (ids: readonly string[]) => {
    const wanted = new Set(ids);
    const found = [...refs].filter(([id]) => wanted.has(id)).map(([, ref]) => ref);
    omitted += wanted.size - found.length;
    return found;
  };
  const protectedFolders = named(policy.protectedFolders ?? []);
  const folderLimits: SettingsFile['folderLimits'] = {};
  for (const capability of LIMITED) {
    const folders = policy.folderLimits?.[capability];
    if (folders != null) {
      folderLimits[capability] = named(folders);
    }
  }
  const rootOverrides = (policy.rootOverrides ?? []).flatMap((override) => {
    const root = roots.get(override.id);
    return root ? [{ root, ...overrideChange(override) }] : [];
  });
  omitted += (policy.rootOverrides?.length ?? 0) - rootOverrides.length;
  const { read, write, delete: remove } = policy.capabilities;
  return {
    file: {
      format: FORMAT,
      version: VERSION,
      capabilities: { read, write, delete: remove },
      protectedFolders,
      rootOverrides,
      ...(Object.keys(folderLimits).length && { folderLimits }),
    },
    omitted,
  };
}

function record(value: unknown, where: string, known: string[]): Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw new Error(`${where} is not an object`);
  }
  const unknown = Object.keys(value).find((key) => !known.includes(key));
  if (unknown !== undefined) {
    throw new Error(`${where} has an unknown field ${JSON.stringify(unknown)}`);
  }
  return value as Record<string, unknown>;
}

function list(value: unknown, where: string, max: number): unknown[] {
  if (!Array.isArray(value) || value.length > max) {
    throw new Error(`${where} is not a list of at most ${max}`);
  }
  return value;
}

function parseRef(value: unknown, where: string): RootRef {
  const { role, storage, title } = record(value, where, ['role', 'storage', 'title']);
  if (typeof title === 'string' && role === undefined && storage === undefined) {
    return { title };
  }
  if (
    title === undefined &&
    validate.RootRole(role) &&
    (storage === undefined || validate.RootStorage(storage))
  ) {
    return { role, ...(storage && { storage }) };
  }
  throw new Error(`${where} names no top-level folder`);
}

function parseFolder(value: unknown, where: string): FolderRef {
  const { root, path } = record(value, where, ['root', 'path']);
  if (!Array.isArray(path) || !path.every((title) => typeof title === 'string')) {
    throw new Error(`${where}.path is not a list of folder titles`);
  }
  return { root: parseRef(root, `${where}.root`), path };
}

/** Reads a settings file. Throws, with a message for the user, on anything
 * this version does not fully understand. */
export function parseSettings(text: string): SettingsFile {
  let json: unknown;
  try {
    json = JSON.parse(text);
  } catch {
    throw new Error('it is not JSON');
  }
  const { format, version } = (json ?? {}) as Record<string, unknown>;
  if (format !== FORMAT) {
    throw new Error('it is not a SurfTap settings file');
  }
  // Before the other fields, which a newer version may have changed.
  if (typeof version === 'number' && version > VERSION) {
    throw new Error('a newer SurfTap made it; update this extension first');
  }
  if (version !== VERSION) {
    throw new Error('its version is not valid');
  }
  const top = record(json, 'the file', [
    'format',
    'version',
    'capabilities',
    'protectedFolders',
    'rootOverrides',
    'folderLimits',
  ]);
  const capabilities = record(top.capabilities, 'capabilities', [...CAPABILITIES]);
  if (!validate.CapabilitySettings(capabilities)) {
    throw new Error('capabilities has a missing or unknown setting');
  }
  const folderLimits: SettingsFile['folderLimits'] = {};
  if (top.folderLimits !== undefined) {
    const limits = record(top.folderLimits, 'folderLimits', [...LIMITED]);
    for (const capability of LIMITED) {
      if (limits[capability] !== undefined) {
        const where = `folderLimits.${capability}`;
        folderLimits[capability] = list(limits[capability], where, MAX_LIMIT_FOLDERS).map(
          (each, i) => parseFolder(each, `${where}[${i}]`),
        );
      }
    }
  }
  return {
    format,
    version,
    capabilities,
    protectedFolders: list(top.protectedFolders, 'protectedFolders', MAX_PROTECTED).map(
      (each, i) => {
        const where = `protectedFolders[${i}]`;
        const folder = parseFolder(each, where);
        if (!folder.path.length) {
          throw new Error(`${where}.path is not a list of folder titles`);
        }
        return folder;
      },
    ),
    rootOverrides: list(top.rootOverrides, 'rootOverrides', 50).map((each, i) => {
      const where = `rootOverrides[${i}]`;
      const { root, ...change } = record(each, where, ['root', 'role', 'readOnly', 'hidden']);
      const override = { ...change, id: where };
      if (!validate.RootOverride(override) || !Object.keys(overrideChange(override)).length) {
        throw new Error(`${where} has a missing or unknown setting`);
      }
      return { root: parseRef(root, `${where}.root`), ...overrideChange(override) };
    }),
    ...(Object.keys(folderLimits).length && { folderLimits }),
  };
}

/**
 * What importing `file` over `current` would do. Protected folders,
 * overrides, and folder limits the file does not mention stay. Throws, with a message for the
 * user, when the result would protect too many folders.
 */
export function planImport(
  file: SettingsFile,
  current: PolicyConfig,
  tree: TreeNode[],
): ImportPlan {
  const changes: ImportChange[] = [];
  const unmatched: string[] = [];
  const nodes = tree[0]?.children ?? [];
  const detected = describeRoots(tree).roots;
  const rootsFor = (ref: RootRef) =>
    detected.filter((root) =>
      'role' in ref ? root.role === ref.role : !root.role && root.title === ref.title,
    );

  /** The one top-level folder `ref` fits, if there is exactly one. */
  const rootFor = (ref: RootRef): BookmarkRoot | undefined => {
    let found = rootsFor(ref);
    if (found.length > 1 && 'role' in ref && ref.storage) {
      found = found.filter((root) => root.storage === ref.storage);
    }
    return found.length === 1 ? found[0] : undefined;
  };
  const foldersAt = (root: BookmarkRoot, path: string[]): TreeNode[] => {
    let level = nodes.filter((node) => node.id === root.id);
    for (const title of path) {
      level = level.flatMap((node) =>
        (node.children ?? []).filter(
          (child) => child.title === title && kindOf(child) === 'folder',
        ),
      );
    }
    return level;
  };

  for (const capability of CAPABILITIES) {
    const from = current.capabilities[capability];
    const to = file.capabilities[capability];
    if (from !== to) {
      changes.push({
        text: `${capability[0]!.toUpperCase()}${capability.slice(1)}: ${SETTING_LABELS[to]}, was ${SETTING_LABELS[from]}`,
        loosens: STRICTEST_FIRST.indexOf(to) > STRICTEST_FIRST.indexOf(from),
      });
    }
  }

  const protectedIds = new Set(current.protectedFolders);
  for (const { root: ref, path } of file.protectedFolders) {
    // Several folders can share a path; protecting them all errs on the
    // side of hiding too much.
    let found = false;
    for (const root of rootsFor(ref)) {
      const level = foldersAt(root, path);
      found ||= level.length > 0;
      for (const { id } of level) {
        if (!protectedIds.has(id)) {
          protectedIds.add(id);
          changes.push({ text: `Protect ${pathLabel(root.path, path)}`, loosens: false });
        }
      }
    }
    if (!found) {
      unmatched.push(`Protected folder ${pathLabel(refLabel(ref), path)}`);
    }
  }
  if (protectedIds.size > MAX_PROTECTED) {
    throw new Error(
      `this browser would protect ${protectedIds.size} folders, and the most is ${MAX_PROTECTED}`,
    );
  }

  const folderLimits = { ...current.folderLimits };
  const bookmarks = new Bookmarks(tree);
  const describeLimit = (ids: readonly string[] | null | undefined) => {
    if (ids == null) {
      return 'every folder';
    }
    const paths = ids.map((id) =>
      bookmarks.has(id) ? bookmarks.node(id).path : 'a folder that no longer exists',
    );
    return paths.length ? `only ${paths.join(', ')}` : 'no folder';
  };
  for (const capability of LIMITED) {
    const refs = file.folderLimits?.[capability];
    if (!refs) {
      continue;
    }
    const chosen = new Set<string>();
    for (const { root: ref, path } of refs) {
      const root = rootFor(ref);
      const found = root ? foldersAt(root, path) : [];
      // Choosing every folder that shares the path would allow too much.
      if (found.length === 1) {
        chosen.add(found[0]!.id);
      } else {
        unmatched.push(`Folder to ${capability} in: ${pathLabel(refLabel(ref), path)}`);
      }
    }
    const was = current.folderLimits?.[capability];
    const now = [...chosen];
    folderLimits[capability] = now;
    if (was == null || was.length !== now.length || was.some((id) => !chosen.has(id))) {
      changes.push({
        text: `Agents may ${capability} in ${describeLimit(now)}, was ${describeLimit(was)}`,
        loosens: was != null && now.some((id) => !was.some((old) => bookmarks.within(id, old))),
      });
    }
  }

  const targets = file.rootOverrides.map(({ root: ref }) => rootFor(ref)?.id);
  const overrides = new Map((current.rootOverrides ?? []).map((each) => [each.id, each]));
  file.rootOverrides.forEach(({ root: ref, ...change }, i) => {
    const id = targets[i];
    if (id === undefined || targets.filter((each) => each === id).length > 1) {
      const settings = [
        ...(change.role ? [`role ${change.role}`] : []),
        ...(change.readOnly ? ['read-only'] : []),
        ...(change.hidden ? ['hidden'] : []),
      ];
      unmatched.push(`Top-level folder ${refLabel(ref)}: ${settings.join(', ')}`);
    } else {
      overrides.set(id, { ...change, id });
    }
  });

  const policy: PolicyConfig = {
    version: 1,
    capabilities: file.capabilities,
    ...(protectedIds.size && { protectedFolders: [...protectedIds] }),
    ...(overrides.size && { rootOverrides: [...overrides.values()] }),
    ...(Object.keys(folderLimits).length && { folderLimits }),
  };
  if (!validate.PolicyConfig(policy)) {
    throw new Error('the merged settings are not valid');
  }

  const read = (rootOverrides: RootOverride[]) =>
    describeRoots(applyPolicy(tree, { rootOverrides })).roots;
  const before = read(current.rootOverrides ?? []);
  const after = read([...overrides.values()]);
  nodes.forEach((node, i) => {
    const was = before[i]!;
    const now = after[i]!;
    const title = node.title || '(untitled)';
    if (describeRoot(was) !== describeRoot(now)) {
      changes.push({
        text: `Top-level folder "${title}": ${describeRoot(now)}; was ${describeRoot(was)}`,
        loosens: (was.readOnly && !now.readOnly) || (!!was.hidden && !now.hidden),
      });
    } else {
      const old = current.rootOverrides?.find((each) => each.id === node.id);
      const next = overrides.get(node.id);
      if (
        JSON.stringify(old && overrideChange(old)) !== JSON.stringify(next && overrideChange(next))
      ) {
        changes.push({
          text: `Top-level folder "${title}": override saved, still ${describeRoot(now)}`,
          loosens: false,
        });
      }
    }
  });
  return { policy, changes, unmatched };
}
