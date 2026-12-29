// The browser-side gate. Tools that need a capability check it here right
// before they run, against state read fresh from storage.local.
import { browser } from 'wxt/browser';
import { ToolError } from './errors';
import type { LimitedCapability } from './limits';
import type {
  Access,
  Capability,
  CapabilitySetting,
  CapabilitySettings,
  FolderLimits,
  PolicyConfig,
  RootOverride,
  ToolErrorCode,
  UnlockDuration,
} from './protocol';
import { validate } from './protocol';

export const CAPABILITIES: readonly Capability[] = ['read', 'write', 'delete'];

export const DEFAULT_POLICY: PolicyConfig = {
  version: 1,
  capabilities: { read: 'prompt', write: 'prompt', delete: 'prompt' },
};

/** Stands in for a stored policy that fails to validate: it may have
 * protected folders this one cannot see, so nothing is offered. */
export const LOCKED_POLICY: PolicyConfig = {
  version: 1,
  capabilities: { read: 'not_offered', write: 'not_offered', delete: 'not_offered' },
};

export const PAUSE_OPTIONS = ['15m', '1h', '4h', 'resume'] as const;
export type PauseOption = (typeof PAUSE_OPTIONS)[number];

/** `pausedUntil` for a pause that lasts until the user resumes. */
export const UNTIL_RESUMED = Number.MAX_SAFE_INTEGER;

const MINUTE = 60_000;
const UNLOCK_MS: Record<UnlockDuration, number> = {
  '1m': MINUTE,
  '5m': 5 * MINUTE,
  '10m': 10 * MINUTE,
  '30m': 30 * MINUTE,
  '1h': 60 * MINUTE,
};
const MAX_UNLOCK_MS = UNLOCK_MS['1h'];
const PAUSE_MS: Record<PauseOption, number | undefined> = {
  '15m': 15 * MINUTE,
  '1h': 60 * MINUTE,
  '4h': 240 * MINUTE,
  resume: undefined,
};

/** The persisted gate state; times are `Date.now()` milliseconds. */
export interface AccessState {
  policy: PolicyConfig;
  unlockStartedAt?: number;
  unlockExpiresAt?: number;
  unlockScope?: Capability[];
  pausedUntil?: number;
  /**
   * `unlockStartedAt` again, in storage.session, which the browser clears
   * on restart. A window whose copy is missing was opened before the
   * browser started, so it is closed.
   */
  unlockSession?: number;
}

const KEYS = ['policy', 'unlockStartedAt', 'unlockExpiresAt', 'unlockScope', 'pausedUntil'];
const UNLOCK_KEYS = ['unlockStartedAt', 'unlockExpiresAt', 'unlockScope'];

export class AccessDenied extends ToolError {
  constructor(
    code: Extract<ToolErrorCode, 'not_offered' | 'paused' | 'locked' | 'approval_required'>,
    message: string,
  ) {
    super(code, message);
  }
}

function isTime(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}

function isCapability(value: unknown): value is Capability {
  return CAPABILITIES.includes(value as Capability);
}

/**
 * Reads the stored state, failing closed on anything malformed: no policy
 * is the default, a bad one offers nothing, a bad window is no window, and a
 * bad pause lasts until resumed.
 */
export async function loadAccess(): Promise<AccessState> {
  const [stored, session] = await Promise.all([
    browser.storage.local.get(KEYS),
    browser.storage.session.get('unlockSession'),
  ]);
  const state: AccessState = {
    policy:
      stored.policy === undefined
        ? DEFAULT_POLICY
        : validate.PolicyConfig(stored.policy)
          ? stored.policy
          : LOCKED_POLICY,
  };
  const { unlockStartedAt: start, unlockExpiresAt: end, unlockScope: scope } = stored;
  if (
    isTime(start) &&
    isTime(end) &&
    start < end &&
    end - start <= MAX_UNLOCK_MS &&
    Array.isArray(scope) &&
    scope.every(isCapability)
  ) {
    state.unlockStartedAt = start;
    state.unlockExpiresAt = end;
    state.unlockScope = scope;
    if (isTime(session.unlockSession)) {
      state.unlockSession = session.unlockSession;
    }
  }
  if (stored.pausedUntil !== undefined) {
    state.pausedUntil = isTime(stored.pausedUntil) ? stored.pausedUntil : UNTIL_RESUMED;
  }
  return state;
}

// Gate reads and changes run one at a time, in order, so a check never sees
// a half-written window and an Unlock cannot land after a later Lock.
let gate: Promise<unknown> = Promise.resolve();
function serialized<T>(fn: () => Promise<T>): Promise<T> {
  const run = gate.then(fn, fn);
  gate = run.catch(() => {});
  return run;
}

export function paused(state: AccessState, now: number): boolean {
  return state.pausedUntil !== undefined && now < state.pausedUntil;
}

/**
 * Whether the unlock window is open now. A clock earlier than the window's
 * start means the clock moved back, which closes the window, and windows
 * end when the browser restarts.
 */
export function unlocked(state: AccessState, now: number): boolean {
  const { unlockStartedAt: start, unlockExpiresAt: end } = state;
  return (
    start !== undefined &&
    end !== undefined &&
    state.unlockSession === start &&
    start <= now &&
    now < end
  );
}

/**
 * Throws `AccessDenied` unless `capability` may run at `now`. `approved`
 * means the user approved this request in the browser, which stands in for
 * an unlock window under the `prompt` setting only.
 */
export function checkAccess(
  state: AccessState,
  capability: Capability,
  now: number,
  approved = false,
): void {
  if (paused(state, now)) {
    throw new AccessDenied('paused', 'the user paused SurfTap in this browser');
  }
  const setting = state.policy.capabilities[capability];
  if (setting === 'not_offered') {
    throw new AccessDenied('not_offered', `this browser does not offer ${capability}`);
  }
  if (setting === 'always') {
    return;
  }
  if (unlocked(state, now) && state.unlockScope?.includes(capability)) {
    return;
  }
  if (approved && setting === 'prompt') {
    return;
  }
  if (setting === 'silent') {
    throw new AccessDenied('locked', `${capability} runs only while the user has unlocked it`);
  }
  throw new AccessDenied(
    'approval_required',
    `${capability} needs approval: ask the user to unlock SurfTap from the browser toolbar, then retry`,
  );
}

/**
 * Checks every capability against one state at one time. A refusal other
 * than `approval_required` wins, so the user is asked only when approving
 * would let every capability run. `outside`, why the folder limits refuse the
 * call, counts as a capability not offered.
 */
export function checkAccessAll(
  state: AccessState,
  capabilities: readonly Capability[],
  now: number,
  approved = false,
  outside?: string,
): void {
  if (outside !== undefined && !paused(state, now)) {
    throw new AccessDenied('not_offered', outside);
  }
  let ask: AccessDenied | undefined;
  for (const capability of capabilities) {
    try {
      checkAccess(state, capability, now, approved);
    } catch (error) {
      if (!(error instanceof AccessDenied) || error.code !== 'approval_required') {
        throw error;
      }
      ask ??= error;
    }
  }
  if (ask) {
    throw ask;
  }
}

/**
 * Reads the stored state and checks it, immediately before a tool runs. A
 * call that needs several capabilities checks them all against one reading
 * and one clock sample, so no window can close between them. A clock
 * earlier than the window's start closes that window for good, so it cannot
 * reopen when the clock catches up.
 */
export function requireAccess(
  capabilities: Capability | readonly Capability[],
  now = Date.now,
  approved = false,
  outside?: string,
): Promise<void> {
  const needs = typeof capabilities === 'string' ? [capabilities] : capabilities;
  return serialized(async () => {
    const state = await loadAccess();
    const time = now();
    if (state.unlockStartedAt !== undefined && time < state.unlockStartedAt) {
      await closeWindow();
    }
    checkAccessAll(state, needs, time, approved, outside);
  });
}

/** Capabilities a new unlock window covers: every gated one. */
export function gatedCapabilities(settings: CapabilitySettings): Capability[] {
  return CAPABILITIES.filter((c) => settings[c] === 'prompt' || settings[c] === 'silent');
}

/**
 * Opens a window over `scope`, by default every gated capability. Replaces
 * any open window; the expiry is never extended.
 */
export function unlock(
  duration: UnlockDuration,
  now = Date.now(),
  scope?: readonly Capability[],
): Promise<number> {
  return serialized(async () => {
    const { policy } = await loadAccess();
    const gated = gatedCapabilities(policy.capabilities);
    const unlockExpiresAt = now + UNLOCK_MS[duration];
    // The window opens only once both halves are written.
    await browser.storage.local.set({
      unlockStartedAt: now,
      unlockExpiresAt,
      unlockScope: scope ? gated.filter((c) => scope.includes(c)) : gated,
    });
    await browser.storage.session.set({ unlockSession: now });
    return unlockExpiresAt;
  });
}

async function closeWindow(): Promise<void> {
  await browser.storage.session.remove('unlockSession');
  await browser.storage.local.remove(UNLOCK_KEYS);
}

export function lock(): Promise<void> {
  return serialized(closeWindow);
}

/**
 * Saves one capability's setting into the stored policy. An open unlock
 * window stops covering a capability that is no longer gated, so setting it
 * back to gated later does not reopen it under the old window.
 */
export function setCapability(capability: Capability, setting: CapabilitySetting): Promise<void> {
  return serialized(async () => {
    const state = await loadAccess();
    const policy = {
      ...state.policy,
      capabilities: { ...state.policy.capabilities, [capability]: setting },
    };
    if (!isCapability(capability) || !validate.PolicyConfig(policy)) {
      throw new Error('invalid capability setting');
    }
    await savePolicy(state, policy);
  });
}

async function savePolicy(state: AccessState, policy: PolicyConfig): Promise<void> {
  const gated = gatedCapabilities(policy.capabilities);
  // One write, so the window never outlives the setting that narrowed it.
  await browser.storage.local.set({
    policy,
    ...(state.unlockScope && {
      unlockScope: state.unlockScope.filter((c) => gated.includes(c)),
    }),
  });
}

/**
 * Saves a whole policy the user reviewed as changes to `basis`, the JSON of
 * the policy stored at the time. Refuses if the stored one has changed since,
 * because the user has not seen what replacing that one would do.
 */
export function importPolicy(policy: PolicyConfig, basis: string): Promise<void> {
  return serialized(async () => {
    const state = await loadAccess();
    if (JSON.stringify(state.policy) !== basis) {
      throw new Error('the settings changed since the import was reviewed');
    }
    if (!validate.PolicyConfig(policy)) {
      throw new Error('invalid settings');
    }
    await savePolicy(state, policy);
  });
}

/** How many folders a browser can protect. */
export const MAX_PROTECTED = 100;

/** Protects folder `id` from agents, or stops protecting it. */
export function setFolderProtected(id: string, on: boolean): Promise<void> {
  return serialized(async () => {
    const { policy } = await loadAccess();
    const rest = (policy.protectedFolders ?? []).filter((each) => each !== id);
    const protectedFolders = on ? [...rest, id] : rest;
    if (typeof id !== 'string' || id === '' || protectedFolders.length > MAX_PROTECTED) {
      throw new Error(`protect at most ${MAX_PROTECTED} folders`);
    }
    const { protectedFolders: _, ...kept } = policy;
    const next = protectedFolders.length ? { ...kept, protectedFolders } : kept;
    if (!validate.PolicyConfig(next)) {
      throw new Error('invalid protected folders');
    }
    await browser.storage.local.set({ policy: next });
  });
}

/** Limits `capability` to chosen folders, at first none, or lifts its limit. */
export function setLimited(capability: LimitedCapability, limited: boolean): Promise<void> {
  return changeLimit(capability, (folders) => (limited ? (folders ?? []) : undefined));
}

/** Adds folder `id` to the ones `capability` is limited to, or takes it out. */
export function setLimitFolder(
  capability: LimitedCapability,
  id: string,
  on: boolean,
): Promise<void> {
  return changeLimit(capability, (folders) => {
    if (!folders || typeof id !== 'string' || id === '') {
      throw new Error(`${capability} is not limited to folders`);
    }
    const rest = folders.filter((each) => each !== id);
    return on ? [...rest, id] : rest;
  });
}

function changeLimit(
  capability: LimitedCapability,
  change: (folders: string[] | undefined) => string[] | undefined,
): Promise<void> {
  return serialized(async () => {
    const { policy } = await loadAccess();
    const { folderLimits, ...kept } = policy;
    const { [capability]: folders, ...others } = folderLimits ?? {};
    const next = change(folders ?? undefined);
    const limits = { ...others, ...(next && { [capability]: next }) };
    const changed = Object.keys(limits).length ? { ...kept, folderLimits: limits } : kept;
    if (!validate.PolicyConfig(changed)) {
      throw new Error('invalid folder limit');
    }
    await browser.storage.local.set({ policy: changed });
  });
}

/** Sets the user's override for top-level folder `id`, or with `null` or no
 * changes goes back to what the browser reports. */
export function setRootOverride(
  id: string,
  change: Omit<RootOverride, 'id'> | null,
): Promise<void> {
  return serialized(async () => {
    const { policy } = await loadAccess();
    const rest = (policy.rootOverrides ?? []).filter((each) => each.id !== id);
    const override = { ...change, id };
    const changed = change != null && (change.role != null || change.readOnly || change.hidden);
    await saveRootOverrides(policy, changed ? [...rest, override] : rest);
  });
}

/** Drops every top-level folder override. */
export function resetRootOverrides(): Promise<void> {
  return serialized(async () => saveRootOverrides((await loadAccess()).policy, []));
}

async function saveRootOverrides(policy: PolicyConfig, rootOverrides: RootOverride[]) {
  const { rootOverrides: _, ...kept } = policy;
  const next = rootOverrides.length ? { ...kept, rootOverrides } : kept;
  if (!validate.PolicyConfig(next)) {
    throw new Error('invalid top-level folder override');
  }
  await browser.storage.local.set({ policy: next });
}

export function pause(option: PauseOption, now = Date.now()): Promise<void> {
  const ms = PAUSE_MS[option];
  return serialized(() =>
    browser.storage.local.set({ pausedUntil: ms === undefined ? UNTIL_RESUMED : now + ms }),
  );
}

export function resume(): Promise<void> {
  return serialized(() => browser.storage.local.remove('pausedUntil'));
}

/** The `Capabilities.access` report: settings, the folder limits agents may
 * see, and any open window and pause. */
export function describeAccess(
  state: AccessState,
  now: number,
  folderLimits: FolderLimits = {},
): Access {
  const access: Access = { settings: state.policy.capabilities };
  if (Object.keys(folderLimits).length) {
    access.folderLimits = folderLimits;
  }
  if (unlocked(state, now) && state.unlockScope?.length) {
    access.unlock = {
      capabilities: state.unlockScope,
      expiresAt: new Date(state.unlockExpiresAt!).toISOString(),
    };
  }
  if (paused(state, now)) {
    access.pause =
      state.pausedUntil === UNTIL_RESUMED
        ? {}
        : { until: new Date(state.pausedUntil!).toISOString() };
  }
  return access;
}
