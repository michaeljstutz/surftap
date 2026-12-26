import { afterEach, beforeEach, describe, expect, it, vi } from 'vite-plus/test';
import { CONNECT_TIMEOUT_MS, connectWebSocket } from './channel';

/** A WebSocket that never opens unless the test says so. */
class StalledSocket extends EventTarget {
  static last: StalledSocket | undefined;
  closed = false;
  constructor(readonly url: string) {
    super();
    StalledSocket.last = this;
  }
  close(): void {
    this.closed = true;
  }
}

describe('connectWebSocket', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', StalledSocket);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it('gives up on a socket that never opens', async () => {
    const pending = connectWebSocket('ws://hub/ws');
    const settled = expect(pending).rejects.toThrow('timed out connecting to ws://hub/ws');
    await vi.advanceTimersByTimeAsync(CONNECT_TIMEOUT_MS);
    await settled;
    expect(StalledSocket.last!.closed).toBe(true);
  });

  it('closes a connecting socket when aborted', async () => {
    const controller = new AbortController();
    const pending = connectWebSocket('ws://hub/ws', controller.signal);
    controller.abort(new Error('cancelled'));
    await expect(pending).rejects.toThrow('cancelled');
    expect(StalledSocket.last!.closed).toBe(true);
  });

  it('resolves once the socket opens', async () => {
    const pending = connectWebSocket('ws://hub/ws');
    StalledSocket.last!.dispatchEvent(new Event('open'));
    await expect(pending).resolves.toBeDefined();
    await vi.advanceTimersByTimeAsync(CONNECT_TIMEOUT_MS);
    expect(StalledSocket.last!.closed).toBe(false);
  });
});
