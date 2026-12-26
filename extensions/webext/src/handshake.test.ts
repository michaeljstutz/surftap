import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vite-plus/test';
import {
  base64UrlDecode,
  base64UrlEncode,
  extTranscript,
  hubId,
  hubTranscript,
  instanceId,
  type Bytes,
} from './handshake';
import { PROTOCOL_VERSION } from './protocol';

interface Key {
  seed: string;
  publicKey: string;
}

interface Vectors {
  protocolVersion: number;
  rfc8032Test1: { seed: string; publicKey: string; message: string; signature: string };
  hub: Key & { hubId: string };
  extension: Key & { instanceId: string };
  extNonce: string;
  hubNonce: string;
  hubTranscript: string;
  hubSig: string;
  extTranscript: string;
  extSig: string;
}

const vectors = JSON.parse(
  readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      '../../../protocol/fixtures/handshake-vectors.json',
    ),
    'utf8',
  ),
) as Vectors;

function hex(text: string): Bytes {
  return Uint8Array.from(text.match(/../g) ?? [], (b) => parseInt(b, 16));
}

function toHex(bytes: Bytes): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

// WebCrypto cannot import a raw Ed25519 private key; JWK carries the seed.
function signingKey(seed: Bytes, publicKey: Bytes): Promise<CryptoKey> {
  return crypto.subtle.importKey(
    'jwk',
    { kty: 'OKP', crv: 'Ed25519', d: base64UrlEncode(seed), x: base64UrlEncode(publicKey) },
    'Ed25519',
    false,
    ['sign'],
  );
}

async function sign(seed: Bytes, publicKey: Bytes, message: Bytes): Promise<Bytes> {
  return new Uint8Array(
    await crypto.subtle.sign('Ed25519', await signingKey(seed, publicKey), message),
  );
}

async function verify(publicKey: Bytes, signature: Bytes, message: Bytes): Promise<boolean> {
  const key = await crypto.subtle.importKey('raw', publicKey, 'Ed25519', false, ['verify']);
  return crypto.subtle.verify('Ed25519', key, signature, message);
}

describe('handshake vectors', () => {
  it('protocol version matches the hub', () => {
    expect(PROTOCOL_VERSION).toBe(vectors.protocolVersion);
  });

  it('WebCrypto Ed25519 matches RFC 8032 test 1', async () => {
    const v = vectors.rfc8032Test1;
    const signature = await sign(hex(v.seed), hex(v.publicKey), hex(v.message));
    expect(toHex(signature)).toBe(v.signature);
    expect(await verify(hex(v.publicKey), signature, hex(v.message))).toBe(true);
  });

  it('derives IDs from public keys like the hub', async () => {
    expect(await hubId(base64UrlDecode(vectors.hub.publicKey))).toBe(vectors.hub.hubId);
    expect(await instanceId(base64UrlDecode(vectors.extension.publicKey))).toBe(
      vectors.extension.instanceId,
    );
  });

  it('builds transcripts and signatures like the hub', async () => {
    const extNonce = base64UrlDecode(vectors.extNonce);
    const hubNonce = base64UrlDecode(vectors.hubNonce);
    const hubT = hubTranscript(extNonce, hubNonce, vectors.extension.instanceId);
    const extT = extTranscript(extNonce, hubNonce, vectors.hub.hubId);
    expect(toHex(hubT)).toBe(vectors.hubTranscript);
    expect(toHex(extT)).toBe(vectors.extTranscript);

    const hubPk = base64UrlDecode(vectors.hub.publicKey);
    const extPk = base64UrlDecode(vectors.extension.publicKey);
    expect(base64UrlEncode(await sign(hex(vectors.hub.seed), hubPk, hubT))).toBe(vectors.hubSig);
    expect(base64UrlEncode(await sign(hex(vectors.extension.seed), extPk, extT))).toBe(
      vectors.extSig,
    );
    expect(await verify(hubPk, base64UrlDecode(vectors.hubSig), hubT)).toBe(true);
    expect(await verify(extPk, base64UrlDecode(vectors.extSig), extT)).toBe(true);
  });

  it('decodes base64url strictly, as Rust does', () => {
    expect(base64UrlDecode('-_8')).toEqual(Uint8Array.of(0xfb, 0xff));
    expect(base64UrlDecode('')).toEqual(new Uint8Array());
    for (const bad of ['AA==', '+w', '/w', 'AA\n', ' AA', 'AB', 'A']) {
      expect(() => base64UrlDecode(bad), JSON.stringify(bad)).toThrow(TypeError);
    }
  });

  it('rejects a signature over the other side transcript', async () => {
    const extNonce = base64UrlDecode(vectors.extNonce);
    const hubNonce = base64UrlDecode(vectors.hubNonce);
    const hubPk = base64UrlDecode(vectors.hub.publicKey);
    const extT = extTranscript(extNonce, hubNonce, vectors.hub.hubId);
    expect(await verify(hubPk, base64UrlDecode(vectors.hubSig), extT)).toBe(false);
  });
});
