import type { BookmarkRoot, RootOverride, RootRole } from './protocol';

/** The fields of a bookmark tree node that root detection reads. */
export interface RootNode {
  id: string;
  title: string;
  folderType?: string;
  syncing?: boolean;
  unmodifiable?: string;
  children?: RootNode[];
  /** The user's override for a top-level folder, set by `applyPolicy`. */
  override?: RootOverride;
}

// Chromium marks roots with `folderType` (never rely on IDs or titles there);
// Firefox has fixed root GUIDs instead.
const CHROMIUM_ROLES: Record<string, RootRole> = {
  'bookmarks-bar': 'bar',
  other: 'other',
  mobile: 'mobile',
  managed: 'managed',
};
const FIREFOX_ROLES: Record<string, RootRole> = {
  toolbar_____: 'bar',
  unfiled_____: 'other',
  menu________: 'menu',
  mobile______: 'mobile',
};

/**
 * Maps the children of the browser's top-level node to paths. One folder per
 * role gets `/<role>`; account and local folders of one role become
 * `/<role>.account` and `/<role>.local`. Roots with no known role are listed
 * read-only as `/x-<id>`. A user's override replaces the detected role and
 * can make a root read-only or hidden, but never writable without a role or
 * past the browser's own limits.
 */
export function describeRoots(tree: RootNode[]): {
  roots: BookmarkRoot[];
  warnings: string[];
} {
  const warnings: string[] = [];
  const nodes = tree[0]?.children ?? [];
  const described = nodes.map((node) => {
    const { override } = node;
    const detected = node.folderType
      ? Object.hasOwn(CHROMIUM_ROLES, node.folderType)
        ? CHROMIUM_ROLES[node.folderType]
        : undefined
      : Object.hasOwn(FIREFOX_ROLES, node.id)
        ? FIREFOX_ROLES[node.id]
        : undefined;
    const role = override?.role ?? detected;
    const root: BookmarkRoot = {
      id: node.id,
      title: node.title,
      path: '',
      readOnly:
        role === undefined ||
        role === 'managed' ||
        detected === 'managed' ||
        node.unmodifiable !== undefined ||
        override?.readOnly === true,
    };
    if (role) {
      root.role = role;
    }
    if (node.folderType !== undefined) {
      root.folderType = node.folderType;
    }
    if (override?.hidden) {
      root.hidden = true;
    }
    if (override) {
      const changes = [
        ...(override.role ? [`role ${override.role}`] : []),
        ...(override.readOnly ? ['read-only'] : []),
        ...(override.hidden ? ['hidden'] : []),
      ];
      warnings.push(
        `root ${override.hidden ? '' : `${JSON.stringify(node.title)} `}(${node.id}) is overridden: ${changes.join(', ') || 'no changes'}`,
      );
    }
    if (typeof node.syncing === 'boolean') {
      root.syncing = node.syncing;
      if (role && role !== 'managed') {
        root.storage = node.syncing ? 'account' : 'local';
      }
    }
    return root;
  });

  const byRole = Map.groupBy(
    described.filter((root) => root.role),
    (root) => root.role,
  );
  for (const [role, roots] of byRole) {
    if (roots.length === 1) {
      roots[0]!.path = `/${role}`;
      continue;
    }
    const storages = new Set(roots.map((root) => root.storage));
    const distinct = storages.size === roots.length && !storages.has(undefined);
    for (const root of roots) {
      root.path = distinct ? `/${role}.${root.storage}` : `/${role}.x-${root.id}`;
    }
    if (!distinct) {
      warnings.push(`${roots.length} ${role} roots share a storage type; their paths use IDs`);
    }
  }
  for (const root of described) {
    if (!root.role) {
      root.path = `/x-${root.id}`;
      warnings.push(
        `unknown root ${root.hidden ? '' : `${JSON.stringify(root.title)} `}(${root.id}) is read-only`,
      );
    }
  }
  return { roots: described, warnings };
}

/** One line on how SurfTap reads a top-level folder. */
export function describeRoot(root: BookmarkRoot | undefined): string {
  if (!root) {
    return 'not found';
  }
  const role = root.role ? `role ${root.role}` : 'no role';
  return `${root.path}, ${role}, ${root.readOnly ? 'read-only' : 'writable'}${root.hidden ? ', hidden' : ''}`;
}
