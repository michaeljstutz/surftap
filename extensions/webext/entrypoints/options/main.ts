import { CAPABILITIES, loadAccess, LOCKED_POLICY, MAX_PROTECTED } from '../../src/access';
import { applyPolicy, kindOf, type TreeNode } from '../../src/bookmarks';
import { LIMITED, MAX_LIMIT_FOLDERS, type LimitedCapability } from '../../src/limits';
import { extensionVersion } from '../../src/meta';
import { describeRoot, describeRoots } from '../../src/roots';
import type {
  Capability,
  CapabilitySetting,
  PolicyConfig,
  RootOverride,
  RootRole,
} from '../../src/protocol';
import {
  exportSettings,
  parseSettings,
  planImport,
  SETTING_LABELS,
  type SettingsFile,
} from '../../src/settings-file';
import { describeConnection, getHub, getSession, type PopupMessage } from '../../src/state';

const CHOICES: [CapabilitySetting, string, string][] = [
  ['prompt', SETTING_LABELS.prompt, 'Runs while unlocked; otherwise asks you in the browser.'],
  ['silent', SETTING_LABELS.silent, 'Runs while unlocked; otherwise refused without asking.'],
  [
    'always',
    SETTING_LABELS.always,
    'Runs without asking, except large batches and changes the hub admin starts.',
  ],
  ['not_offered', SETTING_LABELS.not_offered, 'Always refused.'],
];
const WHAT: Record<Capability, string> = {
  read: 'Read: list, search, and export bookmarks',
  write: 'Write: create, rename, move, and change the URLs of bookmarks',
  delete: 'Delete: remove bookmarks and folders',
};

const form = document.getElementById('access') as HTMLFormElement;
const saved = document.getElementById('saved')!;
const hubEl = document.getElementById('hub')!;
const protectedEl = document.getElementById('protected')!;
const protectedStatus = document.getElementById('protected-status')!;
const limitsEl = document.getElementById('limits')!;
const limitsStatus = document.getElementById('limits-status')!;
const rootsEl = document.getElementById('roots')!;
const rootsStatus = document.getElementById('roots-status')!;
const ROLES: RootRole[] = ['bar', 'other', 'menu', 'mobile', 'managed'];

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

/** Saves one folder's protection and reports how it went. */
function protectFolder(id: string, on: boolean): void {
  protectedStatus.textContent = '';
  send({ type: 'protect-folder', id, protected: on }).then(
    (ok) => {
      protectedStatus.textContent = ok === true ? 'Saved.' : 'Not saved.';
      void render();
    },
    () => {
      protectedStatus.textContent = 'Not saved.';
      void render();
    },
  );
}

/** The browser's folders, top-level ones as headings, each other one with a
 * checkbox. A folder inside a protected one is protected with it. */
function renderProtected(tree: TreeNode[], ids: readonly string[]): void {
  const chosen = new Set(ids);
  const seen = new Set<string>();
  const list = (nodes: TreeNode[], covered: boolean): HTMLUListElement => {
    const ul = document.createElement('ul');
    ul.className = 'folders';
    for (const node of nodes) {
      if (node.url !== undefined || node.type === 'separator') {
        continue;
      }
      seen.add(node.id);
      const on = chosen.has(node.id);
      const input = document.createElement('input');
      input.type = 'checkbox';
      input.checked = on || covered;
      input.disabled = covered;
      const title = node.title || '(untitled)';
      input.addEventListener('change', () => {
        if (!input.checked && !confirm(`Let agents see and change "${title}" again?`)) {
          input.checked = true;
          return;
        }
        protectFolder(node.id, input.checked);
      });
      const label = document.createElement('label');
      label.append(input, ` ${title}`);
      const li = document.createElement('li');
      li.append(label);
      const children = node.children ?? [];
      if (children.some((child) => child.url === undefined && child.type !== 'separator')) {
        li.append(list(children, covered || on));
      }
      ul.append(li);
    }
    return ul;
  };
  const roots = describeRoots(tree).roots;
  const top = document.createElement('ul');
  top.className = 'folders';
  for (const node of tree[0]?.children ?? []) {
    const root = roots.find((r) => r.id === node.id);
    const li = document.createElement('li');
    li.append(paragraph(`${node.title || root?.path || node.id}`, 'root'));
    li.append(list(node.children ?? [], false));
    top.append(li);
  }
  const gone = ids.filter((id) => !seen.has(id));
  const notes: HTMLElement[] = [];
  if (gone.length) {
    const forget = document.createElement('button');
    forget.type = 'button';
    forget.textContent = 'Forget them';
    forget.addEventListener('click', () => {
      for (const id of gone) {
        protectFolder(id, false);
      }
    });
    const note = paragraph(
      `${gone.length} protected folder${gone.length === 1 ? ' no longer exists' : 's no longer exist'}. `,
      'hint',
    );
    note.append(forget);
    notes.push(note);
  }
  notes.push(paragraph(`Up to ${MAX_PROTECTED} folders can be protected.`, 'hint'));
  protectedEl.replaceChildren(top, ...notes);
}

/** Sends a settings change and reports how it went in `status`. */
function save(message: PopupMessage, status: HTMLElement): void {
  status.textContent = '';
  send(message).then(
    (ok) => {
      status.textContent = ok === true ? 'Saved.' : 'Not saved.';
      void render();
    },
    () => {
      status.textContent = 'Not saved.';
      void render();
    },
  );
}

const LIMIT_TITLES: Record<LimitedCapability, string> = {
  write: 'Where agents may write',
  delete: 'Where agents may delete',
};

/** For each capability that can be limited: everywhere, or a choice of the
 * folders agents could change. A folder inside a chosen one is chosen too. */
function renderLimits(tree: TreeNode[], policy: PolicyConfig): void {
  const shown = applyPolicy(tree, policy);
  const roots = describeRoots(shown).roots;
  const fieldsets = LIMITED.map((capability) => {
    const chosen = policy.folderLimits?.[capability];
    const fieldset = document.createElement('fieldset');
    const legend = document.createElement('legend');
    legend.textContent = LIMIT_TITLES[capability];
    fieldset.append(legend);
    for (const limited of [false, true]) {
      const input = document.createElement('input');
      input.type = 'radio';
      input.name = `limit-${capability}`;
      input.value = limited ? 'chosen' : 'everywhere';
      input.checked = limited === (chosen != null);
      input.addEventListener('change', () => {
        if (!limited && !confirm(`Let agents ${capability} in every folder you do not protect?`)) {
          void render();
          return;
        }
        save({ type: 'limit-capability', capability, limited }, limitsStatus);
      });
      const label = document.createElement('label');
      label.append(input, limited ? ' Only in chosen folders' : ' Everywhere');
      fieldset.append(label);
    }
    if (chosen == null) {
      return fieldset;
    }
    const seen = new Set<string>();
    const list = (nodes: TreeNode[], covered: boolean): HTMLUListElement => {
      const ul = document.createElement('ul');
      ul.className = 'folders';
      for (const node of nodes) {
        if (kindOf(node) !== 'folder' || node.protected) {
          continue;
        }
        seen.add(node.id);
        const on = chosen.includes(node.id);
        const input = document.createElement('input');
        input.type = 'checkbox';
        input.checked = on || covered;
        input.disabled = covered;
        input.addEventListener('change', () =>
          save({ type: 'limit-folder', capability, id: node.id, on: input.checked }, limitsStatus),
        );
        const label = document.createElement('label');
        label.append(input, ` ${node.title || '(untitled)'}`);
        const li = document.createElement('li');
        li.append(label, list(node.children ?? [], covered || on));
        ul.append(li);
      }
      return ul;
    };
    const writable = (shown[0]?.children ?? []).filter(
      (node) => !roots.find((root) => root.id === node.id)?.readOnly,
    );
    fieldset.append(list(writable, false));
    const unusable = chosen.filter((id) => !seen.has(id));
    if (unusable.length) {
      const forget = document.createElement('button');
      forget.type = 'button';
      forget.textContent = 'Forget them';
      forget.addEventListener('click', () => {
        for (const id of unusable) {
          save({ type: 'limit-folder', capability, id, on: false }, limitsStatus);
        }
      });
      const note = paragraph(
        `${unusable.length} chosen folder${unusable.length === 1 ? ' is' : 's are'} gone, protected, hidden, or read-only, and allow${unusable.length === 1 ? 's' : ''} nothing. `,
        'hint',
      );
      note.append(forget);
      fieldset.append(note);
    }
    if (unusable.length === chosen.length) {
      fieldset.append(paragraph(`Agents cannot ${capability} anywhere.`, 'warning'));
    }
    if (capability === 'delete') {
      fieldset.append(
        paragraph('Agents cannot move items into these folders from outside them.', 'hint'),
      );
    }
    fieldset.append(paragraph(`Up to ${MAX_LIMIT_FOLDERS} folders can be chosen.`, 'hint'));
    return fieldset;
  });
  limitsEl.replaceChildren(...fieldsets);
}

/** Each top-level folder with a preview of what is in it, how the browser
 * reports it, and the user's override. */
function renderRoots(tree: TreeNode[], overrides: readonly RootOverride[]): void {
  const detected = describeRoots(tree).roots;
  const now = describeRoots(applyPolicy(tree, { rootOverrides: [...overrides] })).roots;
  const nodes = tree[0]?.children ?? [];
  const fieldsets = nodes.map((node) => {
    const override = overrides.find((each) => each.id === node.id);
    const was = now.find((root) => root.id === node.id);
    const title = node.title || '(untitled)';
    const fieldset = document.createElement('fieldset');
    const legend = document.createElement('legend');
    legend.textContent = title;
    const children = node.children ?? [];
    const preview = children
      .slice(0, 5)
      .map((child) => child.title || '(untitled)')
      .join(', ');
    fieldset.append(
      legend,
      paragraph(
        `ID ${node.id}, ${children.length} item${children.length === 1 ? '' : 's'}${preview ? `: ${preview}${children.length > 5 ? ', ...' : ''}` : ''}`,
        'hint',
      ),
      paragraph(`Detected: ${describeRoot(detected.find((root) => root.id === node.id))}`, 'hint'),
      paragraph(`Now: ${describeRoot(was)}`, 'hint'),
    );

    const role = document.createElement('select');
    role.append(new Option('Role as detected', ''), ...ROLES.map((each) => new Option(each, each)));
    role.value = override?.role ?? '';
    const readOnly = document.createElement('input');
    readOnly.type = 'checkbox';
    readOnly.checked = override?.readOnly === true;
    const hidden = document.createElement('input');
    hidden.type = 'checkbox';
    hidden.checked = override?.hidden === true;
    const roleLabel = document.createElement('label');
    roleLabel.append(role);
    const readOnlyLabel = document.createElement('label');
    readOnlyLabel.append(readOnly, ' Read-only');
    const hiddenLabel = document.createElement('label');
    hiddenLabel.append(hidden, ' Hidden');
    fieldset.append(roleLabel, readOnlyLabel, hiddenLabel);

    const changed = () => {
      const change: Omit<RootOverride, 'id'> = {
        ...(role.value && { role: role.value as RootRole }),
        ...(readOnly.checked && { readOnly: true }),
        ...(hidden.checked && { hidden: true }),
      };
      const others = overrides.filter((each) => each.id !== node.id);
      const after = describeRoots(
        applyPolicy(tree, { rootOverrides: [...others, { ...change, id: node.id }] }),
      ).roots.find((root) => root.id === node.id);
      const writable = was?.readOnly && after && !after.readOnly;
      const shown = was?.hidden && !after?.hidden;
      if (
        (writable && !confirm(`Let agents change "${title}" as ${after.path}?`)) ||
        (shown && !confirm(`Let agents see "${title}" again?`))
      ) {
        void render();
        return;
      }
      save({ type: 'set-root-override', id: node.id, override: change }, rootsStatus);
    };
    for (const control of [role, readOnly, hidden]) {
      control.addEventListener('change', changed);
    }
    return fieldset;
  });
  const extra: HTMLElement[] = [];
  if (overrides.length) {
    const reset = document.createElement('button');
    reset.type = 'button';
    reset.textContent = 'Reset to detected';
    reset.addEventListener('click', () => {
      const writable = now.filter(
        (root) => root.readOnly && detected.some((d) => d.id === root.id && !d.readOnly),
      );
      if (
        (writable.length &&
          !confirm(`Let agents change ${writable.map((r) => `"${r.title}"`).join(', ')} again?`)) ||
        (overrides.some((each) => each.hidden) && !confirm('Let agents see hidden folders again?'))
      ) {
        return;
      }
      save({ type: 'reset-root-overrides' }, rootsStatus);
    });
    const gone = overrides.filter((each) => !nodes.some((node) => node.id === each.id)).length;
    const note = paragraph(
      gone
        ? `${gone} override${gone === 1 ? ' is for a folder that no longer exists' : 's are for folders that no longer exist'}. `
        : '',
      'hint',
    );
    note.append(reset);
    extra.push(note);
  }
  rootsEl.replaceChildren(...fieldsets, ...extra);
}

const transferStatus = document.getElementById('transfer-status')!;
const preview = document.getElementById('import-preview')!;
const applyButton = document.getElementById('import-apply') as HTMLButtonElement;
const fileInput = document.getElementById('import-file') as HTMLInputElement;
/** The file being previewed, until the user applies or cancels it. */
let importing: SettingsFile | undefined;

function items(texts: string[]): HTMLLIElement[] {
  return texts.map((text) => {
    const li = document.createElement('li');
    li.textContent = text;
    return li;
  });
}

function endImport(status: string): void {
  importing = undefined;
  preview.hidden = true;
  transferStatus.textContent = status;
}

function notImported(error: unknown): void {
  endImport(`Not imported: ${error instanceof Error ? error.message : 'it could not be read'}.`);
}

/** Works the preview out again on every redraw, so it always compares the
 * file with the settings and folders as they are now. */
function renderImport(policy: PolicyConfig, tree: TreeNode[]): void {
  if (!importing) {
    return;
  }
  let plan;
  try {
    plan = planImport(importing, policy, tree);
  } catch (error) {
    notImported(error);
    return;
  }
  const { changes, unmatched } = plan;
  const lost = policy === LOCKED_POLICY;
  const looser = changes.filter((each) => each.loosens).map((each) => each.text);
  document.getElementById('import-lost')!.hidden = !lost;
  document.getElementById('import-changes')!.replaceChildren(
    ...items(changes.length ? changes.map((each) => each.text) : ['Nothing.']).map((li, i) => {
      if (changes[i]?.loosens) {
        const mark = document.createElement('strong');
        mark.className = 'warning';
        mark.textContent = ' Gives agents more access.';
        li.append(mark);
      }
      return li;
    }),
  );
  const skipped = document.getElementById('import-unmatched')!;
  skipped.hidden = !unmatched.length;
  skipped.querySelector('ul')!.replaceChildren(...items(unmatched));
  applyButton.disabled = !changes.length;
  applyButton.onclick = () => {
    const bullets = (texts: string[]) => texts.map((text) => `\n- ${text}`).join('');
    const warnings = [
      ...(looser.length ? [`Give agents more access?${bullets(looser)}`] : []),
      ...(unmatched.length ? [`Import without these?${bullets(unmatched)}`] : []),
      ...(lost ? ['Replace settings that cannot be read, and the folders they protect?'] : []),
    ];
    if (warnings.length && !confirm(warnings.join('\n\n'))) {
      return;
    }
    applyButton.disabled = true;
    const failed = () => {
      transferStatus.textContent =
        'Not imported. If the settings just changed, check the preview and apply it again.';
      void render();
    };
    send({ type: 'import-settings', policy: plan.policy, basis: JSON.stringify(policy) }).then(
      (ok) => {
        if (ok !== true) {
          failed();
          return;
        }
        endImport('Imported.');
        void render();
      },
      failed,
    );
  };
  preview.hidden = false;
}

async function exportFile(): Promise<void> {
  const [{ policy }, tree] = await Promise.all([
    loadAccess(),
    browser.bookmarks.getTree() as Promise<TreeNode[]>,
  ]);
  if (policy === LOCKED_POLICY) {
    transferStatus.textContent = 'Not exported: the stored settings cannot be read.';
    return;
  }
  const { file, omitted } = exportSettings(policy, tree);
  const link = document.createElement('a');
  link.href = `data:application/json,${encodeURIComponent(`${JSON.stringify(file, null, 2)}\n`)}`;
  link.download = 'surftap-settings.json';
  link.click();
  transferStatus.textContent = omitted
    ? `Exported without the settings for ${omitted} folder${omitted === 1 ? '' : 's'} that no longer exist${omitted === 1 ? 's' : ''}.`
    : 'Exported.';
}

document.getElementById('export')!.addEventListener('click', () => {
  exportFile().catch(() => {
    transferStatus.textContent = 'Not exported.';
  });
});
document.getElementById('import')!.addEventListener('click', () => fileInput.click());
document.getElementById('import-cancel')!.addEventListener('click', () => endImport(''));
fileInput.addEventListener('change', () => {
  const file = fileInput.files?.[0];
  if (!file) {
    return;
  }
  endImport('');
  file
    .text()
    .then((text) => {
      importing = parseSettings(text);
      return render();
    })
    .catch(notImported);
  // So choosing the same file again fires another change.
  fileInput.value = '';
});

async function render(): Promise<void> {
  const [access, hub, session, tree] = await Promise.all([
    loadAccess(),
    getHub(),
    getSession(),
    browser.bookmarks.getTree() as Promise<TreeNode[]>,
  ]);
  renderLimits(tree, access.policy);
  renderProtected(tree, access.policy.protectedFolders ?? []);
  renderRoots(tree, access.policy.rootOverrides ?? []);
  renderImport(access.policy, tree);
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
    ...(session.connection?.state === 'connected'
      ? [paragraph(`Hub version: ${session.connection.hubVersion}`)]
      : []),
    paragraph('Forget the hub from the SurfTap toolbar button to pair again.', 'hint'),
  );
}

document.getElementById('version')!.textContent = extensionVersion();
browser.storage.onChanged.addListener(() => void render());
for (const event of [
  browser.bookmarks.onCreated,
  browser.bookmarks.onRemoved,
  browser.bookmarks.onChanged,
  browser.bookmarks.onMoved,
]) {
  event.addListener(() => void render());
}
void render();
