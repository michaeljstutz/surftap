import { fakeBrowser } from 'wxt/testing/fake-browser';
import { beforeEach, describe, expect, it, vi } from 'vite-plus/test';

vi.mock('wxt/browser', () => ({ browser: fakeBrowser }));

const {
  checkAccess,
  DEFAULT_POLICY,
  LOCKED_POLICY,
  describeAccess,
  gatedCapabilities,
  importPolicy,
  loadAccess,
  lock,
  pause,
  requireAccess,
  resume,
  setCapability,
  setFolderProtected,
  setLimited,
  setLimitFolder,
  setRootOverride,
  resetRootOverrides,
  unlock,
  UNTIL_RESUMED,
} = await import('./access');
type AccessState = import('./access').AccessState;
type Capability = import('./protocol').Capability;
type PolicyConfig = import('./protocol').PolicyConfig;

const NOW = 1_800_000_000_000;
const MINUTE = 60_000;

function state(overrides: Partial<AccessState> = {}): AccessState {
  return { policy: DEFAULT_POLICY, ...overrides };
}

function window(start: number, minutes: number, scope: Capability[] = ['read', 'write', 'delete']) {
  return {
    unlockStartedAt: start,
    unlockSession: start,
    unlockExpiresAt: start + minutes * MINUTE,
    unlockScope: [...scope],
  };
}

function code(fn: () => void): string | undefined {
  try {
    fn();
    return undefined;
  } catch (error) {
    return (error as { code: string }).code;
  }
}

describe('checkAccess', () => {
  it('applies each setting outside a window', () => {
    const policy = {
      version: 1,
      capabilities: { read: 'always', write: 'silent', delete: 'not_offered' },
    } as const;
    const s = state({ policy });
    expect(code(() => checkAccess(s, 'read', NOW))).toBeUndefined();
    expect(code(() => checkAccess(s, 'write', NOW))).toBe('locked');
    expect(code(() => checkAccess(s, 'delete', NOW))).toBe('not_offered');
    expect(code(() => checkAccess(state(), 'read', NOW))).toBe('approval_required');
  });

  it('opens gated capabilities in scope while the window lasts', () => {
    const s = state(window(NOW, 5, ['read']));
    expect(code(() => checkAccess(s, 'read', NOW))).toBeUndefined();
    expect(code(() => checkAccess(s, 'read', NOW + 5 * MINUTE - 1))).toBeUndefined();
    expect(code(() => checkAccess(s, 'read', NOW + 5 * MINUTE))).toBe('approval_required');
    expect(code(() => checkAccess(s, 'write', NOW))).toBe('approval_required');
  });

  it('closes the window when the clock moves back or the browser restarted', () => {
    const s = state(window(NOW, 5));
    expect(code(() => checkAccess(s, 'read', NOW - 1))).toBe('approval_required');
    const restarted = state({ ...window(NOW, 5), unlockSession: undefined });
    expect(code(() => checkAccess(restarted, 'read', NOW))).toBe('approval_required');
  });

  it('never opens a capability that is not offered', () => {
    const policy = {
      version: 1,
      capabilities: { read: 'not_offered', write: 'prompt', delete: 'prompt' },
    } as const;
    expect(code(() => checkAccess(state({ policy, ...window(NOW, 5) }), 'read', NOW))).toBe(
      'not_offered',
    );
  });

  it('pause blocks everything, including always and open windows', () => {
    const policy = {
      version: 1,
      capabilities: { read: 'always', write: 'prompt', delete: 'prompt' },
    } as const;
    const s = state({ policy, ...window(NOW, 5), pausedUntil: NOW + MINUTE });
    expect(code(() => checkAccess(s, 'read', NOW))).toBe('paused');
    expect(code(() => checkAccess(s, 'write', NOW))).toBe('paused');
    expect(code(() => checkAccess(s, 'read', NOW + MINUTE))).toBeUndefined();
    const forever = state({ policy, pausedUntil: UNTIL_RESUMED });
    expect(code(() => checkAccess(forever, 'read', NOW + 1e12))).toBe('paused');
  });
});

describe('checkAccess after the user approved', () => {
  it('stands in for a window under prompt only', () => {
    const policy = {
      version: 1,
      capabilities: { read: 'prompt', write: 'silent', delete: 'not_offered' },
    } as const;
    const s = state({ policy });
    expect(code(() => checkAccess(s, 'read', NOW, true))).toBeUndefined();
    expect(code(() => checkAccess(s, 'write', NOW, true))).toBe('locked');
    expect(code(() => checkAccess(s, 'delete', NOW, true))).toBe('not_offered');
    const paused = state({ policy, pausedUntil: UNTIL_RESUMED });
    expect(code(() => checkAccess(paused, 'read', NOW, true))).toBe('paused');
  });
});

describe('describeAccess', () => {
  it('reports settings, an open window, and a pause', () => {
    expect(describeAccess(state(), NOW)).toEqual({ settings: DEFAULT_POLICY.capabilities });
    expect(describeAccess(state({ ...window(NOW, 5), pausedUntil: UNTIL_RESUMED }), NOW)).toEqual({
      settings: DEFAULT_POLICY.capabilities,
      unlock: {
        capabilities: ['read', 'write', 'delete'],
        expiresAt: new Date(NOW + 5 * MINUTE).toISOString(),
      },
      pause: {},
    });
    expect(describeAccess(state({ pausedUntil: NOW + MINUTE }), NOW).pause).toEqual({
      until: new Date(NOW + MINUTE).toISOString(),
    });
    expect(
      describeAccess(state({ ...window(NOW, 5), pausedUntil: NOW - 1 }), NOW + 5 * MINUTE),
    ).toEqual({ settings: DEFAULT_POLICY.capabilities });
  });
});

describe('stored state', () => {
  beforeEach(() => {
    fakeBrowser.reset();
  });

  it('defaults to every capability gated with a prompt', async () => {
    expect((await loadAccess()).policy).toEqual(DEFAULT_POLICY);
  });

  it('offers nothing while the stored policy is malformed', async () => {
    await fakeBrowser.storage.local.set({
      policy: { version: 2, capabilities: {}, protectedFolders: ['6'] },
      unlockStartedAt: NOW,
      unlockExpiresAt: NOW + 5 * MINUTE,
      unlockScope: ['read'],
    });
    await fakeBrowser.storage.session.set({ unlockSession: NOW });
    const state = await loadAccess();
    expect(state.policy).toEqual(LOCKED_POLICY);
    expect(() => checkAccess(state, 'read', NOW + 1)).toThrow('does not offer read');
  });

  it('unlock replaces the window over gated capabilities; lock closes it', async () => {
    const policy = {
      version: 1,
      capabilities: { read: 'always', write: 'silent', delete: 'prompt' },
    };
    await fakeBrowser.storage.local.set({ policy });
    expect(gatedCapabilities(policy.capabilities as never)).toEqual(['write', 'delete']);

    await unlock('1h', NOW);
    await unlock('1m', NOW + MINUTE);
    const opened = await loadAccess();
    expect(opened).toMatchObject({
      unlockStartedAt: NOW + MINUTE,
      unlockExpiresAt: NOW + 2 * MINUTE,
      unlockScope: ['write', 'delete'],
      unlockSession: NOW + MINUTE,
    });
    await expect(requireAccess('write', () => NOW + MINUTE)).resolves.toBeUndefined();

    await lock();
    const closed = await loadAccess();
    expect(closed.unlockStartedAt).toBeUndefined();
    expect(closed.unlockSession).toBeUndefined();
    await expect(requireAccess('write', () => NOW + MINUTE)).rejects.toMatchObject({
      code: 'locked',
    });
  });

  it('unlock can cover only some gated capabilities', async () => {
    await unlock('5m', NOW, ['read']);
    expect((await loadAccess()).unlockScope).toEqual(['read']);
    await expect(requireAccess('read', () => NOW)).resolves.toBeUndefined();
    await expect(requireAccess('write', () => NOW)).rejects.toMatchObject({
      code: 'approval_required',
    });
    await expect(requireAccess('write', () => NOW, true)).resolves.toBeUndefined();
  });

  it('checks several capabilities against one reading and one clock sample', async () => {
    await setCapability('write', 'silent');
    await setCapability('delete', 'always');
    await unlock('1m', NOW);
    // The window ends between the two samples a per-capability check took.
    const samples = [NOW + MINUTE - 1, NOW + MINUTE];
    let taken = 0;
    const clock = () => samples[Math.min(taken++, samples.length - 1)]!;
    await expect(requireAccess(['write', 'delete'], clock)).resolves.toBeUndefined();
    expect(taken).toBe(1);
    await expect(requireAccess(['write', 'delete'], () => NOW + MINUTE)).rejects.toMatchObject({
      code: 'locked',
    });
  });

  it('prefers a refusal over asking when several capabilities are checked', async () => {
    await setCapability('delete', 'not_offered');
    await expect(requireAccess(['write', 'delete'], () => NOW)).rejects.toMatchObject({
      code: 'not_offered',
    });
    await setCapability('delete', 'prompt');
    await expect(requireAccess(['write', 'delete'], () => NOW)).rejects.toMatchObject({
      code: 'approval_required',
    });
    await expect(requireAccess(['write', 'delete'], () => NOW, true)).resolves.toBeUndefined();
  });

  it('saves one setting at a time', async () => {
    await setCapability('read', 'always');
    await setCapability('delete', 'not_offered');
    expect((await loadAccess()).policy).toEqual({
      version: 1,
      capabilities: { read: 'always', write: 'prompt', delete: 'not_offered' },
    });
    await expect(requireAccess('delete', () => NOW)).rejects.toMatchObject({
      code: 'not_offered',
    });
    await expect(setCapability('write', 'sometimes' as never)).rejects.toThrow(
      'invalid capability setting',
    );
    await expect(setCapability('admin' as never, 'always')).rejects.toThrow(
      'invalid capability setting',
    );
    expect((await loadAccess()).policy.capabilities.write).toBe('prompt');
  });

  it('protects folders, keeping the rest of the policy', async () => {
    await setCapability('read', 'always');
    await setFolderProtected('10', true);
    await setFolderProtected('11', true);
    await setFolderProtected('10', true);
    expect((await loadAccess()).policy).toEqual({
      version: 1,
      capabilities: { read: 'always', write: 'prompt', delete: 'prompt' },
      protectedFolders: ['11', '10'],
    });
    await setCapability('write', 'silent');
    expect((await loadAccess()).policy.protectedFolders).toEqual(['11', '10']);
    await setFolderProtected('11', false);
    await setFolderProtected('10', false);
    expect((await loadAccess()).policy).not.toHaveProperty('protectedFolders');
    await expect(setFolderProtected('', true)).rejects.toThrow();
    for (let i = 0; i < 100; i++) {
      await setFolderProtected(`f${i}`, true);
    }
    await expect(setFolderProtected('f100', true)).rejects.toThrow('at most 100');
    expect((await loadAccess()).policy.protectedFolders).toHaveLength(100);
  });

  it('limits a capability to folders, keeping the rest of the policy', async () => {
    const limits = async () => (await loadAccess()).policy.folderLimits;
    await setFolderProtected('10', true);
    await expect(setLimitFolder('write', '5', true)).rejects.toThrow('not limited');
    await setLimited('write', true);
    expect(await limits()).toEqual({ write: [] });
    await setLimitFolder('write', '5', true);
    await setLimitFolder('write', '6', true);
    await setLimited('write', true);
    await setLimited('delete', true);
    await setCapability('write', 'always');
    expect((await loadAccess()).policy).toEqual({
      version: 1,
      capabilities: { read: 'prompt', write: 'always', delete: 'prompt' },
      protectedFolders: ['10'],
      folderLimits: { write: ['5', '6'], delete: [] },
    });
    // Taking out the last folder leaves none allowed, not all of them.
    await setLimitFolder('write', '5', false);
    await setLimitFolder('write', '6', false);
    expect(await limits()).toEqual({ write: [], delete: [] });
    for (let i = 0; i < 100; i++) {
      await setLimitFolder('write', `f${i}`, true);
    }
    await expect(setLimitFolder('write', 'f100', true)).rejects.toThrow('folder limit');
    await expect(setLimited('read' as 'write', true)).rejects.toThrow('folder limit');
    await setLimited('write', false);
    expect(await limits()).toEqual({ delete: [] });
    await setLimited('delete', false);
    expect((await loadAccess()).policy).not.toHaveProperty('folderLimits');
  });

  it('a call outside the folder limits is not offered, unless paused', async () => {
    const outside = (approved = false) => requireAccess('write', () => NOW, approved, 'outside');
    const refused = { code: 'not_offered', message: 'outside' };
    await expect(outside()).rejects.toMatchObject(refused);
    await expect(outside(true)).rejects.toMatchObject(refused);
    await setCapability('write', 'silent');
    await expect(outside()).rejects.toMatchObject(refused);
    await setCapability('write', 'always');
    await expect(outside()).rejects.toMatchObject(refused);
    await pause('resume', NOW);
    await expect(outside()).rejects.toMatchObject({ code: 'paused' });
  });

  it('overrides top-level folders, keeping the rest of the policy', async () => {
    await setFolderProtected('10', true);
    await setRootOverride('1', { role: 'other', readOnly: true });
    await setRootOverride('2', { hidden: true });
    await setRootOverride('1', { role: 'bar' });
    expect((await loadAccess()).policy).toEqual({
      version: 1,
      capabilities: DEFAULT_POLICY.capabilities,
      protectedFolders: ['10'],
      rootOverrides: [
        { id: '2', hidden: true },
        { id: '1', role: 'bar' },
      ],
    });
    await setRootOverride('2', {});
    expect((await loadAccess()).policy.rootOverrides).toEqual([{ id: '1', role: 'bar' }]);
    await setRootOverride('3', { hidden: true });
    await resetRootOverrides();
    expect((await loadAccess()).policy).not.toHaveProperty('rootOverrides');
    expect((await loadAccess()).policy.protectedFolders).toEqual(['10']);
    await expect(setRootOverride('', { hidden: true })).rejects.toThrow('override');
  });

  it('a capability taken out of an open window stays out when gated again', async () => {
    await unlock('1h', NOW);
    const set = vi.spyOn(fakeBrowser.storage.local, 'set');
    await setCapability('delete', 'not_offered');
    expect(set).toHaveBeenCalledTimes(1);
    expect(set.mock.calls[0]![0]).toMatchObject({ unlockScope: ['read', 'write'] });
    set.mockRestore();
    expect((await loadAccess()).unlockScope).toEqual(['read', 'write']);
    await setCapability('delete', 'prompt');
    const state = await loadAccess();
    expect(state.unlockScope).toEqual(['read', 'write']);
    expect(state.unlockExpiresAt).toBe(NOW + 60 * MINUTE);
    await expect(requireAccess('delete', () => NOW + MINUTE)).rejects.toMatchObject({
      code: 'approval_required',
    });
    await expect(requireAccess('write', () => NOW + MINUTE)).resolves.toBeUndefined();
  });

  it('imports a reviewed policy in one write that only narrows an open window', async () => {
    await unlock('1h', NOW, ['read', 'write']);
    const basis = JSON.stringify((await loadAccess()).policy);
    const policy: PolicyConfig = {
      version: 1,
      capabilities: { read: 'silent', write: 'always', delete: 'prompt' },
      protectedFolders: ['10'],
    };
    const set = vi.spyOn(fakeBrowser.storage.local, 'set');
    await importPolicy(policy, basis);
    expect(set.mock.calls).toEqual([[{ policy, unlockScope: ['read'] }]]);
    set.mockRestore();
    expect((await loadAccess()).policy).toEqual(policy);
  });

  it('refuses an import reviewed against other settings, or an invalid one', async () => {
    const basis = JSON.stringify((await loadAccess()).policy);
    const looser: PolicyConfig = {
      version: 1,
      capabilities: { read: 'always', write: 'always', delete: 'always' },
    };
    await setFolderProtected('10', true);
    const stored = (await loadAccess()).policy;
    await expect(importPolicy(looser, basis)).rejects.toThrow('changed');
    await expect(importPolicy({ ...looser, version: 2 }, JSON.stringify(stored))).rejects.toThrow(
      'invalid',
    );
    expect((await loadAccess()).policy).toEqual(stored);
  });

  it('pauses for a while or until resumed', async () => {
    await pause('15m', NOW);
    expect((await loadAccess()).pausedUntil).toBe(NOW + 15 * MINUTE);
    await pause('resume', NOW);
    expect((await loadAccess()).pausedUntil).toBe(UNTIL_RESUMED);
    await resume();
    expect((await loadAccess()).pausedUntil).toBeUndefined();
  });

  it('a clock that moved back closes the window for good', async () => {
    await unlock('5m', NOW);
    await expect(requireAccess('read', () => NOW - 1)).rejects.toMatchObject({
      code: 'approval_required',
    });
    await expect(requireAccess('read', () => NOW + MINUTE)).rejects.toMatchObject({
      code: 'approval_required',
    });
    expect((await loadAccess()).unlockStartedAt).toBeUndefined();
  });

  it('runs gate changes in order, so Lock wins over an earlier Unlock', async () => {
    const opening = unlock('5m', NOW);
    const locking = lock();
    const checking = requireAccess('read', () => NOW);
    await Promise.all([opening, locking]);
    await expect(checking).rejects.toMatchObject({ code: 'approval_required' });
    expect((await loadAccess()).unlockStartedAt).toBeUndefined();

    void pause('15m', NOW);
    await expect(requireAccess('read', () => NOW)).rejects.toMatchObject({ code: 'paused' });
  });

  it('fails closed on malformed stored state', async () => {
    await fakeBrowser.storage.session.set({ unlockSession: NOW });
    const window = {
      unlockStartedAt: NOW,
      unlockExpiresAt: NOW + 5 * MINUTE,
      unlockScope: ['read'],
    };
    const malformed: Record<string, unknown>[] = [
      { unlockExpiresAt: NOW + 2 * 60 * MINUTE },
      { unlockExpiresAt: String(NOW + MINUTE) },
      { unlockScope: 'read' },
      { unlockScope: ['read', 'admin'] },
      { unlockStartedAt: NOW + 0.5 },
    ];
    for (const bad of malformed) {
      await fakeBrowser.storage.local.set({ ...window, ...bad });
      const state = await loadAccess();
      expect(state.unlockStartedAt, JSON.stringify(bad)).toBeUndefined();
      expect(() => checkAccess(state, 'read', NOW + 1)).toThrow();
    }
    await fakeBrowser.storage.local.set({ ...window, pausedUntil: 'soon' });
    const state = await loadAccess();
    expect(state.unlockStartedAt).toBe(NOW);
    expect(state.pausedUntil).toBe(UNTIL_RESUMED);
  });
});
