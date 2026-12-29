// The folders the user limits `write` and `delete` to. The tree a tool reads
// and the browser right before a batch step give the same facts, so one rule
// decides for both.
import type { BatchOp, FolderLimits } from './protocol';

export type LimitedCapability = keyof FolderLimits;

export const LIMITED: readonly LimitedCapability[] = ['write', 'delete'];

/** How many folders a capability can be limited to. */
export const MAX_LIMIT_FOLDERS = 100;

/** A change by the IDs of the folders it touches. */
export interface Reach {
  op: BatchOp['op'];
  /** The folders the changed item is in. */
  from?: readonly string[];
  /** The folder a create or move puts it in, and the folders that one is in. */
  into?: readonly string[];
}

/** Why `limits` refuse the change, naming no title or path: an agent can see
 * this before the user approves anything. */
export function limitRefusal(limits: FolderLimits, { op, from, into }: Reach): string | undefined {
  const allows = (capability: LimitedCapability, folders: readonly string[]) => {
    const limit = limits[capability];
    return limit == null || folders.some((id) => limit.includes(id));
  };
  const needs = op === 'delete' ? 'delete' : 'write';
  if ((from && !allows(needs, from)) || (into && !allows(needs, into))) {
    return `this browser offers ${needs} only inside the folders access.folderLimits.${needs} lists in surftap_get_capabilities, and not on those folders themselves`;
  }
  // Otherwise write access anywhere could delete anything in two steps.
  if (from && into && limits.delete != null && allows('delete', into) && !allows('delete', from)) {
    return 'this browser limits delete to the folders access.folderLimits.delete lists in surftap_get_capabilities, so items from outside them cannot be moved into them';
  }
  return undefined;
}
