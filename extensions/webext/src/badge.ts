// The toolbar badge: paused, requests waiting for approval, working, or the
// time left in an unlock window.
import { paused, unlocked, UNTIL_RESUMED, type AccessState } from './access';

export interface Badge {
  text: string;
  color: string;
}

const MINUTE = 60_000;

export function badgeFor(state: AccessState, working: number, now: number, pending = 0): Badge {
  if (paused(state, now)) {
    return { text: '||', color: '#6b7280' };
  }
  if (pending > 0) {
    return { text: String(pending), color: '#d97706' };
  }
  if (working > 0) {
    return { text: '...', color: '#2563eb' };
  }
  if (unlocked(state, now) && state.unlockScope?.length) {
    const left = state.unlockExpiresAt! - now;
    const text =
      left < MINUTE ? '<1m' : left >= 60 * MINUTE ? '1h' : `${Math.ceil(left / MINUTE)}m`;
    return { text, color: '#16a34a' };
  }
  return { text: '', color: '#6b7280' };
}

/** When the badge next changes on its own: a window or pause ending. */
export function nextChange(state: AccessState, now: number): number | undefined {
  const times = [state.unlockExpiresAt, state.pausedUntil].filter(
    (t): t is number => t !== undefined && t > now && t !== UNTIL_RESUMED,
  );
  return times.length ? Math.min(...times) : undefined;
}
