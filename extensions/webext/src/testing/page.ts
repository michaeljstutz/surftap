// Loads an extension page's HTML and script into the test's DOM, with the
// browser calls the pages make that WXT's fake browser lacks.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { vi } from 'vite-plus/test';
import { fakeBrowser } from 'wxt/testing/fake-browser';
import type { TreeNode } from '../bookmarks';
import type { PopupMessage } from '../state';

type BookmarkEvent = 'onCreated' | 'onRemoved' | 'onChanged' | 'onMoved';

export interface PageOptions {
  tree?: TreeNode[];
  /** What the background answers each message with. */
  reply?: unknown;
  /** What `confirm` answers. */
  confirms?: boolean;
}

export async function loadPage(
  page: 'options' | 'pair' | 'popup',
  { tree = [], reply = true, confirms = true }: PageOptions = {},
) {
  const html = readFileSync(
    resolve(import.meta.dirname, `../../entrypoints/${page}/index.html`),
    'utf8',
  );
  document.body.innerHTML = html
    .slice(html.indexOf('<body>') + '<body>'.length, html.indexOf('</body>'))
    .replace(/<script[^>]*><\/script>/, '');
  const sent: PopupMessage[] = [];
  const listeners: Record<BookmarkEvent, (() => void)[]> = {
    onCreated: [],
    onRemoved: [],
    onChanged: [],
    onMoved: [],
  };
  const event = (name: BookmarkEvent) => ({
    addListener: (listener: () => void) => listeners[name].push(listener),
  });
  Object.assign(fakeBrowser.bookmarks, {
    getTree: vi.fn(async () => structuredClone(tree)),
    onCreated: event('onCreated'),
    onRemoved: event('onRemoved'),
    onChanged: event('onChanged'),
    onMoved: event('onMoved'),
  });
  Object.assign(fakeBrowser.runtime, {
    sendMessage: vi.fn(async (message: PopupMessage) => {
      sent.push(message);
      return reply;
    }),
    openOptionsPage: vi.fn(async () => {}),
    getManifest: vi.fn(() => ({ version: '0.0.1', version_name: '0.0.1-nightly.1' })),
    getPlatformInfo: vi.fn(async () => ({ os: 'mac', arch: 'arm64' })),
  });
  const confirm = vi.fn(() => confirms);
  vi.stubGlobal('browser', fakeBrowser);
  vi.stubGlobal('confirm', confirm);
  // happy-dom has no `Option` constructor.
  vi.stubGlobal('Option', function Option(text = '', value = text) {
    const option = document.createElement('option');
    option.textContent = text;
    option.value = value;
    return option;
  });
  vi.resetModules();
  await import(`../../entrypoints/${page}/main.ts`);
  await settle();
  return {
    sent,
    confirm,
    /** Fires one bookmark event, as the browser would after a change. */
    fire: (name: BookmarkEvent) => listeners[name].forEach((each) => each()),
  };
}

/** Lets the page's pending reads and renders finish. */
export async function settle(): Promise<void> {
  for (let i = 0; i < 10; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
}

export function byId<T extends HTMLElement = HTMLElement>(id: string): T {
  const el = document.getElementById(id);
  if (!el) {
    throw new Error(`no element #${id}`);
  }
  return el as T;
}

/** Sets a form control's value and fires the events a user's change would. */
export function change(el: HTMLInputElement | HTMLSelectElement, value?: string | boolean): void {
  if (typeof value === 'boolean') {
    (el as HTMLInputElement).checked = value;
  } else if (value !== undefined) {
    el.value = value;
  }
  el.dispatchEvent(new Event('input', { bubbles: true }));
  el.dispatchEvent(new Event('change', { bubbles: true }));
}
