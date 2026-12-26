import type { ConnectionStatus } from '../../src/connection';
import { UNLOCK_DURATIONS, type UnlockDuration } from '../../src/protocol';
import { getHub, getSession, insecureHubUrl, validName, type PopupMessage } from '../../src/state';

const DEFAULT_DURATION: UnlockDuration = '5m';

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

async function render(): Promise<void> {
  const [hub, session] = await Promise.all([getHub(), getSession()]);
  if (hub) {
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

browser.storage.onChanged.addListener(() => void render());
void render();
