import { UNLOCK_DURATIONS, type UnlockDuration } from '../../src/protocol';

const DEFAULT_DURATION: UnlockDuration = '5m';

const statusEl = document.querySelector<HTMLSpanElement>('#status');
const durationEl = document.querySelector<HTMLSelectElement>('#duration');

if (statusEl) {
  statusEl.textContent = 'Locked (scaffold)';
}

if (durationEl) {
  durationEl.replaceChildren(
    ...UNLOCK_DURATIONS.map((duration) => {
      const option = document.createElement('option');
      option.value = duration;
      option.textContent = duration;
      option.selected = duration === DEFAULT_DURATION;
      return option;
    }),
  );
}
