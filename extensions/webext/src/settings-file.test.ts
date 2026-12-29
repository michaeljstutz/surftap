import { fakeBrowser } from 'wxt/testing/fake-browser';
import { describe, expect, it, vi } from 'vite-plus/test';
import type { TreeNode } from './bookmarks';
import type { PolicyConfig } from './protocol';
import { exportSettings, parseSettings, planImport, type SettingsFile } from './settings-file';

vi.mock('wxt/browser', () => ({ browser: fakeBrowser }));

const folder = (id: string, title: string, children: TreeNode[] = []): TreeNode => ({
  id,
  title,
  children,
});
const root = (id: string, folderType: string, children: TreeNode[] = [], rest: object = {}) => ({
  ...folder(id, `Title ${id}`, children),
  folderType,
  ...rest,
});
const top = (...children: TreeNode[]): TreeNode[] => [folder('0', '', children)];

const capabilities: PolicyConfig['capabilities'] = {
  read: 'prompt',
  write: 'prompt',
  delete: 'prompt',
};
const policy = (rest: Partial<PolicyConfig> = {}): PolicyConfig => ({
  version: 1,
  capabilities,
  ...rest,
});
const settings = (rest: Partial<SettingsFile> = {}): SettingsFile => ({
  format: 'surftap-settings',
  version: 1,
  capabilities,
  protectedFolders: [],
  rootOverrides: [],
  ...rest,
});

const chromium = top(
  root('1', 'bookmarks-bar', [
    folder('6', 'Work', [folder('9', 'Clients'), folder('10', 'a/b')]),
    { id: '5', title: 'Clients', url: 'https://clients.test/' },
  ]),
  root('2', 'other'),
  root('4', 'vendor'),
);
const firefox: TreeNode[] = [
  {
    ...folder('root________', ''),
    type: 'folder',
    children: [
      {
        ...folder('menu________', 'Bookmarks Menu'),
        type: 'folder',
      },
      {
        ...folder('toolbar_____', 'Bookmarks Toolbar'),
        type: 'folder',
        children: [
          { id: 'sep', title: 'Work', type: 'separator' },
          {
            ...folder('ffWork', 'Work', [{ ...folder('ffClients', 'Clients'), type: 'folder' }]),
            type: 'folder',
          },
        ],
      },
      { ...folder('unfiled_____', 'Other Bookmarks'), type: 'folder' },
    ],
  },
];

describe('settings export', () => {
  it('names folders by role and title, never by ID', () => {
    const { file, omitted } = exportSettings(
      policy({
        protectedFolders: ['9'],
        rootOverrides: [
          { id: '2', readOnly: true },
          { id: '4', role: 'menu', hidden: false },
        ],
      }),
      chromium,
    );
    expect(omitted).toBe(0);
    expect(file).toEqual(
      settings({
        protectedFolders: [{ root: { role: 'bar' }, path: ['Work', 'Clients'] }],
        rootOverrides: [
          { root: { role: 'other' }, readOnly: true },
          { root: { title: 'Title 4' }, role: 'menu' },
        ],
      }),
    );
    expect(parseSettings(JSON.stringify(file))).toEqual(file);
  });

  it('counts settings for folders that no longer exist', () => {
    const { file, omitted } = exportSettings(
      policy({ protectedFolders: ['9', 'gone'], rootOverrides: [{ id: 'gone', hidden: true }] }),
      chromium,
    );
    expect(omitted).toBe(2);
    expect(file.protectedFolders).toHaveLength(1);
    expect(file.rootOverrides).toEqual([]);
  });
});

describe('folder limits in a settings file', () => {
  const nested = (): TreeNode[] => {
    const tree = structuredClone(chromium);
    const link = (node: TreeNode): void =>
      node.children?.forEach((child) => {
        child.parentId = node.id;
        link(child);
      });
    link(tree[0]!);
    return tree;
  };
  const bar = { role: 'bar' as const };
  const work = { root: bar, path: ['Work'] };

  it('are exported by path, keeping a limit whose folders are gone', () => {
    const { file, omitted } = exportSettings(
      policy({ folderLimits: { write: ['9', '1'], delete: ['gone'] } }),
      nested(),
    );
    expect(omitted).toBe(1);
    expect(file.folderLimits).toEqual({
      write: [
        { root: bar, path: [] },
        { root: bar, path: ['Work', 'Clients'] },
      ],
      delete: [],
    });
    expect(parseSettings(JSON.stringify(file))).toEqual(file);
    const plan = planImport(file, policy(), firefox);
    expect(plan.policy.folderLimits).toEqual({ write: ['toolbar_____', 'ffClients'], delete: [] });
    expect(plan.changes).toEqual([
      {
        text: 'Agents may write in only /bar, /bar/Work/Clients, was every folder',
        loosens: false,
      },
      { text: 'Agents may delete in no folder, was every folder', loosens: false },
    ]);
  });

  it('stay when the file does not mention them', () => {
    const current = policy({ folderLimits: { write: ['6'], delete: ['9'] } });
    expect(planImport(settings(), current, nested())).toMatchObject({
      policy: { folderLimits: { write: ['6'], delete: ['9'] } },
      changes: [],
    });
    const file = settings({ folderLimits: { delete: [] } });
    expect(planImport(file, current, nested()).policy.folderLimits).toEqual({
      write: ['6'],
      delete: [],
    });
  });

  it('allow nothing in place of a folder that is missing or has a namesake', () => {
    const tree = top(
      root('1', 'bookmarks-bar', [folder('a', 'Work'), folder('b', 'Work')]),
      root('2', 'other'),
    );
    const missing = { root: { role: 'other' as const }, path: ['Inbox'] };
    const file = settings({ folderLimits: { write: [work, missing] } });
    const plan = planImport(file, policy(), tree);
    expect(plan.policy.folderLimits).toEqual({ write: [] });
    expect(plan.unmatched).toEqual([
      'Folder to write in: /bar/Work',
      'Folder to write in: /other/Inbox',
    ]);
  });

  it.each([
    ['wider', ['9'], true],
    ['elsewhere', ['2'], true],
    ['narrower', ['1'], false],
    ['wider from a folder that is gone', ['gone'], true],
  ])('are marked as more access when %s', (_, write, loosens) => {
    const file = settings({ folderLimits: { write: [work] } });
    const plan = planImport(file, policy({ folderLimits: { write } }), nested());
    expect(plan.policy.folderLimits).toEqual({ write: ['6'] });
    expect(plan.changes).toMatchObject([{ loosens }]);
  });

  it('are not a change when they are the same', () => {
    const file = settings({ folderLimits: { write: [work] } });
    const current = policy({ folderLimits: { write: ['6'] } });
    expect(planImport(file, current, nested()).changes).toEqual([]);
  });

  it.each<[unknown, string]>([
    [{ read: [] }, 'unknown field "read"'],
    [{ write: null }, 'folderLimits.write'],
    [{ write: [{ root: bar, path: 'Work' }] }, 'folderLimits.write[0].path'],
    [{ write: Array.from({ length: 101 }, () => work) }, 'at most 100'],
    [null, 'folderLimits'],
  ])('are refused when malformed: %j', (folderLimits, message) => {
    expect(() => parseSettings(JSON.stringify({ ...settings(), folderLimits }))).toThrow(message);
  });
});

describe('settings file reading', () => {
  it.each<[string, unknown, string]>([
    ['another JSON file', { version: 1 }, 'not a SurfTap settings file'],
    ['null', null, 'not a SurfTap settings file'],
    ['a newer version', { ...settings(), version: 2, extra: 1 }, 'newer SurfTap'],
    ['a bad version', { ...settings(), version: '1' }, 'version is not valid'],
    ['an unknown field', { ...settings(), tabs: true }, 'unknown field "tabs"'],
    [
      'an unknown capability',
      settings({ capabilities: { ...capabilities, tabs: 'always' } as never }),
      'unknown field "tabs"',
    ],
    [
      'a missing capability',
      settings({ capabilities: { read: 'prompt' } as never }),
      'capabilities',
    ],
    [
      'an unknown setting',
      settings({ capabilities: { ...capabilities, read: 'sometimes' as never } }),
      'capabilities',
    ],
    ['a missing list', { ...settings(), protectedFolders: undefined }, 'protectedFolders'],
    [
      'too many folders',
      settings({
        protectedFolders: Array.from({ length: 101 }, () => ({
          root: { role: 'bar' as const },
          path: ['x'],
        })),
      }),
      'at most 100',
    ],
    [
      'an empty path',
      settings({ protectedFolders: [{ root: { role: 'bar' }, path: [] }] }),
      'protectedFolders[0].path',
    ],
    [
      'an unknown role',
      settings({ protectedFolders: [{ root: { role: 'shelf' as never }, path: ['x'] }] }),
      'protectedFolders[0].root',
    ],
    [
      'an override that changes nothing',
      settings({ rootOverrides: [{ root: { role: 'bar' }, hidden: false }] }),
      'rootOverrides[0]',
    ],
    [
      'an override with a folder ID',
      settings({ rootOverrides: [{ root: { role: 'bar' }, hidden: true, id: '1' } as never] }),
      'unknown field "id"',
    ],
  ])('rejects %s', (_, file, message) => {
    expect(() => parseSettings(JSON.stringify(file))).toThrow(message);
  });

  it('rejects text that is not JSON', () => {
    expect(() => parseSettings('{')).toThrow('not JSON');
  });
});

describe('import plan', () => {
  it('finds folders in another browser by role and path', () => {
    const { file } = exportSettings(
      policy({ protectedFolders: ['9', '10'], rootOverrides: [{ id: '2', hidden: true }] }),
      chromium,
    );
    const plan = planImport(file, policy(), firefox);
    expect(plan.policy.protectedFolders).toEqual(['ffClients']);
    expect(plan.policy.rootOverrides).toEqual([{ id: 'unfiled_____', hidden: true }]);
    expect(plan.unmatched).toEqual(['Protected folder /bar/Work/a\\/b']);
    expect(plan.changes).toEqual([
      { text: 'Protect /bar/Work/Clients', loosens: false },
      {
        text: 'Top-level folder "Other Bookmarks": /other, role other, writable, hidden; was /other, role other, writable',
        loosens: false,
      },
    ]);
  });

  it('protects every folder a path could mean, but no bookmark', () => {
    const tree = top(
      root('1', 'bookmarks-bar', [folder('a', 'Work'), folder('b', 'Work')], { syncing: true }),
      root('11', 'bookmarks-bar', [folder('c', 'Work')], { syncing: false }),
    );
    const file = settings({ protectedFolders: [{ root: { role: 'bar' }, path: ['Work'] }] });
    expect(planImport(file, policy(), tree).policy.protectedFolders).toEqual(['a', 'b', 'c']);

    const bookmark = settings({ protectedFolders: [{ root: { role: 'bar' }, path: ['Clients'] }] });
    const plan = planImport(bookmark, policy(), chromium);
    expect(plan.policy).not.toHaveProperty('protectedFolders');
    expect(plan.unmatched).toEqual(['Protected folder /bar/Clients']);
  });

  it('keeps protections and overrides the file does not mention', () => {
    const current = policy({
      protectedFolders: ['9', 'gone'],
      rootOverrides: [
        { id: '1', readOnly: true },
        { id: '2', hidden: true },
      ],
    });
    const file = settings({ rootOverrides: [{ root: { role: 'bar' }, hidden: true }] });
    const plan = planImport(file, current, chromium);
    expect(plan.policy.protectedFolders).toEqual(['9', 'gone']);
    expect(plan.policy.rootOverrides).toEqual([
      { id: '1', hidden: true },
      { id: '2', hidden: true },
    ]);
  });

  it.each([
    ['not_offered', 'silent', true],
    ['silent', 'prompt', true],
    ['prompt', 'always', true],
    ['always', 'prompt', false],
    ['prompt', 'silent', false],
    ['silent', 'not_offered', false],
  ] as const)('a capability going from %s to %s loosens: %s', (from, to, loosens) => {
    const plan = planImport(
      settings({ capabilities: { ...capabilities, write: to } }),
      policy({ capabilities: { ...capabilities, write: from } }),
      chromium,
    );
    expect(plan.changes).toEqual([{ text: expect.stringMatching(/^Write: /), loosens }]);
  });

  it('marks a top-level folder that becomes writable or visible', () => {
    const vendor = settings({ rootOverrides: [{ root: { title: 'Title 4' }, role: 'menu' }] });
    expect(planImport(vendor, policy(), chromium).changes).toEqual([
      {
        text: 'Top-level folder "Title 4": /menu, role menu, writable; was /x-4, no role, read-only',
        loosens: true,
      },
    ]);
    const shown = settings({ rootOverrides: [{ root: { role: 'other' }, readOnly: true }] });
    const hidden = policy({ rootOverrides: [{ id: '2', hidden: true }] });
    expect(planImport(shown, hidden, chromium).changes).toMatchObject([{ loosens: true }]);
  });

  it('lists an override that has no effect yet', () => {
    const file = settings({ rootOverrides: [{ root: { role: 'other' }, role: 'other' }] });
    const plan = planImport(file, policy(), chromium);
    expect(plan.policy.rootOverrides).toEqual([{ id: '2', role: 'other' }]);
    expect(plan.changes).toEqual([
      { text: expect.stringContaining('override saved'), loosens: false },
    ]);
    expect(planImport(file, plan.policy, chromium).changes).toEqual([]);
  });

  it('skips an override unless exactly one top-level folder fits it', () => {
    const both = top(
      root('1', 'bookmarks-bar', [], { syncing: true }),
      root('11', 'bookmarks-bar', [], { syncing: false }),
    );
    const local = settings({
      rootOverrides: [{ root: { role: 'bar', storage: 'local' }, hidden: true }],
    });
    expect(planImport(local, policy(), both).policy.rootOverrides).toEqual([
      { id: '11', hidden: true },
    ]);
    const either = settings({ rootOverrides: [{ root: { role: 'bar' }, hidden: true }] });
    expect(planImport(either, policy(), both)).toMatchObject({
      changes: [],
      unmatched: ['Top-level folder /bar: hidden'],
    });
    // Two overrides from a browser with both bars, imported where there is one.
    const two = settings({
      rootOverrides: [
        { root: { role: 'bar', storage: 'account' }, hidden: true },
        { root: { role: 'bar', storage: 'local' }, readOnly: true },
      ],
    });
    const plan = planImport(two, policy(), chromium);
    expect(plan.policy).not.toHaveProperty('rootOverrides');
    expect(plan.unmatched).toEqual([
      'Top-level folder /bar: hidden',
      'Top-level folder /bar: read-only',
    ]);
  });

  it('refuses to go over the protected folder limit', () => {
    const current = policy({ protectedFolders: Array.from({ length: 100 }, (_, i) => `old${i}`) });
    const file = settings({ protectedFolders: [{ root: { role: 'bar' }, path: ['Work'] }] });
    expect(() => planImport(file, current, chromium)).toThrow('101 folders');
  });
});
