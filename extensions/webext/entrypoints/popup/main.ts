import { UNLOCK_DURATIONS } from '../../src/protocol';

const statusEl = document.querySelector<HTMLSpanElement>('#status');
const durationEl = document.querySelector<HTMLSelectElement>('#duration');

if (statusEl) {
  statusEl.textContent = 'Locked (scaffold)';
}

if (durationEl && durationEl.options.length !== UNLOCK_DURATIONS.length) {
  durationEl.replaceChildren(
    ...UNLOCK_DURATIONS.map((duration) => {
      const option = document.createElement('option');
      option.value = duration;
      option.textContent = duration;
      return option;
    }),
  );
}
