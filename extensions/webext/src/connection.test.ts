import { describe, expect, it } from 'vite-plus/test';
import {
  Connection,
  MAX_RUNNING_CALLS,
  PART_UNITS,
  splitReply,
  type ConnectionStatus,
  type Dispatch,
} from './connection';
import {
  base64UrlDecode,
  base64UrlEncode,
  extTranscript,
  hubId,
  hubTranscript,
  instanceId,
  type Bytes,
} from './handshake';
import type { PinnedHub } from './pair';
import type { ExtensionMessage } from './protocol';
import { FakeChannel } from './testing/fake-channel';

const META = { extensionVersion: '0.0.0', browser: 'chrome' };
const noDispatch: Dispatch = async (call) => ({
  type: 'call_error',
  callId: call.callId,
  code: 'unknown_tool',
  message: 'none',
});

async function keyPair(): Promise<CryptoKeyPair> {
  return (await crypto.subtle.generateKey('Ed25519', true, ['sign', 'verify'])) as CryptoKeyPair;
}

async function rawPublic(keys: CryptoKeyPair): Promise<Bytes> {
  return new Uint8Array(await crypto.subtle.exportKey('raw', keys.publicKey));
}

type Behavior =
  | 'ok'
  | 'bad_signature'
  | 'other_hub'
  | 'repair_needed'
  | 'early_refusal'
  | 'no_pong'
  | 'reject_auth';

/** A hub that answers each connection according to the next behavior. */
async function fakeHub(behaviors: Behavior[]) {
  const hubKeys = await keyPair();
  const extKeys = await keyPair();
  const hubPublicKey = await rawPublic(hubKeys);
  const pinned: PinnedHub = {
    hubId: await hubId(hubPublicKey),
    hubPublicKey: base64UrlEncode(hubPublicKey),
    wsUrl: 'ws://127.0.0.1:8277/ws',
    instanceId: await instanceId(await rawPublic(extKeys)),
    targetKey: 'laptop/chrome/work',
  };
  const channels: FakeChannel[] = [];
  const authVerified: boolean[] = [];
  const connect = async () => {
    const behavior = behaviors[channels.length] ?? 'ok';
    const channel = new FakeChannel();
    channels.push(channel);
    let extNonce: Bytes | undefined;
    const hubNonce = crypto.getRandomValues(new Uint8Array(32)) as Bytes;
    channel.onSend = (message: ExtensionMessage) => {
      void (async () => {
        if (message.type === 'hello') {
          // Anything on the port can refuse before proving itself.
          if (behavior === 'early_refusal') {
            channel.push({ type: 'error', code: 'repair_needed', message: 'unknown instance' });
            return;
          }
          extNonce = base64UrlDecode(message.extNonce);
          const signer = behavior === 'bad_signature' ? await keyPair() : hubKeys;
          const sig = await crypto.subtle.sign(
            'Ed25519',
            signer.privateKey,
            hubTranscript(extNonce, hubNonce, message.instanceId),
          );
          channel.push({
            type: 'hello_ack',
            protocolVersion: 2,
            hubId: behavior === 'other_hub' ? 'hub_aaaaaaaaaaaaaaaa' : pinned.hubId,
            hubVersion: '1.2.3',
            hubNonce: base64UrlEncode(hubNonce),
            hubSig: base64UrlEncode(new Uint8Array(sig)),
          });
        } else if (message.type === 'auth' && extNonce) {
          authVerified.push(
            await crypto.subtle.verify(
              'Ed25519',
              extKeys.publicKey,
              base64UrlDecode(message.extSig),
              extTranscript(extNonce, hubNonce, pinned.hubId),
            ),
          );
          channel.push(
            behavior === 'reject_auth'
              ? { type: 'error', code: 'auth_failed', message: 'signature verification failed' }
              : behavior === 'repair_needed'
                ? { type: 'error', code: 'repair_needed', message: 'unknown instance' }
                : { type: 'ready', targetKey: pinned.targetKey },
          );
        } else if (message.type === 'ping' && behavior !== 'no_pong') {
          channel.push({ type: 'pong' });
        }
      })();
    };
    return channel;
  };
  return { pinned, extKeys, connect, channels, authVerified };
}

function start(hub: Awaited<ReturnType<typeof fakeHub>>) {
  const statuses: ConnectionStatus[] = [];
  const connection = new Connection({
    connect: hub.connect,
    hub: hub.pinned,
    keyPair: hub.extKeys,
    meta: async () => META,
    dispatch: noDispatch,
    onStatus: (status) => statuses.push(status),
    pingIntervalMs: 10,
    pongTimeoutMs: 10,
    firstBackoffMs: 5,
  });
  connection.ensure();
  return { connection, statuses };
}

async function until(condition: () => boolean): Promise<void> {
  for (let i = 0; i < 200; i++) {
    if (condition()) {
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
  throw new Error('condition never held');
}

const states = (statuses: ConnectionStatus[]) => statuses.map((s) => s.state);

describe('Connection', () => {
  it('authenticates both ways and keeps the socket alive', async () => {
    const hub = await fakeHub(['ok']);
    const { connection, statuses } = start(hub);
    await until(() => hub.channels[0]!.sent.filter((m) => m.type === 'ping').length >= 3);
    expect(hub.authVerified).toEqual([true]);
    expect(statuses).toEqual([
      { state: 'connecting' },
      { state: 'connected', targetKey: 'laptop/chrome/work', hubVersion: '1.2.3' },
    ]);
    connection.stop();
    await until(() => hub.channels[0]!.closed);
    expect(hub.channels).toHaveLength(1);
  });

  it('refuses a hub that cannot sign for the pinned key, then retries', async () => {
    const hub = await fakeHub(['bad_signature', 'other_hub', 'ok']);
    const { connection, statuses } = start(hub);
    await until(() => statuses.some((s) => s.state === 'connected'));
    connection.stop();
    const offline = statuses.filter((s) => s.state === 'offline');
    expect(offline.map((s) => s.reason)).toEqual([
      'hub signature did not verify',
      'a different hub answered at this address',
    ]);
    // Neither impostor got a signature from this browser.
    expect(hub.channels[0]!.sent.map((m) => m.type)).toEqual(['hello']);
    expect(hub.channels[1]!.sent.map((m) => m.type)).toEqual(['hello']);
  });

  it('keeps retrying after a refusal that came before the hub proved itself', async () => {
    const hub = await fakeHub(['early_refusal', 'ok']);
    const { connection, statuses } = start(hub);
    await until(() => statuses.some((s) => s.state === 'connected'));
    connection.stop();
    expect(statuses).toContainEqual(
      expect.objectContaining({
        state: 'offline',
        reason: 'refused before the hub proved itself (unknown instance)',
      }),
    );
    expect(states(statuses)).not.toContain('repair_needed');
  });

  it('stops for good when the hub says to pair again', async () => {
    const hub = await fakeHub(['repair_needed']);
    const { connection, statuses } = start(hub);
    await until(() => statuses.some((s) => s.state === 'repair_needed'));
    connection.ensure();
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(hub.channels).toHaveLength(1);
    expect(states(statuses)).toEqual(['connecting', 'repair_needed']);
  });

  it('reconnects when pongs stop or auth fails', async () => {
    const hub = await fakeHub(['no_pong', 'reject_auth', 'ok']);
    const { connection, statuses } = start(hub);
    await until(() => states(statuses).filter((s) => s === 'connected').length === 2);
    connection.stop();
    expect(states(statuses)).toEqual([
      'connecting',
      'connected',
      'offline',
      'connecting',
      'offline',
      'connecting',
      'connected',
    ]);
    const reasons = statuses.flatMap((s) => (s.state === 'offline' ? [s.reason] : []));
    expect(reasons[0]).toBe('timed out waiting for the hub');
    expect(reasons[1]).toBe('signature verification failed');
  });

  it('stop gives up on a socket still opening', async () => {
    const hub = await fakeHub([]);
    let signal: AbortSignal | undefined;
    const connection = new Connection({
      connect: (_url, s) => {
        signal = s;
        return new Promise(() => {});
      },
      hub: hub.pinned,
      keyPair: hub.extKeys,
      meta: async () => META,
      dispatch: noDispatch,
      onStatus: () => {},
    });
    connection.ensure();
    await until(() => signal !== undefined);
    connection.stop();
    expect(signal!.aborted).toBe(true);
  });

  it('runs tool calls without stalling the keepalive', async () => {
    const hub = await fakeHub(['ok']);
    let release!: () => void;
    const slow = new Promise<void>((resolve) => (release = resolve));
    const connection = new Connection({
      connect: hub.connect,
      hub: hub.pinned,
      keyPair: hub.extKeys,
      meta: async () => META,
      dispatch: async (call) => {
        if (call.tool === 'slow') {
          await slow;
        }
        return { type: 'call_result', callId: call.callId, result: { tool: call.tool } };
      },
      onStatus: () => {},
      pingIntervalMs: 10,
      pongTimeoutMs: 50,
    });
    connection.ensure();
    await until(() => hub.channels[0]?.sent.some((m) => m.type === 'auth') ?? false);
    const channel = hub.channels[0]!;
    await until(() => channel.sent.some((m) => m.type === 'ping'));
    const call = (callId: number, tool: string) =>
      channel.push({ type: 'call', callId, tool, caller: 'agent', callerId: 'tok_a', args: {} });
    call(1, 'slow');
    call(2, 'fast');
    await until(() => channel.sent.some((m) => m.type === 'call_result' && m.callId === 2));
    // The slow call is still running; pings keep flowing meanwhile.
    const pings = channel.sent.filter((m) => m.type === 'ping').length;
    await until(() => channel.sent.filter((m) => m.type === 'ping').length > pings);
    release();
    await until(() => channel.sent.some((m) => m.type === 'call_result' && m.callId === 1));
    expect(channel.closed).toBe(false);
    connection.stop();
  });

  it('refuses calls past its limit while the earlier ones still run', async () => {
    const hub = await fakeHub(['ok']);
    let release!: () => void;
    const slow = new Promise<void>((resolve) => (release = resolve));
    const connection = new Connection({
      connect: hub.connect,
      hub: hub.pinned,
      keyPair: hub.extKeys,
      meta: async () => META,
      dispatch: async (call) => {
        await slow;
        return { type: 'call_result', callId: call.callId, result: {} };
      },
      onStatus: () => {},
      pingIntervalMs: 10,
      pongTimeoutMs: 50,
    });
    connection.ensure();
    await until(() => hub.channels[0]?.sent.some((m) => m.type === 'auth') ?? false);
    const channel = hub.channels[0]!;
    const call = (callId: number) =>
      channel.push({
        type: 'call',
        callId,
        tool: 't',
        caller: 'agent',
        callerId: 'tok_a',
        args: {},
      });
    for (let id = 1; id <= MAX_RUNNING_CALLS + 1; id++) {
      call(id);
    }
    const extra = MAX_RUNNING_CALLS + 1;
    await until(() => channel.sent.some((m) => m.type === 'call_error' && m.callId === extra));
    expect(channel.sent.find((m) => m.type === 'call_error')).toMatchObject({
      callId: extra,
      code: 'too_many_pending',
    });
    release();
    await until(
      () => channel.sent.filter((m) => m.type === 'call_result').length === MAX_RUNNING_CALLS,
    );
    // Finished calls free their places.
    call(extra + 1);
    await until(() => channel.sent.some((m) => m.type === 'call_result' && m.callId === extra + 1));
    connection.stop();
  });

  it('reports pending calls and the gate state, and says when the connection ends', async () => {
    const hub = await fakeHub(['ok']);
    let release!: () => void;
    const approved = new Promise<void>((resolve) => (release = resolve));
    let pendingApprovals = 0;
    let closed = 0;
    const connection = new Connection({
      connect: hub.connect,
      hub: hub.pinned,
      keyPair: hub.extKeys,
      meta: async () => META,
      dispatch: async (call, onPending) => {
        onPending({ requestId: 'req', expiresAt: '2026-01-01T00:10:00.000Z' });
        await approved;
        return { type: 'call_result', callId: call.callId, result: 'ok' };
      },
      status: async () => ({
        type: 'status',
        access: { settings: { read: 'prompt', write: 'prompt', delete: 'prompt' } },
        pendingApprovals,
      }),
      onClosed: () => closed++,
      onStatus: () => {},
      pingIntervalMs: 1000,
    });
    await connection.sendStatus();
    connection.ensure();
    await until(() => hub.channels[0]?.sent.some((m) => m.type === 'status') ?? false);
    const channel = hub.channels[0]!;
    expect(channel.sent.filter((m) => m.type === 'status')).toEqual([
      expect.objectContaining({ pendingApprovals: 0 }),
    ]);
    channel.push({
      type: 'call',
      callId: 4,
      tool: 'reader',
      caller: 'agent',
      callerId: 'tok_a',
      args: {},
    });
    await until(() => channel.sent.some((m) => m.type === 'call_pending'));
    expect(channel.sent.find((m) => m.type === 'call_pending')).toEqual({
      type: 'call_pending',
      callId: 4,
      requestId: 'req',
      expiresAt: '2026-01-01T00:10:00.000Z',
    });
    pendingApprovals = 1;
    await connection.sendStatus();
    expect(channel.sent.filter((m) => m.type === 'status').at(-1)).toMatchObject({
      pendingApprovals: 1,
    });
    release();
    await until(() => channel.sent.some((m) => m.type === 'call_result'));
    expect(closed).toBe(0);
    connection.stop();
    await until(() => closed === 1);
  });

  it('sends snapshots in parts and waits for the hub to save them', async () => {
    const hub = await fakeHub(['ok']);
    const results: unknown[] = [];
    const connection = new Connection({
      connect: hub.connect,
      hub: hub.pinned,
      keyPair: hub.extKeys,
      meta: async () => META,
      dispatch: async (call, _onPending, saveSnapshot) => {
        try {
          results.push(await saveSnapshot!({ note: 'x'.repeat(PART_UNITS), nodes: [] }));
        } catch (error) {
          results.push((error as Error).message);
        }
        return { type: 'call_result', callId: call.callId, result: null };
      },
      onStatus: () => {},
      pingIntervalMs: 1000,
    });
    connection.ensure();
    await until(() => hub.channels[0]?.sent.some((m) => m.type === 'auth') ?? false);
    const channel = hub.channels[0]!;
    await until(() => connection['ready'] !== undefined);
    const call = (callId: number) =>
      channel.push({
        type: 'call',
        callId,
        tool: 't',
        caller: 'agent',
        callerId: 'tok_a',
        args: {},
      });

    call(1);
    await until(() => channel.sent.some((m) => m.type === 'snapshot_part' && m.last));
    const parts = channel.sent.filter((m) => m.type === 'snapshot_part');
    expect(parts.length).toBe(2);
    expect(JSON.parse(parts.map((m) => (m as { data: string }).data).join(''))).toMatchObject({
      nodes: [],
    });
    channel.push({
      type: 'snapshot_saved',
      callId: 1,
      snapshot: { snapshotId: 'snap_1', folderCount: 0, bookmarkCount: 0 },
    });
    await until(() => results.length === 1);
    expect(results[0]).toEqual({ snapshotId: 'snap_1', folderCount: 0, bookmarkCount: 0 });

    call(2);
    await until(
      () => channel.sent.filter((m) => m.type === 'snapshot_part' && m.last).length === 2,
    );
    channel.push({ type: 'snapshot_failed', callId: 2, message: 'disk full' });
    await until(() => results.length === 2);
    expect(results[1]).toBe('snapshot not saved: disk full');

    call(3);
    await until(
      () => channel.sent.filter((m) => m.type === 'snapshot_part' && m.last).length === 3,
    );
    connection.stop();
    await until(() => results.length === 3);
    expect(results[2]).toMatch(/connection closed/);
  });

  it('sends status reports in the order they were asked for', async () => {
    const hub = await fakeHub(['ok']);
    const releases: (() => void)[] = [];
    let asked = 0;
    const connection = new Connection({
      connect: hub.connect,
      hub: hub.pinned,
      keyPair: hub.extKeys,
      meta: async () => META,
      dispatch: noDispatch,
      status: async () => {
        const n = asked++;
        await new Promise<void>((resolve) => releases.push(resolve));
        return {
          type: 'status',
          access: { settings: { read: 'prompt', write: 'prompt', delete: 'prompt' } },
          pendingApprovals: n,
        };
      },
      onStatus: () => {},
      pingIntervalMs: 1000,
    });
    connection.ensure();
    await until(() => releases.length === 1);
    const second = connection.sendStatus();
    const third = connection.sendStatus();
    // Each snapshot is taken only after the previous report went out.
    releases[0]!();
    await until(() => releases.length === 2);
    releases[1]!();
    await second;
    await until(() => releases.length === 3);
    releases[2]!();
    await third;
    const sent = hub.channels[0]!.sent.filter((m) => m.type === 'status');
    expect(sent.map((m) => (m as { pendingApprovals: number }).pendingApprovals)).toEqual([
      0, 1, 2,
    ]);
    connection.stop();
  });

  it('retries immediately when ensured during backoff', async () => {
    const hub = await fakeHub(['bad_signature', 'ok']);
    const connection = new Connection({
      connect: hub.connect,
      hub: hub.pinned,
      keyPair: hub.extKeys,
      meta: async () => META,
      dispatch: noDispatch,
      onStatus: () => {},
      firstBackoffMs: 60_000,
    });
    connection.ensure();
    await until(() => hub.channels.length === 1 && hub.channels[0]!.closed);
    connection.ensure();
    await until(() => hub.channels.length === 2);
    connection.stop();
  });
});

describe('splitReply', () => {
  it('sends small results and errors whole', () => {
    const small: ExtensionMessage = { type: 'call_result', callId: 1, result: { a: 1 } };
    const error: ExtensionMessage = {
      type: 'call_error',
      callId: 1,
      code: 'internal',
      message: 'x',
    };
    expect(splitReply(small)).toEqual([small]);
    expect(splitReply(error)).toEqual([error]);
  });

  it('splits large results into pieces under 64 KiB without breaking surrogate pairs', () => {
    // A leading quote shifts every pair so one straddles a piece boundary.
    const result = { text: '\u0001'.repeat(PART_UNITS) + '😀'.repeat(PART_UNITS) };
    const parts = splitReply({ type: 'call_result', callId: 9, result });
    expect(parts.length).toBeGreaterThan(2);
    let text = '';
    parts.forEach((part, i) => {
      if (part.type !== 'call_result_part') {
        throw new Error(part.type);
      }
      expect(part.callId).toBe(9);
      expect(part.last).toBe(i === parts.length - 1);
      expect(/^[\uDC00-\uDFFF]/.test(part.data)).toBe(false);
      expect(new TextEncoder().encode(JSON.stringify(part)).length).toBeLessThan(64 << 10);
      text += part.data;
    });
    expect(JSON.parse(text)).toEqual(result);
  });
});
