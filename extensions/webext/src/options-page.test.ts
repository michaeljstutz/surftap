// @vitest-environment happy-dom
import { fakeBrowser } from 'wxt/testing/fake-browser';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vite-plus/test';
import type { TreeNode } from './bookmarks';
import { byId, change, loadPage, settle } from './testing/page';

vi.mock('wxt/browser', () => ({ browser: fakeBrowser }));

const tree: TreeNode[] = [
  {
    id: '0',
    title: '',
    children: [
      {
        id: '1',
        title: 'Bar',
        folderType: 'bookmarks-bar',
        children: [
          { id: '5', title: 'Rust', url: 'https://rust-lang.org/' },
          {
            id: '6',
            title: 'Dev',
            children: [
              { id: '7', title: 'Docs', url: 'https://docs.rs/' },
              { id: '9', title: 'Inner', children: [] },
            ],
          },
        ],
      },
      { id: '2', title: 'Other', folderType: 'other', children: [] },
      {
        id: '4',
        title: 'Vendor',
        folderType: 'vendor',
        children: [{ id: '8', title: 'Deal', url: 'https://deal.test/' }],
      },
    ],
  },
];

const policy = (rest: object = {}) => ({
  policy: {
    version: 1,
    capabilities: { read: 'prompt', write: 'prompt', delete: 'prompt' },
    ...rest,
  },
});

/** The checkbox for folder `title` in the protected-folders list. */
function folderBox(title: string): HTMLInputElement {
  const label = [...byId('protected').querySelectorAll('label')].find(
    (each) => each.textContent?.trim() === title,
  );
  if (!label) {
    throw new Error(`no folder ${title}`);
  }
  return label.querySelector('input')!;
}

/** The fieldset for top-level folder `title`. */
function rootSet(title: string): HTMLFieldSetElement {
  const found = [...byId('roots').querySelectorAll('fieldset')].find(
    (each) => each.querySelector('legend')?.textContent === title,
  );
  if (!found) {
    throw new Error(`no top-level folder ${title}`);
  }
  return found;
}

describe('settings page', () => {
  beforeEach(() => {
    fakeBrowser.reset();
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('shows and saves one capability setting at a time', async () => {
    await fakeBrowser.storage.local.set(
      policy({ capabilities: { read: 'always', write: 'silent', delete: 'not_offered' } }),
    );
    const { sent, confirm } = await loadPage('options', { tree });
    const checked = [...document.querySelectorAll<HTMLInputElement>('#access input:checked')];
    expect(checked.map((input) => [input.name, input.value])).toEqual([
      ['read', 'always'],
      ['write', 'silent'],
      ['delete', 'not_offered'],
    ]);

    change(document.querySelector<HTMLInputElement>('input[name="read"][value="prompt"]')!, true);
    await settle();
    expect(sent).toEqual([{ type: 'set-capability', capability: 'read', setting: 'prompt' }]);
    expect(confirm).not.toHaveBeenCalled();
    expect(byId('saved').textContent).toBe('Saved.');
  });

  it.each(['write', 'delete'])(
    'asks before letting agents %s without asking',
    async (capability) => {
      const declined = await loadPage('options', { tree, confirms: false });
      const always = () =>
        document.querySelector<HTMLInputElement>(`input[name="${capability}"][value="always"]`)!;
      change(always(), true);
      await settle();
      expect(declined.confirm).toHaveBeenCalledWith(
        `Let agents ${capability} bookmarks without asking you?`,
      );
      expect(declined.sent).toEqual([]);
      // Declining puts the stored setting back.
      expect(
        document.querySelector<HTMLInputElement>(`input[name="${capability}"]:checked`)!.value,
      ).toBe('prompt');

      const accepted = await loadPage('options', { tree });
      change(always(), true);
      await settle();
      expect(accepted.sent).toEqual([{ type: 'set-capability', capability, setting: 'always' }]);
    },
  );

  it('reports a change the background refused', async () => {
    const { sent } = await loadPage('options', { tree, reply: false });
    change(document.querySelector<HTMLInputElement>('input[name="delete"][value="silent"]')!, true);
    await settle();
    expect(sent).toHaveLength(1);
    expect(byId('saved').textContent).toBe('Not saved.');
  });

  it('protects folders and covers the folders inside them', async () => {
    await fakeBrowser.storage.local.set(policy({ protectedFolders: ['6'] }));
    const { sent, confirm } = await loadPage('options', { tree });
    expect(folderBox('Dev')).toMatchObject({ checked: true, disabled: false });
    expect(folderBox('Inner')).toMatchObject({ checked: true, disabled: true });
    // Top-level folders are headings, not choices.
    expect(() => folderBox('Bar')).toThrow();

    change(folderBox('Dev'), false);
    await settle();
    expect(confirm).toHaveBeenCalledWith('Let agents see and change "Dev" again?');
    expect(sent).toEqual([{ type: 'protect-folder', id: '6', protected: false }]);
    expect(byId('protected-status').textContent).toBe('Saved.');
  });

  it('keeps a folder protected when the user does not confirm', async () => {
    await fakeBrowser.storage.local.set(policy({ protectedFolders: ['6'] }));
    const { sent } = await loadPage('options', { tree, confirms: false });
    change(folderBox('Dev'), false);
    await settle();
    expect(sent).toEqual([]);
    expect(folderBox('Dev').checked).toBe(true);
  });

  it('forgets protected folders that no longer exist', async () => {
    await fakeBrowser.storage.local.set(policy({ protectedFolders: ['6', 'gone1', 'gone2'] }));
    const { sent } = await loadPage('options', { tree });
    expect(byId('protected').textContent).toContain('2 protected folders no longer exist.');
    [...byId('protected').querySelectorAll('button')]
      .find((button) => button.textContent === 'Forget them')!
      .click();
    await settle();
    expect(sent).toEqual([
      { type: 'protect-folder', id: 'gone1', protected: false },
      { type: 'protect-folder', id: 'gone2', protected: false },
    ]);
  });

  it('previews each top-level folder with its detected and current reading', async () => {
    await fakeBrowser.storage.local.set(policy({ rootOverrides: [{ id: '2', readOnly: true }] }));
    await loadPage('options', { tree });
    const text = (title: string) =>
      [...rootSet(title).querySelectorAll('p')].map((p) => p.textContent);
    expect(text('Bar')).toEqual([
      'ID 1, 2 items: Rust, Dev',
      'Detected: /bar, role bar, writable',
      'Now: /bar, role bar, writable',
    ]);
    expect(text('Other')).toEqual([
      'ID 2, 0 items',
      'Detected: /other, role other, writable',
      'Now: /other, role other, read-only',
    ]);
    expect(text('Vendor')[1]).toBe('Detected: /x-4, no role, read-only');
    expect(rootSet('Other').querySelector<HTMLInputElement>('input')!.checked).toBe(true);
  });

  it('asks before a role makes an unknown top-level folder writable', async () => {
    const { sent, confirm } = await loadPage('options', { tree, confirms: false });
    change(rootSet('Vendor').querySelector('select')!, 'bar');
    await settle();
    // Both are bar now, so the paths are qualified.
    expect(confirm).toHaveBeenCalledWith('Let agents change "Vendor" as /bar.x-4?');
    expect(sent).toEqual([]);
    expect(rootSet('Vendor').querySelector('select')!.value).toBe('');
  });

  it('saves a top-level folder override', async () => {
    const { sent, confirm } = await loadPage('options', { tree });
    change(rootSet('Bar').querySelectorAll('input')[0]!, true);
    await settle();
    // Redrawn from storage, which the stub background leaves alone.
    change(rootSet('Bar').querySelectorAll('input')[1]!, true);
    await settle();
    expect(confirm).not.toHaveBeenCalled();
    expect(sent).toEqual([
      { type: 'set-root-override', id: '1', override: { readOnly: true } },
      { type: 'set-root-override', id: '1', override: { hidden: true } },
    ]);
    expect(byId('roots-status').textContent).toBe('Saved.');
  });

  it('asks before showing a hidden top-level folder again', async () => {
    await fakeBrowser.storage.local.set(policy({ rootOverrides: [{ id: '1', hidden: true }] }));
    const { sent, confirm } = await loadPage('options', { tree });
    change(rootSet('Bar').querySelectorAll('input')[1]!, false);
    await settle();
    expect(confirm).toHaveBeenCalledWith('Let agents see "Bar" again?');
    expect(sent).toEqual([{ type: 'set-root-override', id: '1', override: {} }]);
  });

  it('asks before a reset gives back writing or shows hidden folders', async () => {
    await fakeBrowser.storage.local.set(
      policy({
        rootOverrides: [
          { id: '2', readOnly: true },
          { id: '1', hidden: true },
          { id: 'gone', role: 'menu' },
        ],
      }),
    );
    const { sent, confirm } = await loadPage('options', { tree });
    expect(byId('roots').textContent).toContain(
      '1 override is for a folder that no longer exists.',
    );
    const reset = [...byId('roots').querySelectorAll('button')].find(
      (button) => button.textContent === 'Reset to detected',
    )!;
    confirm.mockReturnValueOnce(false);
    reset.click();
    await settle();
    expect(confirm).toHaveBeenLastCalledWith('Let agents change "Other" again?');
    expect(sent).toEqual([]);

    reset.click();
    await settle();
    expect(confirm.mock.calls.slice(1)).toEqual([
      ['Let agents change "Other" again?'],
      ['Let agents see hidden folders again?'],
    ]);
    expect(sent).toEqual([{ type: 'reset-root-overrides' }]);
  });

  it('shows the hub and redraws when bookmarks change', async () => {
    await fakeBrowser.storage.local.set({
      hub: {
        hubId: 'h',
        hubPublicKey: 'k',
        wsUrl: 'ws://127.0.0.1:8277/ws',
        instanceId: 'i',
        targetKey: 'mac/brave/main',
      },
    });
    await fakeBrowser.storage.session.set({
      connection: { state: 'connected', targetKey: 'mac/brave/main', hubVersion: '1.2.3' },
    });
    const { fire } = await loadPage('options', { tree });
    expect(byId('version').textContent).toBe('0.0.1-nightly.1');
    expect(byId('hub').textContent).toContain('Hub version: 1.2.3');
    expect(byId('hub').textContent).toContain('Target: mac/brave/main');
    expect(byId('hub').textContent).toContain('Hub: ws://127.0.0.1:8277/ws');

    const other = tree[0]!.children![1]!.children!;
    for (const event of ['onCreated', 'onRemoved', 'onChanged', 'onMoved'] as const) {
      other.push({ id: '10', title: `After ${event}`, children: [] });
      try {
        fire(event);
        await settle();
        expect(folderBox(`After ${event}`).checked, event).toBe(false);
      } finally {
        other.pop();
      }
    }
  });

  it('says when the browser is not paired', async () => {
    await loadPage('options', { tree });
    expect(byId('hub').textContent).toContain('Not paired.');
    expect(byId('hub').textContent).not.toContain('Hub version');
  });
});
