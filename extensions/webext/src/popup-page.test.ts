// @vitest-environment happy-dom
import { fakeBrowser } from 'wxt/testing/fake-browser';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vite-plus/test';
import type { PromptInfo } from './prompts';
import { byId, change, loadPage, settle } from './testing/page';

vi.mock('wxt/browser', () => ({ browser: fakeBrowser }));

const hub = {
  hubId: 'h',
  hubPublicKey: 'k',
  wsUrl: 'ws://127.0.0.1:47831/ws',
  instanceId: 'i',
  targetKey: 'mac/brave/main',
};

const visible = () =>
  ['pair-view', 'confirm-view', 'connecting-view', 'paired-view'].filter((id) => !byId(id).hidden);

function prompt(overrides: Partial<PromptInfo> = {}): PromptInfo {
  return {
    requestId: 'req_1',
    caller: 'laptop-agent',
    tool: 'bookmarks_delete',
    capabilities: ['delete'],
    targets: ['id: 6'],
    digest: 'abcdef0123456789',
    expiresAt: Date.now() + 5 * 60_000,
    ...overrides,
  };
}

function button(text: string, within: ParentNode = document): HTMLButtonElement {
  const found = [...within.querySelectorAll('button')].find((each) => each.textContent === text);
  if (!found) {
    throw new Error(`no button ${text}`);
  }
  return found;
}

describe('popup', () => {
  beforeEach(() => {
    fakeBrowser.reset();
    // Each fresh popup starts a redraw timer; keep it from outliving the test.
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
  });
  afterEach(() => {
    vi.clearAllTimers();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it('pairs a browser that has no hub', async () => {
    const { sent } = await loadPage('popup');
    expect(visible()).toEqual(['pair-view']);
    expect(byId('status').textContent).toBe('Not paired');

    const pairing = byId<HTMLTextAreaElement>('pairing-string');
    change(pairing as unknown as HTMLInputElement, 'ws://192.168.1.5:47831/ws#code');
    expect(byId('insecure').hidden).toBe(false);
    change(pairing as unknown as HTMLInputElement, ' ws://127.0.0.1:47831/ws#code ');
    expect(byId('insecure').hidden).toBe(true);

    change(byId<HTMLInputElement>('machine'), 'a/b');
    expect(byId<HTMLInputElement>('machine').validationMessage).toContain('no "/"');
    change(byId<HTMLInputElement>('machine'), 'mac');
    change(byId<HTMLInputElement>('profile'), 'main');
    expect(byId<HTMLInputElement>('machine').validationMessage).toBe('');

    byId<HTMLFormElement>('pair-view').dispatchEvent(new Event('submit', { cancelable: true }));
    await settle();
    expect(sent).toEqual([
      {
        type: 'pair',
        request: {
          pairingString: 'ws://127.0.0.1:47831/ws#code',
          machine: 'mac',
          profile: 'main',
          alias: undefined,
        },
      },
    ]);
  });

  it('shows pairing progress and failures', async () => {
    await fakeBrowser.storage.session.set({ pairing: { state: 'confirm', code: '1234-5678' } });
    const { sent } = await loadPage('popup');
    expect(visible()).toEqual(['confirm-view']);
    expect(byId('code').textContent).toBe('1234-5678');
    byId('cancel-btn').click();
    await settle();
    expect(sent).toEqual([{ type: 'cancel-pairing' }]);

    await fakeBrowser.storage.session.set({
      pairing: { state: 'failed', error: 'the hub said no' },
    });
    await settle();
    expect(visible()).toEqual(['pair-view']);
    expect(byId('pair-error')).toMatchObject({ hidden: false, textContent: 'the hub said no' });

    await fakeBrowser.storage.session.set({ pairing: { state: 'connecting' } });
    await settle();
    expect(visible()).toEqual(['connecting-view']);
  });

  it('shows the hub, access, and the controls that change it', async () => {
    await fakeBrowser.storage.local.set({
      hub,
      policy: {
        version: 1,
        capabilities: { read: 'always', write: 'prompt', delete: 'silent' },
      },
    });
    await fakeBrowser.storage.session.set({
      connection: { state: 'offline' },
      running: [{ callId: 1, tool: 'bookmarks_search', caller: 'laptop-agent' }],
    });
    const { sent, confirm } = await loadPage('popup');
    expect(visible()).toEqual(['paired-view']);
    expect(byId('target').textContent).toBe('mac/brave/main');
    expect(byId('hub-url').textContent).toBe('ws://127.0.0.1:47831/ws');
    expect(byId('access').textContent).toBe(
      'Locked. Agents ask you first for: write. Only while unlocked: delete. Always allowed: read.',
    );
    expect(byId<HTMLButtonElement>('lock-btn').disabled).toBe(true);
    expect(byId('retry-btn').hidden).toBe(false);
    expect(byId('running-summary').textContent).toBe('Running 1 call');
    expect(byId('running').textContent).toBe('laptop-agent: bookmarks_search');

    change(byId<HTMLSelectElement>('duration'), '30m');
    byId('unlock-btn').click();
    change(byId<HTMLSelectElement>('pause-option'), '1h');
    byId('pause-btn').click();
    byId('retry-btn').click();
    byId('settings-btn').click();
    confirm.mockReturnValueOnce(false);
    byId('forget-btn').click();
    byId('forget-btn').click();
    await settle();
    expect(confirm).toHaveBeenCalledWith('Forget this hub? This browser will need to pair again.');
    expect(sent).toEqual([
      { type: 'unlock', duration: '30m' },
      { type: 'pause', option: '1h' },
      { type: 'retry' },
      { type: 'forget' },
    ]);
    expect(fakeBrowser.runtime.openOptionsPage).toHaveBeenCalled();
  });

  it('shows an unlock window and a pause', async () => {
    const now = Date.now();
    await fakeBrowser.storage.local.set({
      hub,
      unlockStartedAt: now - 1000,
      unlockExpiresAt: now + 4 * 60_000,
      unlockScope: ['read', 'write'],
    });
    await fakeBrowser.storage.session.set({ unlockSession: now - 1000 });
    const { sent } = await loadPage('popup');
    expect(byId('access').textContent).toBe('Unlocked for 4 more minutes: read, write.');
    // The countdown redraws on its own.
    vi.advanceTimersByTime(60_000);
    await settle();
    expect(byId('access').textContent).toBe('Unlocked for 3 more minutes: read, write.');
    expect(byId<HTMLButtonElement>('lock-btn').disabled).toBe(false);
    byId('lock-btn').click();
    await settle();
    expect(sent).toEqual([{ type: 'lock' }]);

    await fakeBrowser.storage.local.set({ pausedUntil: Number.MAX_SAFE_INTEGER });
    await settle();
    expect(byId('access').textContent).toBe('Paused until you resume.');
    expect(byId('pause-btn').hidden).toBe(true);
    byId('resume-btn').click();
    await settle();
    expect(sent.at(-1)).toEqual({ type: 'resume' });
  });

  it('approves or denies a waiting request', async () => {
    await fakeBrowser.storage.local.set({ hub });
    await fakeBrowser.storage.session.set({ prompts: [prompt()] });
    const { sent } = await loadPage('popup');
    const card = byId('prompts').querySelector('section')!;
    expect(card.textContent).toContain('laptop-agent wants to delete with bookmarks_delete');
    expect(card.textContent).toContain('id: 6');
    expect(card.textContent).toContain('Request abcdef012345.');

    button('Deny', card).click();
    button('Approve once', card).click();
    change(card.querySelector('select')!, '10m');
    change(card.querySelector<HTMLInputElement>('input[type="checkbox"]')!, true);
    button('Approve + unlock delete', card).click();
    await settle();
    expect(sent).toEqual([
      { type: 'decide', requestId: 'req_1', decision: { type: 'deny' } },
      { type: 'decide', requestId: 'req_1', decision: { type: 'approve' } },
      {
        type: 'decide',
        requestId: 'req_1',
        decision: { type: 'approve', unlock: '10m', includeOthers: true },
      },
    ]);
  });

  it('lists every operation of a batch, folding away all but the first ten', async () => {
    await fakeBrowser.storage.local.set({ hub });
    const operations = Array.from({ length: 12 }, (_, i) => ({
      op: 'update',
      fields: [
        { key: 'id', value: String(i) },
        { key: 'title', value: `T${i}` },
      ],
    }));
    const text = (i: number) => `updateid: ${i}title: T${i}`;
    await fakeBrowser.storage.session.set({
      prompts: [
        prompt({
          tool: 'bookmarks_batch',
          capabilities: ['write'],
          targets: ['12 operations: 12 update'],
          operations,
        }),
      ],
    });
    await loadPage('popup');
    const card = byId('prompts').querySelector('section')!;
    expect(card.textContent).toContain('12 operations: 12 update');
    const [shown, folded] = [...card.querySelectorAll('ol')];
    expect([...shown!.querySelectorAll('li')].map((li) => li.textContent)).toEqual(
      operations.slice(0, 10).map((_, i) => text(i)),
    );
    expect(card.querySelector('details summary')!.textContent).toBe(
      'Show all 12 operations (2 more)',
    );
    expect(folded!.start).toBe(11);
    expect([...folded!.querySelectorAll('li')].map((li) => li.textContent)).toEqual([
      text(10),
      text(11),
    ]);
  });

  it('shows each batch value in full, with the site of a URL beside it', async () => {
    await fakeBrowser.storage.local.set({ hub });
    const url = `https://docs.rs/${'x'.repeat(300)}?to=b`;
    await fakeBrowser.storage.session.set({
      prompts: [
        prompt({
          tool: 'bookmarks_batch',
          capabilities: ['write'],
          targets: ['1 operation: 1 update'],
          operations: [
            {
              op: 'update',
              fields: [
                { key: 'id', value: '7' },
                { key: 'url', value: url, site: 'https://docs.rs' },
              ],
            },
          ],
        }),
      ],
    });
    await loadPage('popup');
    const item = byId('prompts').querySelector('ol li')!;
    expect([...item.querySelectorAll('code')].map((code) => code.textContent)).toEqual(['7', url]);
    expect(item.querySelector('.site')!.textContent).toBe(' (site https://docs.rs)');
  });

  it('asks again before approving a large change', async () => {
    await fakeBrowser.storage.local.set({ hub });
    const large = {
      operations: 1200,
      create: 0,
      update: 0,
      move: 200,
      delete: 1000,
      removed: 1500,
    };
    await fakeBrowser.storage.session.set({
      prompts: [prompt({ tool: 'bookmarks_batch', capabilities: ['write', 'delete'], large })],
    });
    const { sent } = await loadPage('popup');
    const card = byId('prompts').querySelector('section')!;
    const n = (count: number) => count.toLocaleString();
    expect(card.textContent).toContain(
      `Large change: ${n(1200)} operations (${n(200)} move, ${n(1000)} delete).`,
    );
    expect(card.textContent).toContain(`The deletes remove ${n(1500)} items`);
    const yes = () => button(`Yes, apply all ${n(1200)}`, card);
    expect(yes().parentElement!.hidden).toBe(true);

    button('Approve once', card).click();
    await settle();
    expect(sent).toEqual([]);
    expect(button('Approve once', card).parentElement!.hidden).toBe(true);
    expect(yes().parentElement!.hidden).toBe(false);
    button('Back', card).click();
    expect(button('Approve once', card).parentElement!.hidden).toBe(false);
    expect(yes().parentElement!.hidden).toBe(true);

    button('Approve once', card).click();
    yes().click();
    await settle();
    expect(sent).toEqual([
      { type: 'decide', requestId: 'req_1', decision: { type: 'approve', confirmed: true } },
    ]);
  });

  it('keeps a card and its choices while the request waits', async () => {
    await fakeBrowser.storage.local.set({ hub });
    await fakeBrowser.storage.session.set({ prompts: [prompt()] });
    await loadPage('popup');
    const card = byId('prompts').querySelector('section')!;
    change(card.querySelector('select')!, '30m');
    await fakeBrowser.storage.session.set({ prompts: [prompt(), prompt({ requestId: 'req_2' })] });
    await settle();
    const cards = byId('prompts').querySelectorAll('section');
    expect(cards).toHaveLength(2);
    expect(cards[0]).toBe(card);
    expect(card.querySelector('select')!.value).toBe('30m');

    await fakeBrowser.storage.session.set({ prompts: [] });
    await settle();
    expect(byId('prompts').children).toHaveLength(0);
  });
});
