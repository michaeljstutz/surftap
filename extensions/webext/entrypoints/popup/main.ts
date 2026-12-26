import {
  loadAccess,
  PAUSE_OPTIONS,
  paused,
  unlocked,
  UNTIL_RESUMED,
  type AccessState,
  type PauseOption,
} from '../../src/access';
import type { ConnectionStatus } from '../../src/connection';
import { UNLOCK_DURATIONS, type UnlockDuration } from '../../src/protocol';
import {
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

function describeConnection(status: ConnectionStatus | undefined): [string, string] {
  switch (status?.state) {
    case 'connected':
      return ['Online', 'Connected to the hub.'];
    case 'offline':
      return [
        'Offline',
        `${status.reason}. Retrying at ${new Date(status.retryAt).toLocaleTimeString()}.`,
      ];
    case 'repair_needed':
      return ['Needs pairing', `${status.reason}. Forget this hub and pair again.`];
    default:
      return ['Connecting', 'Connecting to the hub…'];
  }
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
  return `Locked. Agents need you to unlock first.${suffix}`;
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
