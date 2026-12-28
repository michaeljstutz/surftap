import { expectMessage, HubError, TimeoutError, type Channel, type Connect } from './channel';
import {
  base64UrlDecode,
  base64UrlEncode,
  extTranscript,
  hubTranscript,
  type Bytes,
} from './handshake';
import { PING_INTERVAL_MS, STEP_TIMEOUT_MS, type PinnedHub } from './pair';
import {
  PROTOCOL_VERSION,
  type ExtensionMessage,
  type ExtensionMeta,
  type HubMessage,
  type SnapshotData,
  type SnapshotResult,
} from './protocol';
import { ToolError } from './errors';

export type ToolCall = Extract<HubMessage, { type: 'call' }>;
export type StatusMessage = Extract<ExtensionMessage, { type: 'status' }>;
/** A call is waiting for the user; its answer follows on the same call ID. */
export type OnPending = (pending: { requestId: string; expiresAt: string }) => void;
/** Sends a snapshot to the hub for this call; rejects if it was not saved. */
export type SaveSnapshot = (data: SnapshotData) => Promise<SnapshotResult>;
/**
 * Runs a tool call; resolves to `call_result` or `call_error`, never
 * rejects. Calls `onPending` first if the call waits for approval.
 */
export type Dispatch = (
  call: ToolCall,
  onPending: OnPending,
  saveSnapshot?: SaveSnapshot,
) => Promise<ExtensionMessage>;

/** How long to wait for `pong` before treating the socket as dead. */
export const PONG_TIMEOUT_MS = 10_000;
const MAX_BACKOFF_MS = 60_000;
/** Calls this worker runs at once. The hub caps the calls it waits on, but
 * one it gave up on can still be running here. */
export const MAX_RUNNING_CALLS = 64;

export type ConnectionStatus =
  | { state: 'connecting' }
  | { state: 'connected'; targetKey: string; hubVersion: string }
  | { state: 'offline'; reason: string; retryAt: number }
  /** The hub no longer trusts this browser; reconnecting cannot help. */
  | { state: 'repair_needed'; reason: string };

export interface ConnectionOptions {
  connect: Connect;
  hub: PinnedHub;
  keyPair: CryptoKeyPair;
  meta: () => Promise<ExtensionMeta>;
  onStatus: (status: ConnectionStatus) => void;
  dispatch: Dispatch;
  /** The gate state reported to the hub once connected and on `sendStatus`. */
  status?: () => Promise<StatusMessage>;
  /** Each connection ends, after the handshake or not. */
  onClosed?: () => void;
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
  private callsRunning = 0;
  private running = false;
  private channel: Channel | undefined;
  /** The channel once the handshake completed. */
  private ready: Channel | undefined;
  private statusQueue: Promise<void> = Promise.resolve();
  /** Calls waiting for the hub to save their snapshot, by call ID. */
  private readonly snapshots = new Map<
    number,
    { resolve(result: SnapshotResult): void; reject(error: Error): void }
  >();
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

  /**
   * Reports the gate state to the hub, if connected. Reports go one at a
   * time, so an older snapshot never lands after a newer one.
   */
  sendStatus(): Promise<void> {
    const report = async () => {
      const channel = this.ready;
      if (!channel || !this.options.status) {
        return;
      }
      const status = await this.options.status();
      if (this.ready === channel) {
        trySend(channel, status);
      }
    };
    const run = this.statusQueue.then(report, report);
    this.statusQueue = run.catch(() => {});
    return run;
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
      let ack: Extract<HubMessage, { type: 'hello_ack' }>;
      try {
        ack = expectMessage(await channel.next(STEP_TIMEOUT_MS), 'hello_ack');
      } catch (error) {
        // Anything listening on this port can refuse before proving itself;
        // only the hub's refusal after `hello_ack` means pair again.
        if (error instanceof HubError && error.code === 'repair_needed') {
          throw new Error(`refused before the hub proved itself (${error.message})`);
        }
        throw error;
      }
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
      this.ready = channel;
      this.options.onStatus({
        state: 'connected',
        targetKey: ready.targetKey,
        hubVersion: ack.hubVersion,
      });
      void this.sendStatus();
      await this.keepalive(channel);
    } finally {
      this.channel = undefined;
      this.ready = undefined;
      channel.close();
      for (const waiter of this.snapshots.values()) {
        waiter.reject(
          new ToolError('internal', 'the hub connection closed before the snapshot was saved'),
        );
      }
      this.snapshots.clear();
      this.options.onClosed?.();
    }
  }

  /** Runs tool calls and pings after `interval` of silence until it fails. */
  private async keepalive(channel: Channel): Promise<void> {
    const interval = this.options.pingIntervalMs ?? PING_INTERVAL_MS;
    const pongTimeout = this.options.pongTimeoutMs ?? PONG_TIMEOUT_MS;
    let pongDeadline: number | undefined;
    while (!this.stopped) {
      let message: HubMessage;
      try {
        message = await channel.next(
          pongDeadline === undefined ? interval : Math.max(0, pongDeadline - Date.now()),
        );
      } catch (error) {
        if (!(error instanceof TimeoutError) || pongDeadline !== undefined) {
          throw error;
        }
        channel.send({ type: 'ping' });
        pongDeadline = Date.now() + pongTimeout;
        continue;
      }
      if (message.type === 'call') {
        void this.runCall(channel, message);
        continue;
      }
      if (message.type === 'snapshot_saved' || message.type === 'snapshot_failed') {
        const waiter = this.snapshots.get(message.callId);
        this.snapshots.delete(message.callId);
        if (message.type === 'snapshot_saved') {
          waiter?.resolve(message.snapshot);
        } else {
          waiter?.reject(new ToolError('internal', `snapshot not saved: ${message.message}`));
        }
        continue;
      }
      // Besides calls, only `pong` is expected; anything else fails the session.
      expectMessage(message, 'pong');
      pongDeadline = undefined;
    }
  }

  private async runCall(channel: Channel, call: ToolCall): Promise<void> {
    if (this.callsRunning >= MAX_RUNNING_CALLS) {
      trySend(channel, {
        type: 'call_error',
        callId: call.callId,
        code: 'too_many_pending',
        message: `the browser is still running ${MAX_RUNNING_CALLS} calls; retry once they finish`,
      });
      return;
    }
    this.callsRunning += 1;
    try {
      const reply = await this.options.dispatch(
        call,
        ({ requestId, expiresAt }) => {
          trySend(channel, { type: 'call_pending', callId: call.callId, requestId, expiresAt });
        },
        (data) => this.saveSnapshot(channel, call.callId, data),
      );
      for (const message of splitReply(reply)) {
        trySend(channel, message);
      }
    } finally {
      this.callsRunning -= 1;
    }
  }

  private saveSnapshot(
    channel: Channel,
    callId: number,
    data: SnapshotData,
  ): Promise<SnapshotResult> {
    if (this.ready !== channel || this.snapshots.has(callId)) {
      return Promise.reject(new ToolError('internal', 'cannot send a snapshot now'));
    }
    return new Promise<SnapshotResult>((resolve, reject) => {
      this.snapshots.set(callId, { resolve, reject });
      try {
        for (const piece of splitText(JSON.stringify(data))) {
          channel.send({ type: 'snapshot_part', callId, ...piece });
        }
      } catch {
        this.snapshots.delete(callId);
        reject(new ToolError('internal', 'the hub connection closed before the snapshot was sent'));
      }
    });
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

function trySend(channel: Channel, message: ExtensionMessage): void {
  try {
    channel.send(message);
  } catch {
    // The connection closed; the hub reports it to the caller.
  }
}

/**
 * UTF-16 code units of result text per message. Even if JSON escaping grows
 * every unit to six bytes, a piece stays under the hub's 64 KiB limit.
 */
export const PART_UNITS = 8192;

/** Sends a large `call_result` as `call_result_part` pieces of its JSON text. */
export function splitReply(reply: ExtensionMessage): ExtensionMessage[] {
  if (reply.type !== 'call_result') {
    return [reply];
  }
  const text = JSON.stringify(reply.result);
  if (text.length <= PART_UNITS) {
    return [reply];
  }
  return splitText(text).map((piece) => ({
    type: 'call_result_part',
    callId: reply.callId,
    ...piece,
  }));
}

/** Pieces of `text` of at most `PART_UNITS`, never splitting a surrogate pair. */
function splitText(text: string): { data: string; last: boolean }[] {
  const pieces: { data: string; last: boolean }[] = [];
  let start = 0;
  do {
    let end = Math.min(start + PART_UNITS, text.length);
    if (end < text.length && /[\uD800-\uDBFF]/.test(text[end - 1]!)) {
      end--;
    }
    pieces.push({ data: text.slice(start, end), last: end === text.length });
    start = end;
  } while (start < text.length);
  return pieces;
}
