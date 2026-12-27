import { CAPABILITIES, loadAccess } from '../../src/access';
import type { Capability, CapabilitySetting } from '../../src/protocol';
import { describeConnection, getHub, getSession, type PopupMessage } from '../../src/state';

const CHOICES: [CapabilitySetting, string, string][] = [
  ['prompt', 'Ask first', 'Runs while unlocked; otherwise asks you in the browser.'],
  ['silent', 'Only while unlocked', 'Runs while unlocked; otherwise refused without asking.'],
  [
    'always',
    'Always',
    'Runs without asking, except large batches and changes the hub admin starts.',
  ],
  ['not_offered', 'Not offered', 'Always refused.'],
];
const WHAT: Record<Capability, string> = {
  read: 'Read: list, search, and export bookmarks',
  write: 'Write: create, rename, move, and change the URLs of bookmarks',
  delete: 'Delete: remove bookmarks and folders',
};

const form = document.getElementById('access') as HTMLFormElement;
const saved = document.getElementById('saved')!;
const hubEl = document.getElementById('hub')!;

function send(message: PopupMessage): Promise<unknown> {
  return browser.runtime.sendMessage(message);
}

function paragraph(text: string, className?: string): HTMLParagraphElement {
  const p = document.createElement('p');
  p.textContent = text;
  if (className) {
    p.className = className;
  }
  return p;
}

form.replaceChildren(
  ...CAPABILITIES.map((capability) => {
    const fieldset = document.createElement('fieldset');
    const legend = document.createElement('legend');
    legend.textContent = WHAT[capability];
    fieldset.append(legend);
    for (const [value, label, hint] of CHOICES) {
      const input = document.createElement('input');
      input.type = 'radio';
      input.name = capability;
      input.value = value;
      const el = document.createElement('label');
      el.append(input, ` ${label} `);
      const small = document.createElement('span');
      small.className = 'hint';
      small.textContent = hint;
      el.append(small);
      fieldset.append(el);
    }
    return fieldset;
  }),
);

form.addEventListener('change', (event) => {
  const input = event.target as HTMLInputElement;
  if (
    input.value === 'always' &&
    input.name !== 'read' &&
    !confirm(`Let agents ${input.name} bookmarks without asking you?`)
  ) {
    void render();
    return;
  }
  saved.textContent = '';
  // Only the setting that changed, so a stale page cannot undo another's.
  send({
    type: 'set-capability',
    capability: input.name as Capability,
    setting: input.value as CapabilitySetting,
  }).then(
    (ok) => {
      saved.textContent = ok === true ? 'Saved.' : 'Not saved.';
      void render();
    },
    () => {
      saved.textContent = 'Not saved.';
      void render();
    },
  );
});

async function render(): Promise<void> {
  const [access, hub, session] = await Promise.all([loadAccess(), getHub(), getSession()]);
  for (const capability of CAPABILITIES) {
    const setting = access.policy.capabilities[capability];
    const input = form.querySelector<HTMLInputElement>(
      `input[name="${capability}"][value="${setting}"]`,
    );
    if (input) {
      input.checked = true;
    }
  }
  if (!hub) {
    hubEl.replaceChildren(
      paragraph('Not paired. Pair this browser from the SurfTap toolbar button.'),
    );
    return;
  }
  const [label, detail] = describeConnection(session.connection);
  hubEl.replaceChildren(
    paragraph(`Target: ${hub.targetKey}`),
    paragraph(`Hub: ${hub.wsUrl}`),
    paragraph(`${label}. ${detail}`),
    paragraph('Pair again or forget the hub from the SurfTap toolbar button.', 'hint'),
  );
}

browser.storage.onChanged.addListener(() => void render());
void render();
