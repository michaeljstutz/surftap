import { describe, expect, it } from 'vite-plus/test';
import { HubError } from './channel';
import { base64UrlDecode, base64UrlEncode, hubId, instanceId, type Bytes } from './handshake';
import { pair, type PairRequest } from './pair';
import { confirmationCode, extMac, hubMacInput, type PairingTranscript } from './pairing';
import type { ExtensionMessage, ExtensionMeta } from './protocol';
import { FakeChannel } from './testing/fake-channel';

const META: ExtensionMeta = { extensionVersion: '0.0.0', browser: 'chrome', os: 'linux' };
const SECRET = Uint8Array.from([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]) as Bytes;
const REQUEST: PairRequest = {
  pairingString: `ws://127.0.0.1:47831/ws#${crockford(SECRET)}`,
  machine: 'laptop',
  profile: 'work',
  alias: 'lappy',
};

function crockford(bytes: Bytes): string {
  const alphabet = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
  let value = 0n;
  for (const byte of bytes) {
    value = (value << 8n) | BigInt(byte);
  }
  let out = '';
  for (let i = 0; i < 16; i++) {
    out = alphabet[Number(value & 31n)] + out;
    value >>= 5n;
  }
  return out;
}

async function keyPair(): Promise<CryptoKeyPair> {
  return (await crypto.subtle.generateKey('Ed25519', true, ['sign', 'verify'])) as CryptoKeyPair;
}

async function rawPublic(keys: CryptoKeyPair): Promise<Bytes> {
  return new Uint8Array(await crypto.subtle.exportKey('raw', keys.publicKey));
}

async function until(condition: () => boolean): Promise<void> {
  while (!condition()) {
    await new Promise((resolve) => setTimeout(resolve, 1));
  }
}

interface HubScript {
  secret?: Bytes;
  wrongHubId?: boolean;
  /** Pings to answer before sending `pair_complete`. */
  pingsBeforeComplete?: number;
}

/** Plays the hub side of pairing and records what it checked. */
async function fakeHub(script: HubScript = {}) {
  const hubKeys = await keyPair();
  const hubPublicKey = await rawPublic(hubKeys);
  const id = await hubId(hubPublicKey);
  const hubNonce = crypto.getRandomValues(new Uint8Array(32)) as Bytes;
  const channel = new FakeChannel();
  const seen = { extMacValid: false, code: '', pings: 0 };
  let transcript: PairingTranscript | undefined;
  channel.onSend = (message: ExtensionMessage) => {
    void (async () => {
      if (message.type === 'pair_hello') {
        const extPublicKey = base64UrlDecode(message.extPublicKey);
        transcript = {
          hubId: id,
          hubPublicKey,
          instanceId: await instanceId(extPublicKey),
          extPublicKey,
          extCommit: base64UrlDecode(message.extCommit),
          hubNonce,
          machine: message.machine,
          browser: message.meta.browser,
          profile: message.profile,
          ...(message.alias ? { alias: message.alias } : {}),
        };
        const key = await crypto.subtle.importKey(
          'raw',
          script.secret ?? SECRET,
          { name: 'HMAC', hash: 'SHA-256' },
          false,
          ['sign'],
        );
        const hubMac = new Uint8Array(
          await crypto.subtle.sign('HMAC', key, hubMacInput(transcript)),
        );
        channel.push({
          type: 'pair_hello_ack',
          protocolVersion: 1,
          hubId: script.wrongHubId ? 'hub_aaaaaaaaaaaaaaaa' : id,
          hubPublicKey: base64UrlEncode(hubPublicKey),
          hubNonce: base64UrlEncode(hubNonce),
          hubMac: base64UrlEncode(hubMac),
        });
      } else if (message.type === 'pair_confirm' && transcript) {
        const extNonce = base64UrlDecode(message.extNonce);
        const expected = await extMac(transcript, SECRET, extNonce);
        seen.extMacValid = base64UrlEncode(expected) === message.extMac;
        seen.code = await confirmationCode(transcript, extNonce);
        if (!script.pingsBeforeComplete) {
          channel.push({ type: 'pair_complete', targetKey: 'laptop/chrome/work' });
        }
      } else if (message.type === 'ping') {
        seen.pings += 1;
        channel.push({ type: 'pong' });
        if (seen.pings === script.pingsBeforeComplete) {
          channel.push({ type: 'pair_complete', targetKey: 'laptop/chrome/work' });
        }
      }
    })();
  };
  return { channel, seen, id, hubPublicKey };
}

describe('pair', () => {
  it('pairs after the hub proves the secret and keeps the worker alive', async () => {
    const hub = await fakeHub({ pingsBeforeComplete: 2 });
    const keys = await keyPair();
    let shown = '';
    const pinned = await pair(REQUEST, {
      connect: async (url) => {
        expect(url).toBe('ws://127.0.0.1:47831/ws');
        return hub.channel;
      },
      keyPair: keys,
      meta: META,
      onCode: (code) => {
        shown = code;
      },
      pingIntervalMs: 10,
    });

    expect(hub.seen.extMacValid).toBe(true);
    expect(shown).toMatch(/^\d{6}$/);
    expect(shown).toBe(hub.seen.code);
    expect(hub.seen.pings).toBe(2);
    expect(pinned).toEqual({
      hubId: hub.id,
      hubPublicKey: base64UrlEncode(hub.hubPublicKey),
      wsUrl: 'ws://127.0.0.1:47831/ws',
      instanceId: await instanceId(await rawPublic(keys)),
      targetKey: 'laptop/chrome/work',
    });
    expect(hub.channel.closed).toBe(true);
  });

  it('stops before revealing anything when the hub MAC is wrong', async () => {
    const hub = await fakeHub({ secret: new Uint8Array(10) as Bytes });
    await expect(
      pair(REQUEST, {
        connect: async () => hub.channel,
        keyPair: await keyPair(),
        meta: META,
        onCode: () => {},
      }),
    ).rejects.toThrow('did not prove the pairing secret');
    expect(hub.channel.sent.map((m) => m.type)).toEqual(['pair_hello']);
    expect(hub.channel.closed).toBe(true);
  });

  it('rejects a hub ID that does not match the hub key', async () => {
    const hub = await fakeHub({ wrongHubId: true });
    await expect(
      pair(REQUEST, {
        connect: async () => hub.channel,
        keyPair: await keyPair(),
        meta: META,
        onCode: () => {},
      }),
    ).rejects.toThrow('hub ID does not match');
  });

  it('surfaces hub errors with their code', async () => {
    const channel = new FakeChannel();
    channel.onSend = () =>
      channel.push({
        type: 'error',
        code: 'pairing_unavailable',
        message: 'no pairing session is open',
      });
    const error = await pair(REQUEST, {
      connect: async () => channel,
      keyPair: await keyPair(),
      meta: META,
      onCode: () => {},
    }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(HubError);
    expect((error as HubError).code).toBe('pairing_unavailable');
  });

  it('cancels while waiting for approval', async () => {
    const hub = await fakeHub({ pingsBeforeComplete: 1000 });
    const controller = new AbortController();
    const pending = pair(REQUEST, {
      connect: async () => hub.channel,
      keyPair: await keyPair(),
      meta: META,
      onCode: () => controller.abort(),
      signal: controller.signal,
    });
    await expect(pending).rejects.toThrow('connection closed');
    expect(hub.channel.closed).toBe(true);
  });

  it('cancels while the socket is still opening', async () => {
    const controller = new AbortController();
    const channel = new FakeChannel();
    let signal: AbortSignal | undefined;
    let opened!: () => void;
    const pending = pair(REQUEST, {
      connect: (_url, s) => {
        signal = s;
        return new Promise((resolve) => (opened = () => resolve(channel)));
      },
      keyPair: await keyPair(),
      meta: META,
      onCode: () => {},
      signal: controller.signal,
    });
    await until(() => signal !== undefined);
    controller.abort();
    expect(signal!.aborted).toBe(true);
    // A connector that opens anyway: nothing is sent on it.
    opened();
    await expect(pending).rejects.toThrow();
    expect(channel.sent).toEqual([]);
    expect(channel.closed).toBe(true);
  });

  it('rejects malformed pairing strings before connecting', async () => {
    let connected = false;
    await expect(
      pair(
        { ...REQUEST, pairingString: 'https://hub/ws#0000000000000000' },
        {
          connect: async () => {
            connected = true;
            return new FakeChannel();
          },
          keyPair: await keyPair(),
          meta: META,
          onCode: () => {},
        },
      ),
    ).rejects.toThrow('ws:// or wss://');
    expect(connected).toBe(false);
  });
});
