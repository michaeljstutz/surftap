import { describe, expect, it } from 'vite-plus/test';
import type { Connect } from './channel';
import type { ConnectionStatus } from './connection';
import { Controller, type ControllerDeps } from './controller';
import { base64UrlDecode, base64UrlEncode, hubId, hubTranscript, type Bytes } from './handshake';
import type { PinnedHub } from './pair';
import type { PairingProgress } from './state';
import { FakeChannel } from './testing/fake-channel';

const HUB: PinnedHub = {
  hubId: 'hub_aaaaaaaaaaaaaaaa',
  hubPublicKey: 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',
  wsUrl: 'ws://127.0.0.1:47831/ws',
  instanceId: 'tgt_aaaaaaaaaaaaaaaa',
  targetKey: 'laptop/chrome/work',
};

/** In-memory storage and keys that survive a simulated worker restart. */
function fakeStore(connect: Connect) {
  const state = {
    hub: HUB as PinnedHub | undefined,
    repairNeeded: undefined as string | undefined,
    keyPair: {} as CryptoKeyPair | undefined,
    pairing: undefined as PairingProgress | undefined,
    connection: undefined as ConnectionStatus | undefined,
    locks: 0,
  };
  let setHubGate: Promise<void> = Promise.resolve();
  const deps: ControllerDeps = {
    connect,
    dispatch: async (call) => ({
      type: 'call_error',
      callId: call.callId,
      code: 'unknown_tool',
      message: 'none',
    }),
    collectMeta: async () => ({ extensionVersion: '0.0.0', browser: 'chrome' }),
    loadOrCreateKeyPair: async () => state.keyPair ?? (state.keyPair = {} as CryptoKeyPair),
    loadKeyPair: async () => state.keyPair,
    deleteKeyPair: async () => {
      state.keyPair = undefined;
    },
    getHub: async () => state.hub,
    setHub: async (hub) => {
      await setHubGate;
      state.hub = hub;
      state.repairNeeded = undefined;
    },
    getRepairNeeded: async () => state.repairNeeded,
    setRepairNeeded: async (reason) => {
      state.repairNeeded = reason;
    },
    getPairing: async () => state.pairing,
    setPairing: async (progress) => {
      state.pairing = progress;
    },
    setConnection: async (status) => {
      state.connection = status;
    },
    lock: async () => {
      state.locks++;
    },
  };
  return {
    state,
    deps,
    holdSetHub(): () => void {
      let release!: () => void;
      setHubGate = new Promise((resolve) => (release = resolve));
      return release;
    },
  };
}

async function until(condition: () => boolean): Promise<void> {
  while (!condition()) {
    await new Promise((resolve) => setTimeout(resolve, 1));
  }
}

describe('Controller', () => {
  it('does not connect from a hub that Forget is deleting', async () => {
    let connects = 0;
    const store = fakeStore(() => {
      connects++;
      return new Promise(() => {});
    });
    const controller = new Controller(store.deps);
    const release = store.holdSetHub();
    const forgetting = controller.forget();
    // The reconnect alarm fires while Forget is still clearing storage.
    const ensuring = controller.ensure();
    await new Promise((resolve) => setTimeout(resolve, 5));
    release();
    await Promise.all([forgetting, ensuring]);
    expect(connects).toBe(0);
    expect(store.state.hub).toBeUndefined();
    expect(store.state.keyPair).toBeUndefined();
    expect(store.state.connection).toBeUndefined();
  });

  it('pairs with a new key when started during Forget', async () => {
    const store = fakeStore(() => new Promise(() => {}));
    const oldKey = store.state.keyPair;
    const used: Array<CryptoKeyPair | undefined> = [];
    const loadOrCreate = store.deps.loadOrCreateKeyPair;
    store.deps.loadOrCreateKeyPair = async () => {
      const keyPair = await loadOrCreate();
      used.push(keyPair);
      return keyPair;
    };
    const controller = new Controller(store.deps);
    const release = store.holdSetHub();
    const forgetting = controller.forget();
    const pairing = controller.pair({ pairingString: 'x', machine: 'm', profile: 'p' });
    await new Promise((resolve) => setTimeout(resolve, 5));
    release();
    await Promise.all([forgetting, pairing]);
    expect(used).toHaveLength(1);
    expect(used[0]).not.toBe(oldKey);
    expect(store.state.keyPair).toBe(used[0]);
  });

  it('stops the running connection on Forget', async () => {
    const signals: AbortSignal[] = [];
    const store = fakeStore((_url, signal) => {
      signals.push(signal!);
      return new Promise(() => {});
    });
    const controller = new Controller(store.deps);
    await controller.start();
    await until(() => signals.length === 1);
    await controller.forget();
    expect(signals[0]!.aborted).toBe(true);
    // An unlock window must not carry over to a hub paired later.
    expect(store.state.locks).toBe(1);
  });

  it('reports when a connection ends, and sends status only while connected', async () => {
    const channels: FakeChannel[] = [];
    const store = fakeStore(async () => {
      const channel = new FakeChannel();
      channels.push(channel);
      return channel;
    });
    let closed = 0;
    let statusAsked = 0;
    const controller = new Controller({
      ...store.deps,
      onClosed: () => closed++,
      status: async () => {
        statusAsked++;
        throw new Error('not connected');
      },
    });
    await controller.sendStatus();
    await controller.start();
    await until(() => channels.length === 1);
    await controller.sendStatus();
    channels[0]!.close();
    await until(() => closed === 1);
    expect(statusAsked).toBe(0);
    await controller.forget();
  });

  it('remembers repair_needed across a worker restart, even without a reason', async () => {
    // The hub proves itself, then refuses this browser.
    const generate = async () =>
      (await crypto.subtle.generateKey('Ed25519', true, ['sign', 'verify'])) as CryptoKeyPair;
    const hubKeys = await generate();
    const extKeys = await generate();
    const hubPublic = new Uint8Array(await crypto.subtle.exportKey('raw', hubKeys.publicKey));
    const pinned: PinnedHub = {
      ...HUB,
      hubId: await hubId(hubPublic as Bytes),
      hubPublicKey: base64UrlEncode(hubPublic as Bytes),
    };
    let connects = 0;
    const store = fakeStore(async () => {
      connects++;
      const channel = new FakeChannel();
      channel.onSend = (message) => {
        void (async () => {
          if (message.type === 'hello') {
            const hubNonce = crypto.getRandomValues(new Uint8Array(32)) as Bytes;
            const sig = await crypto.subtle.sign(
              'Ed25519',
              hubKeys.privateKey,
              hubTranscript(base64UrlDecode(message.extNonce), hubNonce, message.instanceId),
            );
            channel.push({
              type: 'hello_ack',
              protocolVersion: 2,
              hubId: pinned.hubId,
              hubVersion: '0.0.0',
              hubNonce: base64UrlEncode(hubNonce),
              hubSig: base64UrlEncode(new Uint8Array(sig) as Bytes),
            });
          } else if (message.type === 'auth') {
            channel.push({ type: 'error', code: 'repair_needed', message: '' });
          }
        })();
      };
      return channel;
    });
    store.state.hub = pinned;
    store.state.keyPair = extKeys;
    await new Controller(store.deps).start();
    await until(() => store.state.connection?.state === 'repair_needed');
    expect(store.state.repairNeeded).toBe('the hub no longer trusts this browser');

    // A new worker with the same storage stays put.
    const restarted = new Controller(store.deps);
    await restarted.start();
    await restarted.ensure();
    expect(connects).toBe(1);
    expect(store.state.connection).toEqual({
      state: 'repair_needed',
      reason: 'the hub no longer trusts this browser',
    });
  });

  it('clears a pairing the worker restart cut off', async () => {
    const store = fakeStore(() => new Promise(() => {}));
    store.state.hub = undefined;
    store.state.pairing = { state: 'confirm', code: '123456' };
    await new Controller(store.deps).start();
    expect(store.state.pairing).toBeUndefined();
  });
});
