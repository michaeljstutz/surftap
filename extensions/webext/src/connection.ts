import { expectMessage, HubError, TimeoutError, type Channel, type Connect } from './channel';
import {
  base64UrlDecode,
  base64UrlEncode,
  extTranscript,
  hubTranscript,
  type Bytes,
} from './handshake';
import { PING_INTERVAL_MS, STEP_TIMEOUT_MS, type PinnedHub } from './pair';
import { PROTOCOL_VERSION, type ExtensionMeta } from './protocol';

/** How long to wait for `pong` before treating the socket as dead. */
export const PONG_TIMEOUT_MS = 10_000;
const MAX_BACKOFF_MS = 60_000;

export type ConnectionStatus =
  | { state: 'connecting' }
  | { state: 'connected'; targetKey: string }
  | { state: 'offline'; reason: string; retryAt: number }
  /** The hub no longer trusts this browser; reconnecting cannot help. */
  | { state: 'repair_needed'; reason: string };

export interface ConnectionOptions {
  connect: Connect;
  hub: PinnedHub;
  keyPair: CryptoKeyPair;
  meta: () => Promise<ExtensionMeta>;
  onStatus: (status: ConnectionStatus) => void;
  pingIntervalMs?: number;
  pongTimeoutMs?: number;
  firstBackoffMs?: number;
}

/**
 * Keeps one authenticated connection to the pinned hub, reconnecting with
 * exponential backoff until stopped or the hub says to pair again.
 */
export class Connection {
  private stopped = false;
  private running = false;
  private channel: Channel | undefined;
  private readonly stopping = new AbortController();
  private wake: (() => void) | undefined;

  constructor(private readonly options: ConnectionOptions) {}

  /** Starts the loop, or retries now if it is waiting to reconnect. */
  ensure(): void {
    if (this.stopped) {
      return;
    }
    if (this.running) {
      this.wake?.();
      return;
    }
    this.running = true;
    void this.run().finally(() => {
      this.running = false;
    });
  }

  stop(): void {
    this.stopped = true;
    this.stopping.abort();
    this.channel?.close();
    this.wake?.();
  }

  private async run(): Promise<void> {
    const firstBackoff = this.options.firstBackoffMs ?? 1_000;
    let backoff = firstBackoff;
    while (!this.stopped) {
      this.options.onStatus({ state: 'connecting' });
      let reason: string;
      try {
        await this.session(() => {
          backoff = firstBackoff;
        });
        reason = 'connection closed';
      } catch (error) {
        if (error instanceof HubError && error.code === 'repair_needed') {
          this.stopped = true;
          this.options.onStatus({ state: 'repair_needed', reason: error.message });
          return;
        }
        reason = error instanceof Error ? error.message : String(error);
      }
      if (this.stopped) {
        return;
      }
      this.options.onStatus({ state: 'offline', reason, retryAt: Date.now() + backoff });
      await this.sleep(backoff);
      backoff = Math.min(backoff * 2, MAX_BACKOFF_MS);
    }
  }

  /** One connection: handshake, then keepalives until it fails. */
  private async session(onReady: () => void): Promise<void> {
    const { hub, keyPair } = this.options;
    const channel = await this.options.connect(hub.wsUrl, this.stopping.signal);
    this.channel = channel;
    try {
      if (this.stopped) {
        return;
      }
      const extNonce = crypto.getRandomValues(new Uint8Array(32));
      channel.send({
        type: 'hello',
        protocolVersion: PROTOCOL_VERSION,
        instanceId: hub.instanceId,
        extNonce: base64UrlEncode(extNonce),
        meta: await this.options.meta(),
      });
      const ack = expectMessage(await channel.next(STEP_TIMEOUT_MS), 'hello_ack');
      if (ack.protocolVersion !== PROTOCOL_VERSION) {
        throw new Error(`hub speaks protocol version ${ack.protocolVersion}`);
      }
      // The hub proves itself first; an impostor learns nothing from us.
      if (ack.hubId !== hub.hubId) {
        throw new Error('a different hub answered at this address');
      }
      const hubNonce = base64UrlDecode(ack.hubNonce);
      const hubKey = await crypto.subtle.importKey(
        'raw',
        base64UrlDecode(hub.hubPublicKey),
        'Ed25519',
        false,
        ['verify'],
      );
      const signed = await crypto.subtle.verify(
        'Ed25519',
        hubKey,
        base64UrlDecode(ack.hubSig),
        hubTranscript(extNonce, hubNonce, hub.instanceId),
      );
      if (!signed) {
        throw new Error('hub signature did not verify');
      }
      const extSig = new Uint8Array(
        await crypto.subtle.sign(
          'Ed25519',
          keyPair.privateKey,
          extTranscript(extNonce, hubNonce, hub.hubId),
        ),
      );
      channel.send({ type: 'auth', extSig: base64UrlEncode(extSig as Bytes) });
      const ready = expectMessage(await channel.next(STEP_TIMEOUT_MS), 'ready');
      onReady();
      this.options.onStatus({ state: 'connected', targetKey: ready.targetKey });
      await this.keepalive(channel);
    } finally {
      this.channel = undefined;
      channel.close();
    }
  }

  private async keepalive(channel: Channel): Promise<void> {
    const interval = this.options.pingIntervalMs ?? PING_INTERVAL_MS;
    const pongTimeout = this.options.pongTimeoutMs ?? PONG_TIMEOUT_MS;
    while (!this.stopped) {
      try {
        // Nothing but `pong` is expected yet; anything else fails the session.
        expectMessage(await channel.next(interval), 'pong');
        continue;
      } catch (error) {
        if (!(error instanceof TimeoutError)) {
          throw error;
        }
      }
      channel.send({ type: 'ping' });
      expectMessage(await channel.next(pongTimeout), 'pong');
    }
  }

  private sleep(ms: number): Promise<void> {
    return new Promise<void>((resolve) => {
      const timer = setTimeout(done, ms);
      function done() {
        clearTimeout(timer);
        resolve();
      }
      this.wake = done;
    }).finally(() => {
      this.wake = undefined;
    });
  }
}
