// @vitest-environment happy-dom
import { fakeBrowser } from 'wxt/testing/fake-browser';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vite-plus/test';
import { validName } from './state';
import { byId, change, loadPage, settle } from './testing/page';

vi.mock('wxt/browser', () => ({ browser: fakeBrowser }));

const visible = () =>
  ['pair-view', 'connecting-view', 'confirm-view', 'done-view'].filter((id) => !byId(id).hidden);
const input = (id: string) => byId<HTMLInputElement>(id);

describe('pairing page', () => {
  beforeEach(() => fakeBrowser.reset());
  afterEach(() => vi.unstubAllGlobals());

  it('needs only the pairing string, with names filled in', async () => {
    const { sent } = await loadPage('pair');
    expect(visible()).toEqual(['pair-view']);
    const machine = input('machine').value;
    expect(machine).toMatch(/^mac-[0-9a-f]{4}$/);
    expect(validName(machine)).toBe(true);

    change(input('pairing-string'), ' ws://127.0.0.1:8277/ws#code ');
    byId('pair-view').dispatchEvent(new Event('submit', { cancelable: true }));
    await settle();
    expect(sent).toEqual([
      {
        type: 'pair',
        request: {
          pairingString: 'ws://127.0.0.1:8277/ws#code',
          machine,
          profile: 'default',
          alias: undefined,
        },
      },
    ]);
  });

  it('checks names and warns about unencrypted hubs', async () => {
    await loadPage('pair');
    change(input('pairing-string'), 'ws://192.168.1.5:8277/ws#code');
    expect(byId('insecure').hidden).toBe(false);
    change(input('pairing-string'), 'wss://hub.example.com/ws#code');
    expect(byId('insecure').hidden).toBe(true);

    change(input('machine'), 'a/b');
    expect(input('machine').validationMessage).toContain('no "/"');
    change(input('machine'), 'mac');
    expect(input('machine').validationMessage).toBe('');
  });

  it('keeps what was typed when pairing fails', async () => {
    const { sent } = await loadPage('pair');
    change(input('machine'), 'studio');
    await fakeBrowser.storage.session.set({ pairing: { state: 'connecting' } });
    await settle();
    expect(visible()).toEqual(['connecting-view']);

    await fakeBrowser.storage.session.set({ pairing: { state: 'confirm', code: '123456' } });
    await settle();
    expect(visible()).toEqual(['confirm-view']);
    expect(byId('code').textContent).toBe('123456');
    byId('confirm-view').querySelector('button')!.click();
    await settle();
    expect(sent).toEqual([{ type: 'cancel-pairing' }]);

    await fakeBrowser.storage.session.set({
      pairing: { state: 'failed', error: 'the hub said no' },
    });
    await settle();
    expect(visible()).toEqual(['pair-view']);
    expect(byId('pair-error')).toMatchObject({ hidden: false, textContent: 'the hub said no' });
    expect(input('machine').value).toBe('studio');
  });

  it('says when the browser is paired', async () => {
    await loadPage('pair');
    await fakeBrowser.storage.local.set({ hub: { targetKey: 'mac/brave/default' } });
    await settle();
    expect(visible()).toEqual(['done-view']);
    expect(byId('target').textContent).toBe('mac/brave/default');
  });
});
