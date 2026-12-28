import { getHub, getSession, insecureHubUrl, validName, type PopupMessage } from '../../src/state';

function $<T extends HTMLElement>(id: string): T {
  return document.getElementById(id) as T;
}

const views = {
  pair: $<HTMLFormElement>('pair-view'),
  connecting: $('connecting-view'),
  confirm: $('confirm-view'),
  done: $('done-view'),
};
const pairingStringEl = $<HTMLTextAreaElement>('pairing-string');
const machineEl = $<HTMLInputElement>('machine');
const profileEl = $<HTMLInputElement>('profile');
const aliasEl = $<HTMLInputElement>('alias');
const pairErrorEl = $('pair-error');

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

/**
 * Extensions cannot read the host or profile name. The random part keeps two
 * machines left at the defaults apart: approving a browser whose names are
 * already paired revokes the earlier one.
 */
async function fillDefaults(): Promise<void> {
  const { os } = await browser.runtime.getPlatformInfo();
  const suffix = crypto.getRandomValues(new Uint16Array(1))[0]!.toString(16).padStart(4, '0');
  machineEl.value ||= `${os}-${suffix}`;
  profileEl.value ||= 'default';
}

async function render(): Promise<void> {
  const [hub, { pairing }] = await Promise.all([getHub(), getSession()]);
  if (hub) {
    $('target').textContent = hub.targetKey;
    show('done');
    return;
  }
  switch (pairing?.state) {
    case 'connecting':
      show('connecting');
      return;
    case 'confirm':
      $('code').textContent = pairing.code;
      show('confirm');
      return;
    case 'failed':
      showPairError(pairing.error);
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
for (const button of document.querySelectorAll('button.cancel')) {
  button.addEventListener('click', () => void send({ type: 'cancel-pairing' }));
}

browser.storage.onChanged.addListener(() => void render());
void fillDefaults();
void render();
