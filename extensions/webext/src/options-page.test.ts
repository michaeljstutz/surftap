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

function limitControl(capability: 'write' | 'delete', text: string): HTMLInputElement {
  const label = [...byId('limits').querySelectorAll('label')].find(
    (each) =>
      each.textContent?.trim() === text &&
      each.closest('fieldset')!.querySelector(`input[name="limit-${capability}"]`),
  );
  if (!label) {
    throw new Error(`no ${text} for ${capability}`);
  }
  return label.querySelector('input')!;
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

  it('limits a capability to chosen folders', async () => {
    const { sent, confirm } = await loadPage('options', { tree });
    expect(limitControl('write', 'Everywhere').checked).toBe(true);
    expect(() => limitControl('write', 'Dev')).toThrow();
    change(limitControl('write', 'Only in chosen folders'), true);
    await settle();
    expect(confirm).not.toHaveBeenCalled();
    expect(sent).toEqual([{ type: 'limit-capability', capability: 'write', limited: true }]);
    expect(byId('limits-status').textContent).toBe('Saved.');
  });

  it('offers only folders agents could change, and covers the ones inside', async () => {
    await fakeBrowser.storage.local.set(
      policy({
        folderLimits: { write: ['6'], delete: ['2', 'gone'] },
        rootOverrides: [{ id: '2', hidden: true }],
      }),
    );
    const { sent } = await loadPage('options', { tree });
    expect(limitControl('write', 'Dev')).toMatchObject({ checked: true, disabled: false });
    expect(limitControl('write', 'Inner')).toMatchObject({ checked: true, disabled: true });
    expect(limitControl('write', 'Bar').checked).toBe(false);
    expect(() => limitControl('write', 'Vendor')).toThrow();
    expect(() => limitControl('write', 'Other')).toThrow();
    expect(byId('limits').textContent).toContain('2 chosen folders are gone, protected');
    expect(byId('limits').textContent).toContain('Agents cannot delete anywhere.');
    expect(byId('limits').textContent).not.toContain('Agents cannot write anywhere.');

    change(limitControl('write', 'Bar'), true);
    byId('limits').querySelector('button')!.click();
    await settle();
    expect(sent).toEqual([
      { type: 'limit-folder', capability: 'write', id: '1', on: true },
      { type: 'limit-folder', capability: 'delete', id: '2', on: false },
      { type: 'limit-folder', capability: 'delete', id: 'gone', on: false },
    ]);
  });

  it('asks before lifting a folder limit', async () => {
    await fakeBrowser.storage.local.set(policy({ folderLimits: { delete: ['6'] } }));
    const { sent, confirm } = await loadPage('options', { tree });
    confirm.mockReturnValueOnce(false);
    change(limitControl('delete', 'Everywhere'), true);
    await settle();
    expect(confirm).toHaveBeenCalledWith('Let agents delete in every folder you do not protect?');
    expect(sent).toEqual([]);
    expect(limitControl('delete', 'Only in chosen folders').checked).toBe(true);
    change(limitControl('delete', 'Everywhere'), true);
    await settle();
    expect(sent).toEqual([{ type: 'limit-capability', capability: 'delete', limited: false }]);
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

  describe('export and import', () => {
    const settings = (rest: object = {}) => ({
      format: 'surftap-settings',
      version: 1,
      capabilities: { read: 'prompt', write: 'prompt', delete: 'prompt' },
      protectedFolders: [],
      rootOverrides: [],
      ...rest,
    });
    async function choose(contents: unknown): Promise<void> {
      const input = byId<HTMLInputElement>('import-file');
      const text = typeof contents === 'string' ? contents : JSON.stringify(contents);
      Object.defineProperty(input, 'files', {
        configurable: true,
        value: [new File([text], 'settings.json')],
      });
      input.dispatchEvent(new Event('change'));
      await settle();
    }

    it('exports a file and says what it left out', async () => {
      await fakeBrowser.storage.local.set(policy({ protectedFolders: ['6', 'gone'] }));
      await loadPage('options', { tree });
      const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
      byId('export').click();
      await settle();
      const link = click.mock.contexts[0] as HTMLAnchorElement;
      click.mockRestore();
      expect(link.download).toBe('surftap-settings.json');
      expect(JSON.parse(decodeURIComponent(link.href.split(',').slice(1).join(',')))).toEqual(
        settings({ protectedFolders: [{ root: { role: 'bar' }, path: ['Dev'] }] }),
      );
      expect(byId('transfer-status').textContent).toBe(
        'Exported without the settings for 1 folder that no longer exists.',
      );
    });

    it('does not export settings it cannot read', async () => {
      await fakeBrowser.storage.local.set({ policy: { version: 99 } });
      await loadPage('options', { tree });
      const click = vi.spyOn(HTMLAnchorElement.prototype, 'click');
      byId('export').click();
      await settle();
      expect(click).not.toHaveBeenCalled();
      click.mockRestore();
      expect(byId('transfer-status').textContent).toContain('cannot be read');
    });

    it('previews an import and applies a stricter one without another question', async () => {
      const { sent, confirm } = await loadPage('options', { tree });
      await choose(settings({ protectedFolders: [{ root: { role: 'bar' }, path: ['Dev'] }] }));
      expect(byId('import-preview').hidden).toBe(false);
      expect(byId('import-changes').textContent).toBe('Protect /bar/Dev');
      expect(byId('import-unmatched').hidden).toBe(true);
      expect(sent).toEqual([]);

      const { policy: stored } = policy();
      byId('import-apply').click();
      byId('import-apply').click();
      await settle();
      expect(confirm).not.toHaveBeenCalled();
      expect(sent).toEqual([
        {
          type: 'import-settings',
          policy: { ...stored, protectedFolders: ['6'] },
          basis: JSON.stringify(stored),
        },
      ]);
      expect(byId('import-preview').hidden).toBe(true);
      expect(byId('transfer-status').textContent).toBe('Imported.');
    });

    it('asks before loosening access or skipping a folder', async () => {
      const { sent, confirm } = await loadPage('options', { tree, confirms: false });
      await choose(
        settings({
          capabilities: { read: 'silent', write: 'always', delete: 'prompt' },
          protectedFolders: [{ root: { role: 'bar' }, path: ['Missing'] }],
        }),
      );
      expect([...byId('import-changes').children].map((li) => li.textContent)).toEqual([
        'Read: Only while unlocked, was Ask first',
        'Write: Always, was Ask first Gives agents more access.',
      ]);
      expect(byId('import-unmatched').textContent).toContain('Protected folder /bar/Missing');
      byId('import-apply').click();
      await settle();
      expect(confirm).toHaveBeenCalledExactlyOnceWith(
        'Give agents more access?\n- Write: Always, was Ask first\n\n' +
          'Import without these?\n- Protected folder /bar/Missing',
      );
      expect(sent).toEqual([]);
      expect(byId('import-preview').hidden).toBe(false);

      byId('import-cancel').click();
      expect(byId('import-preview').hidden).toBe(true);
    });

    it('works the preview out again when the settings change', async () => {
      const { sent } = await loadPage('options', { tree, reply: false });
      await choose(settings({ protectedFolders: [{ root: { role: 'bar' }, path: ['Dev'] }] }));
      byId('import-apply').click();
      await settle();
      expect(sent).toHaveLength(1);
      expect(byId('transfer-status').textContent).toContain('Not imported.');
      expect(byId<HTMLButtonElement>('import-apply').disabled).toBe(false);

      await fakeBrowser.storage.local.set(policy({ protectedFolders: ['6'] }));
      await settle();
      expect(byId('import-changes').textContent).toBe('Nothing.');
      expect(byId<HTMLButtonElement>('import-apply').disabled).toBe(true);
    });

    it('warns before replacing settings it cannot read', async () => {
      await fakeBrowser.storage.local.set({ policy: { version: 99 } });
      const { sent, confirm } = await loadPage('options', { tree, confirms: false });
      await choose(settings());
      expect(byId('import-lost').hidden).toBe(false);
      byId('import-apply').click();
      await settle();
      expect(confirm).toHaveBeenCalledExactlyOnceWith(
        expect.stringContaining('Replace settings that cannot be read'),
      );
      expect(sent).toEqual([]);
    });

    it('rejects a bad file and drops the preview of an earlier one', async () => {
      const { sent } = await loadPage('options', { tree });
      await choose(settings({ protectedFolders: [{ root: { role: 'bar' }, path: ['Dev'] }] }));
      await choose({ ...settings(), version: 2 });
      expect(byId('transfer-status').textContent).toBe(
        'Not imported: a newer SurfTap made it; update this extension first.',
      );
      expect(byId('import-preview').hidden).toBe(true);
      await choose('{');
      expect(byId('transfer-status').textContent).toBe('Not imported: it is not JSON.');
      expect(sent).toEqual([]);
    });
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
