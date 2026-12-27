import {
  loadAccess,
  PAUSE_OPTIONS,
  paused,
  unlocked,
  UNTIL_RESUMED,
  type AccessState,
  type PauseOption,
} from '../../src/access';
import type { Approval, BatchLine, Decision, LargeChange, PromptInfo } from '../../src/prompts';
import { UNLOCK_DURATIONS, type UnlockDuration } from '../../src/protocol';
import {
  describeConnection,
  getHub,
  getSession,
  insecureHubUrl,
  validName,
  type PopupMessage,
  type RunningCall,
} from '../../src/state';

const DEFAULT_DURATION: UnlockDuration = '5m';
const PAUSE_LABELS: Record<PauseOption, string> = {
  '15m': '15 minutes',
  '1h': '1 hour',
  '4h': '4 hours',
  resume: 'Until I resume',
};

function $<T extends HTMLElement>(id: string): T {
  return document.getElementById(id) as T;
}

const views = {
  pair: $<HTMLFormElement>('pair-view'),
  confirm: $('confirm-view'),
  connecting: $('connecting-view'),
  paired: $('paired-view'),
};
const statusEl = $('status');
const pairingStringEl = $<HTMLTextAreaElement>('pairing-string');
const machineEl = $<HTMLInputElement>('machine');
const profileEl = $<HTMLInputElement>('profile');
const aliasEl = $<HTMLInputElement>('alias');
const pairErrorEl = $('pair-error');
const retryEl = $<HTMLButtonElement>('retry-btn');

function send(message: PopupMessage): Promise<unknown> {
  return browser.runtime.sendMessage(message);
}

function show(view: keyof typeof views): void {
  for (const [name, el] of Object.entries(views)) {
    el.hidden = name !== view;
  }
}

function showPairError(message: string | undefined): void {
  pairErrorEl.textContent = message ?? '';
  pairErrorEl.hidden = !message;
}

function describeAccess(state: AccessState, now: number): string {
  if (paused(state, now)) {
    return state.pausedUntil === UNTIL_RESUMED
      ? 'Paused until you resume.'
      : `Paused until ${new Date(state.pausedUntil!).toLocaleTimeString()}.`;
  }
  const { capabilities } = state.policy;
  const always = (['read', 'write', 'delete'] as const).filter((c) => capabilities[c] === 'always');
  const suffix = always.length ? ` Always allowed: ${always.join(', ')}.` : '';
  if (unlocked(state, now) && state.unlockScope?.length) {
    const minutes = Math.ceil((state.unlockExpiresAt! - now) / 60_000);
    return `Unlocked for ${minutes} more minute${minutes === 1 ? '' : 's'}: ${state.unlockScope.join(', ')}.${suffix}`;
  }
  const ask = (['read', 'write', 'delete'] as const).filter((c) => capabilities[c] === 'prompt');
  const silent = (['read', 'write', 'delete'] as const).filter((c) => capabilities[c] === 'silent');
  const asks = ask.length ? ` Agents ask you first for: ${ask.join(', ')}.` : '';
  const only = silent.length ? ` Only while unlocked: ${silent.join(', ')}.` : '';
  return `Locked.${asks}${only}${suffix}`;
}

function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  text?: string,
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (text !== undefined) {
    el.textContent = text;
  }
  return el;
}

function promptDetail(prompt: PromptInfo): string {
  const minutes = Math.max(1, Math.ceil((prompt.expiresAt - Date.now()) / 60_000));
  const id = prompt.digest.slice(0, 12) || '…';
  return `Request ${id}. Expires in ${minutes} minute${minutes === 1 ? '' : 's'}.`;
}

function describeLarge(large: LargeChange): string {
  const n = (count: number) => count.toLocaleString();
  const kinds = (['create', 'update', 'move', 'delete'] as const)
    .filter((kind) => large[kind] > 0)
    .map((kind) => `${n(large[kind])} ${kind}`);
  const removed = large.removed
    ? ` The deletes remove ${n(large.removed)} items, including everything inside deleted folders.`
    : '';
  return `Large change: ${n(large.operations)} operations (${kinds.join(', ')}).${removed}`;
}

// Cards are kept across renders so a choice in progress survives updates.
const cards = new Map<string, { card: HTMLElement; detail: HTMLElement }>();

function renderPrompts(prompts: PromptInfo[]): void {
  for (const id of cards.keys()) {
    if (!prompts.some((prompt) => prompt.requestId === id)) {
      cards.delete(id);
    }
  }
  $('prompts').replaceChildren(
    ...prompts.map((prompt) => {
      let entry = cards.get(prompt.requestId);
      if (!entry) {
        entry = renderPrompt(prompt);
        cards.set(prompt.requestId, entry);
      }
      entry.detail.textContent = promptDetail(prompt);
      return entry.card;
    }),
  );
}

/** Operations shown before the rest fold away. */
const SHOWN_OPERATIONS = 10;

/** One operation: its kind, then each argument with its full value on a
 * line of its own, and a URL's site apart from it. */
function renderOperation({ op, fields }: BatchLine): HTMLElement {
  const li = element('li');
  li.append(element('strong', op));
  for (const { key, value, site } of fields) {
    const line = element('div');
    line.append(`${key}: `, element('code', value));
    if (site) {
      const origin = element('span', ` (site ${site})`);
      origin.className = 'site';
      line.append(origin);
    }
    li.append(line);
  }
  return li;
}

/** Every operation of a batch: the first few, then the rest behind a toggle,
 * so the user can read all of them before approving. */
function renderOperations(operations: BatchLine[]): HTMLElement {
  const list = (lines: BatchLine[], start: number) => {
    const ol = element('ol');
    ol.start = start;
    ol.className = 'operations';
    ol.append(...lines.map(renderOperation));
    return ol;
  };
  const wrapper = element('div');
  wrapper.append(list(operations.slice(0, SHOWN_OPERATIONS), 1));
  if (operations.length > SHOWN_OPERATIONS) {
    const more = element('details');
    more.append(
      element(
        'summary',
        `Show all ${operations.length.toLocaleString()} operations (${(operations.length - SHOWN_OPERATIONS).toLocaleString()} more)`,
      ),
      list(operations.slice(SHOWN_OPERATIONS), SHOWN_OPERATIONS + 1),
    );
    wrapper.append(more);
  }
  return wrapper;
}

function renderPrompt(prompt: PromptInfo): { card: HTMLElement; detail: HTMLElement } {
  const card = element('section');
  card.className = 'card';
  const decide = (decision: Decision) =>
    void send({ type: 'decide', requestId: prompt.requestId, decision });

  const heading = element('p');
  heading.append(
    element('strong', prompt.caller),
    ` wants to ${prompt.capabilities.join(' and ')} with `,
    element('code', prompt.tool),
  );
  const targets = element('ul');
  targets.append(...prompt.targets.map((line) => element('li', line)));
  const detail = element('p');
  detail.className = 'status';

  const deny = element('button', 'Deny');
  deny.type = 'button';
  deny.addEventListener('click', () => decide({ type: 'deny' }));
  // A large change asks again before approving.
  const confirmRow = element('div');
  confirmRow.className = 'controls';
  confirmRow.hidden = true;
  let chosen: Approval = {};
  const approve = (approval: Approval) => {
    if (!prompt.large) {
      decide({ type: 'approve', ...approval });
      return;
    }
    chosen = approval;
    buttons.hidden = unlockRow.hidden = othersLabel.hidden = true;
    confirmRow.hidden = false;
  };
  if (prompt.large) {
    const back = element('button', 'Back');
    back.type = 'button';
    back.addEventListener('click', () => {
      buttons.hidden = unlockRow.hidden = othersLabel.hidden = false;
      confirmRow.hidden = true;
    });
    const yes = element('button', `Yes, apply all ${prompt.large.operations.toLocaleString()}`);
    yes.type = 'button';
    yes.addEventListener('click', () => decide({ type: 'approve', ...chosen, confirmed: true }));
    confirmRow.append(back, yes);
  }

  const once = element('button', 'Approve once');
  once.type = 'button';
  once.addEventListener('click', () => approve({}));

  const duration = element('select');
  duration.setAttribute('aria-label', 'Unlock duration');
  duration.append(
    ...UNLOCK_DURATIONS.map((value) => {
      const option = element('option', value);
      option.value = value;
      option.selected = value === DEFAULT_DURATION;
      return option;
    }),
  );
  const includeOthers = element('input');
  includeOthers.type = 'checkbox';
  const othersLabel = element('label');
  othersLabel.append(includeOthers, ' Also unlock other gated capabilities');
  othersLabel.className = 'status';
  const unlockBtn = element('button', `Approve + unlock ${prompt.capabilities.join(' and ')}`);
  unlockBtn.type = 'button';
  unlockBtn.addEventListener('click', () =>
    approve({
      unlock: duration.value as UnlockDuration,
      includeOthers: includeOthers.checked,
    }),
  );

  const buttons = element('div');
  buttons.className = 'controls';
  buttons.append(deny, once);
  const unlockRow = element('div');
  unlockRow.className = 'controls';
  unlockRow.append(duration, unlockBtn);
  card.append(heading, targets);
  if (prompt.operations?.length) {
    card.append(renderOperations(prompt.operations));
  }
  if (prompt.large) {
    const summary = element('p', describeLarge(prompt.large));
    summary.className = 'warning';
    card.append(summary);
  }
  card.append(detail, buttons, unlockRow, othersLabel, confirmRow);
  return { card, detail };
}

function renderAccess(state: AccessState, running: RunningCall[]): void {
  const now = Date.now();
  const isPaused = paused(state, now);
  $('access').textContent = describeAccess(state, now);
  $<HTMLButtonElement>('lock-btn').disabled = !unlocked(state, now);
  $('pause-btn').hidden = isPaused;
  $('pause-option').hidden = isPaused;
  $('resume-btn').hidden = !isPaused;
  const summary = $('running-summary');
  summary.hidden = running.length === 0;
  summary.textContent = isPaused
    ? `Pausing: finishing ${running.length} call${running.length === 1 ? '' : 's'}`
    : `Running ${running.length} call${running.length === 1 ? '' : 's'}`;
  $('running').replaceChildren(
    ...running.map((call) => {
      const item = document.createElement('li');
      item.textContent = `${call.caller}: ${call.tool}`;
      return item;
    }),
  );
}

async function render(): Promise<void> {
  const [hub, session, access] = await Promise.all([getHub(), getSession(), loadAccess()]);
  if (hub) {
    renderAccess(access, session.running ?? []);
    renderPrompts(session.prompts ?? []);
    const [label, detail] = describeConnection(session.connection);
    statusEl.textContent = label;
    $('target').textContent = hub.targetKey;
    $('hub-url').textContent = hub.wsUrl;
    $('connection-detail').textContent = detail;
    retryEl.hidden = session.connection?.state !== 'offline';
    show('paired');
    return;
  }
  statusEl.textContent = 'Not paired';
  switch (session.pairing?.state) {
    case 'connecting':
      show('connecting');
      return;
    case 'confirm':
      $('code').textContent = session.pairing.code;
      show('confirm');
      return;
    case 'failed':
      showPairError(session.pairing.error);
      break;
  }
  show('pair');
}

pairingStringEl.addEventListener('input', () => {
  $('insecure').hidden = !insecureHubUrl(pairingStringEl.value);
});

for (const el of [machineEl, profileEl, aliasEl]) {
  el.addEventListener('input', () => {
    const optional = el === aliasEl && el.value === '';
    el.setCustomValidity(
      optional || validName(el.value)
        ? ''
        : 'Use 1 to 64 characters with no "/", control characters, or surrounding spaces.',
    );
  });
}

views.pair.addEventListener('submit', (event) => {
  event.preventDefault();
  showPairError(undefined);
  void send({
    type: 'pair',
    request: {
      pairingString: pairingStringEl.value.trim(),
      machine: machineEl.value,
      profile: profileEl.value,
      alias: aliasEl.value || undefined,
    },
  });
});

$('settings-btn').addEventListener('click', () => void browser.runtime.openOptionsPage());
$('cancel-btn').addEventListener('click', () => void send({ type: 'cancel-pairing' }));
retryEl.addEventListener('click', () => void send({ type: 'retry' }));
$('forget-btn').addEventListener('click', () => {
  if (confirm('Forget this hub? This browser will need to pair again.')) {
    void send({ type: 'forget' });
  }
});

$<HTMLSelectElement>('duration').replaceChildren(
  ...UNLOCK_DURATIONS.map((duration) => {
    const option = document.createElement('option');
    option.value = duration;
    option.textContent = duration;
    option.selected = duration === DEFAULT_DURATION;
    return option;
  }),
);

$<HTMLSelectElement>('pause-option').replaceChildren(
  ...PAUSE_OPTIONS.map((option) => {
    const el = document.createElement('option');
    el.value = option;
    el.textContent = PAUSE_LABELS[option];
    return el;
  }),
);

$('unlock-btn').addEventListener('click', () => {
  const duration = $<HTMLSelectElement>('duration').value as UnlockDuration;
  void send({ type: 'unlock', duration });
});
$('lock-btn').addEventListener('click', () => void send({ type: 'lock' }));
$('pause-btn').addEventListener('click', () => {
  const option = $<HTMLSelectElement>('pause-option').value as PauseOption;
  void send({ type: 'pause', option });
});
$('resume-btn').addEventListener('click', () => void send({ type: 'resume' }));

browser.storage.onChanged.addListener(() => void render());
// Keeps the countdown current while the popup stays open.
setInterval(() => void render(), 15_000);
void render();
