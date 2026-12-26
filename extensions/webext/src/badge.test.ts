import { describe, expect, it } from 'vite-plus/test';
import { DEFAULT_POLICY, UNTIL_RESUMED, type AccessState } from './access';
import { badgeFor, nextChange } from './badge';

const NOW = 1_800_000_000_000;
const MINUTE = 60_000;

function unlockedFor(ms: number): AccessState {
  return {
    policy: DEFAULT_POLICY,
    unlockStartedAt: NOW,
    unlockSession: NOW,
    unlockExpiresAt: NOW + ms,
    unlockScope: ['read'],
  };
}

describe('badgeFor', () => {
  it('shows the time left in a window', () => {
    expect(badgeFor(unlockedFor(60 * MINUTE), 0, NOW).text).toBe('1h');
    expect(badgeFor(unlockedFor(30 * MINUTE), 0, NOW).text).toBe('30m');
    expect(badgeFor(unlockedFor(4 * MINUTE + 1), 0, NOW).text).toBe('5m');
    expect(badgeFor(unlockedFor(MINUTE - 1), 0, NOW).text).toBe('<1m');
    expect(badgeFor(unlockedFor(MINUTE), 0, NOW + MINUTE).text).toBe('');
  });

  it('puts paused before pending before working before the countdown', () => {
    const state = { ...unlockedFor(5 * MINUTE), pausedUntil: UNTIL_RESUMED };
    expect(badgeFor(state, 2, NOW, 1).text).toBe('||');
    expect(badgeFor(unlockedFor(5 * MINUTE), 2, NOW, 3)).toEqual({ text: '3', color: '#d97706' });
    expect(badgeFor(unlockedFor(5 * MINUTE), 2, NOW).text).toBe('...');
    expect(badgeFor({ policy: DEFAULT_POLICY }, 0, NOW).text).toBe('');
  });
});

describe('nextChange', () => {
  it('is the earliest future window or pause end', () => {
    const state = { ...unlockedFor(5 * MINUTE), pausedUntil: NOW + MINUTE };
    expect(nextChange(state, NOW)).toBe(NOW + MINUTE);
    expect(nextChange({ ...state, pausedUntil: UNTIL_RESUMED }, NOW)).toBe(NOW + 5 * MINUTE);
    expect(nextChange(state, NOW + 5 * MINUTE)).toBeUndefined();
  });
});
